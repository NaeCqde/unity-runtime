//! Deterministic `ParticleSystem` simulation: the particles alive at a
//! given time, evaluated on the CPU from the settings in
//! [`unity_render_core::world::ParticleSystem`].
//!
//! The simulation is a pure function of `(system, time, cap)`: every random
//! draw comes from a splitmix64 stream keyed by the system's seed and the
//! particle's birth ordinal, so evaluating the same time twice — or on two
//! machines — yields identical particles. That is what makes a static
//! render (a still image at a chosen time) and a runtime clock agree: a
//! caller advances time and re-evaluates, exactly as it feeds trail history
//! to [`super::components::trail_ribbon`].
//!
//! Covered: emission rate over time and bursts, start
//! lifetime/speed/size/rotation/colour (all `MinMaxCurve`/`MinMaxGradient`
//! modes), gravity, the common emitter shapes (cone, sphere, hemisphere,
//! box, circle, donut, rectangle, edge), and the velocity / colour / size /
//! rotation / force over-lifetime modules. Not covered (the settings are
//! not carried): noise, collision, sub-emitters, texture-sheet animation,
//! trails, lights, and rate-over-distance (which needs emitter motion; a
//! static evaluation has none). Mesh/sprite shapes sample as a sphere of
//! the authored radius.

use unity_render_core::math::{add, length, normalize, sub, Mat4};

fn scale(v: [f32; 3], s: f32) -> [f32; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}
use unity_render_core::world::{
    MinMaxCurve, ParticleRenderMode, ParticleShapeKind, ParticleSortMode, ParticleSystem,
};

/// One simulated particle at the evaluation time, in world space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Particle {
    /// World-space position.
    pub position: [f32; 3],
    /// World-space velocity (units/sec), including the
    /// velocity-over-lifetime contribution.
    pub velocity: [f32; 3],
    /// Size per axis (x/y are the billboard extents; a negative component
    /// is a flipped axis).
    pub size: [f32; 3],
    /// Euler rotation in radians; `z` is the billboard roll.
    pub rotation: [f32; 3],
    /// Colour RGBA (start colour × colour-over-lifetime × material tint).
    pub color: [f32; 4],
    /// Age in seconds.
    pub age: f32,
    /// Total lifetime in seconds.
    pub lifetime: f32,
    /// Birth ordinal within the system (stable identity for a given time).
    pub ordinal: u32,
}

impl Particle {
    /// Normalized lifetime position, 0 at birth and 1 at death.
    pub fn lifetime_fraction(&self) -> f32 {
        if self.lifetime > 0.0 {
            (self.age / self.lifetime).clamp(0.0, 1.0)
        } else {
            1.0
        }
    }
}

/// A splitmix64 stream: tiny, seedable, and identical on every platform.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A draw in `0..1`.
    fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
}

fn particle_seed(system_seed: u32, ordinal: u32) -> u64 {
    let mut rng =
        Rng::new(u64::from(system_seed) ^ u64::from(ordinal).wrapping_mul(0xd1b5_4a32_d192_ed03));
    rng.next_u64()
}

/// The largest value a `MinMaxCurve` can take (for the alive window).
fn curve_max(curve: &MinMaxCurve) -> f32 {
    use unity_render_core::world::CurveMode;
    let keys_max =
        |c: &unity_render_core::world::Curve| c.keys.iter().map(|k| k[1]).fold(0.0f32, f32::max);
    match curve.mode {
        CurveMode::Curve => keys_max(&curve.max_curve) * curve.scalar.abs(),
        CurveMode::TwoCurves => {
            keys_max(&curve.max_curve).max(keys_max(&curve.min_curve)) * curve.scalar.abs()
        }
        CurveMode::TwoConstants => curve.scalar.max(curve.min_scalar),
        CurveMode::Constant => curve.scalar,
    }
}

/// Simulate `system` at `time` seconds after it starts playing, returning
/// the alive particles in birth order. `max_particles` is the caller's cap
/// (the quality tier's); the system's own authored cap also applies, and
/// the smaller wins. A system that does not play on awake still simulates
/// here — this is the explicit evaluation; the renderer decides whether to
/// call it.
pub fn simulate_particles(
    system: &ParticleSystem,
    time: f32,
    max_particles: usize,
) -> Vec<Particle> {
    let cap = system.max_particles.min(max_particles);
    if cap == 0 || !time.is_finite() || system.render_mode == ParticleRenderMode::None {
        return Vec::new();
    }
    let speed = if system.simulation_speed > 0.0 {
        system.simulation_speed
    } else {
        1.0
    };
    let delay = system
        .start_delay
        .evaluate(
            0.0,
            Rng::new(particle_seed(system.seed, u32::MAX)).next_f32(),
        )
        .max(0.0);
    let mut t = time * speed - delay;
    let duration = system.duration.max(1e-4);
    if system.prewarm && system.looping {
        t += duration;
    }
    if t < 0.0 {
        return Vec::new();
    }
    let max_lifetime = curve_max(&system.start_lifetime).max(0.0);
    if max_lifetime <= 0.0 {
        return Vec::new();
    }
    // A looping system is periodic in its emission pattern; fold whole
    // cycles away so a long-running clock costs the same as a fresh one.
    // (Particle random draws key on the birth ordinal inside the folded
    // window, so the folded result is exactly the periodic one.)
    if system.looping {
        while t > max_lifetime + duration {
            t -= duration;
        }
    }
    let births = emission_births(system, t, duration, cap);
    let mut particles = Vec::with_capacity(births.len().min(cap));
    for (ordinal, birth) in births.iter().enumerate() {
        if particles.len() >= cap {
            break;
        }
        if let Some(particle) = build_particle(system, ordinal as u32, *birth, t) {
            particles.push(particle);
        }
    }
    particles
}

/// [`simulate_particles`] plus the renderer's sort: distance sort is
/// back-to-front from `eye`, the age sorts put the named end in front
/// (drawn last).
pub fn evaluate_particles(
    system: &ParticleSystem,
    time: f32,
    eye: [f32; 3],
    max_particles: usize,
) -> Vec<Particle> {
    let mut particles = simulate_particles(system, time, max_particles);
    sort_particles(system, &mut particles, eye);
    particles
}

/// Sort `particles` in place by the system's sort mode (draw order).
pub fn sort_particles(system: &ParticleSystem, particles: &mut [Particle], eye: [f32; 3]) {
    match system.sort_mode {
        ParticleSortMode::None => {}
        ParticleSortMode::Distance => {
            let fudge = system.sorting_fudge;
            particles.sort_by(|a, b| {
                let da = length(sub(a.position, eye)) + fudge;
                let db = length(sub(b.position, eye)) + fudge;
                db.total_cmp(&da)
            });
        }
        ParticleSortMode::OldestInFront => {
            particles.sort_by(|a, b| a.age.total_cmp(&b.age));
        }
        ParticleSortMode::YoungestInFront => {
            particles.sort_by(|a, b| b.age.total_cmp(&a.age));
        }
    }
}

/// Every birth time in the emission window that could still be alive at
/// `t`, in order. Rate emission integrates the rate curve on a fixed
/// 1/120s grid aligned to absolute time; bursts fire at their authored
/// times. Generation is bounded: when the estimated birth count dwarfs
/// the cap, births are strided (every Nth) rather than materialised.
fn emission_births(system: &ParticleSystem, t: f32, duration: f32, cap: usize) -> Vec<f32> {
    let max_lifetime = curve_max(&system.start_lifetime).max(0.0);
    let window_start = (t - max_lifetime).max(if system.prewarm && system.looping {
        -duration
    } else {
        0.0
    });
    let emission_end = if system.looping { t } else { t.min(duration) };
    let mut births: Vec<f32> = Vec::new();
    if !system.emission.enabled {
        return births;
    }
    // A generous generation bound: enough candidates that the cap can fill
    // even when most have already died, without unbounded work.
    let limit = cap.saturating_mul(4).saturating_add(4096).min(262_144);

    // Continuous rate.
    let rate_at = |at: f32| -> f32 {
        let cycle = if system.looping {
            (at / duration).floor()
        } else {
            0.0
        };
        let frac = ((at - cycle * duration) / duration).clamp(0.0, 1.0);
        // Two-value rate modes draw once per cycle.
        let draw = Rng::new(particle_seed(
            system.seed,
            0x8000_0000 | (cycle as i64 as u32),
        ))
        .next_f32();
        system.emission.rate_over_time.evaluate(frac, draw).max(0.0)
    };
    if emission_end > window_start {
        let span = emission_end - window_start;
        let estimated = rate_at(window_start) * span + rate_at(emission_end) * span;
        let stride = if estimated > limit as f32 {
            (estimated / limit as f32).ceil()
        } else {
            1.0
        };
        let step = 1.0 / 120.0;
        let mut at = (window_start / step).floor() * step;
        let mut accumulator = 0.0f32;
        while at < emission_end && births.len() < limit {
            let next = (at + step).min(emission_end);
            let rate = rate_at((at + next) * 0.5) / stride;
            accumulator += rate * (next - at);
            while accumulator >= 1.0 && births.len() < limit {
                accumulator -= 1.0;
                // The birth lands inside this step, offset by the fraction
                // of the step the accumulator had left.
                let back = if rate > 0.0 { accumulator / rate } else { 0.0 };
                let birth = (next - back).clamp(window_start, emission_end);
                // Strided generation stands for `stride` births at once;
                // repeating the time keeps the count (and the cap) honest.
                for _ in 0..stride as usize {
                    births.push(birth);
                }
            }
            at = next;
        }
    }

    // Bursts.
    for (burst_index, burst) in system.emission.bursts.iter().enumerate() {
        if burst.probability <= 0.0 {
            continue;
        }
        let cycles: Vec<f32> = if system.looping {
            let first = ((window_start - burst.time) / duration).floor().max(-1.0);
            let last = (t / duration).floor();
            let mut v = Vec::new();
            let mut c = first;
            while c <= last && v.len() < 4096 {
                v.push(c);
                c += 1.0;
            }
            v
        } else {
            vec![0.0]
        };
        for cycle in cycles {
            let firings = if burst.cycle_count <= 0 {
                // Repeat for the whole cycle (or until the window ends).
                if burst.repeat_interval > 0.0 {
                    ((duration / burst.repeat_interval).ceil() as i32).clamp(1, 4096)
                } else {
                    1
                }
            } else {
                burst.cycle_count.min(4096)
            };
            for firing in 0..firings {
                let at =
                    cycle * duration + burst.time + firing as f32 * burst.repeat_interval.max(0.0);
                if at < window_start || at > t || (!system.looping && at > duration) {
                    continue;
                }
                let mut rng = Rng::new(particle_seed(
                    system.seed,
                    0x4000_0000
                        | ((burst_index as u32) << 16)
                        | ((cycle as i64 as u32) << 8)
                        | (firing as u32 & 0xff),
                ));
                if rng.next_f32() > burst.probability {
                    continue;
                }
                let count = burst
                    .count
                    .evaluate((burst.time / duration).clamp(0.0, 1.0), rng.next_f32())
                    .round()
                    .max(0.0) as usize;
                for _ in 0..count.min(limit) {
                    if births.len() >= limit {
                        break;
                    }
                    births.push(at);
                }
            }
        }
    }
    births.sort_by(f32::total_cmp);
    births
}

/// Build one particle born at `birth`, evaluated at `t`; `None` when it has
/// already died (or has not been born yet).
fn build_particle(system: &ParticleSystem, ordinal: u32, birth: f32, t: f32) -> Option<Particle> {
    let mut rng = Rng::new(particle_seed(system.seed, ordinal));
    // Fixed draw order: every particle consumes the same sequence, so a
    // module being enabled never reshuffles another module's draws.
    let lifetime_draw = rng.next_f32();
    let speed_draw = rng.next_f32();
    let size_draws = [rng.next_f32(), rng.next_f32(), rng.next_f32()];
    let color_draw = rng.next_f32();
    let rotation_draws = [rng.next_f32(), rng.next_f32(), rng.next_f32()];
    let flip_draws = [rng.next_f32(), rng.next_f32(), rng.next_f32()];
    let gravity_draw = rng.next_f32();
    let shape_draws = [
        rng.next_f32(),
        rng.next_f32(),
        rng.next_f32(),
        rng.next_f32(),
    ];
    let direction_draws = [rng.next_f32(), rng.next_f32(), rng.next_f32()];
    let module_draws = [
        rng.next_f32(),
        rng.next_f32(),
        rng.next_f32(),
        rng.next_f32(),
    ];

    let lifetime = system.start_lifetime.evaluate(0.0, lifetime_draw);
    if lifetime <= 0.0 {
        return None;
    }
    let age = t - birth;
    if age < 0.0 || age >= lifetime {
        return None;
    }
    let frac = (age / lifetime).clamp(0.0, 1.0);

    // Spawn position/direction in emitter space, then to world.
    let (local_pos, local_dir) = shape_spawn(system, birth, shape_draws, direction_draws);
    let mut position = system.transform.transform_point(local_pos);
    let world_dir = normalize(system.transform.transform_vec3(local_dir));
    let speed = system.start_speed.evaluate(0.0, speed_draw);
    let mut velocity = scale(world_dir, speed);

    // Axes for the over-lifetime modules: emitter axes unless world-space.
    let emitter_axes = [
        normalize(system.transform.transform_vec3([1.0, 0.0, 0.0])),
        normalize(system.transform.transform_vec3([0.0, 1.0, 0.0])),
        normalize(system.transform.transform_vec3([0.0, 0.0, 1.0])),
    ];
    let axes = |in_world: bool| {
        if in_world {
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        } else {
            emitter_axes
        }
    };
    let gravity = -9.81 * system.gravity_modifier.evaluate(frac, gravity_draw);

    // Integrate on a fixed grid from birth so the result does not depend
    // on how the caller sliced time.
    let step: f32 = 1.0 / 60.0;
    let mut elapsed = 0.0;
    let emitter_origin = system.transform.transform_point([0.0; 3]);
    let mut added_velocity = [0.0; 3];
    while elapsed < age {
        let dt = step.min(age - elapsed);
        let f = ((elapsed + dt * 0.5) / lifetime).clamp(0.0, 1.0);
        let mut accel = [0.0, gravity, 0.0];
        if let Some(force) = &system.force_over_lifetime {
            let ax = axes(force.in_world_space);
            for k in 0..3 {
                let v = force.axes[k].evaluate(f, module_draws[k]);
                accel = add(accel, scale(ax[k], v));
            }
        }
        velocity = add(velocity, scale(accel, dt));
        added_velocity = [0.0; 3];
        if let Some(vel) = &system.velocity_over_lifetime {
            let ax = axes(vel.in_world_space);
            for k in 0..3 {
                let v = vel.linear[k].evaluate(f, module_draws[k]);
                added_velocity = add(added_velocity, scale(ax[k], v));
            }
            let radial = vel.radial.evaluate(f, module_draws[3]);
            if radial != 0.0 {
                let out = normalize(sub(position, emitter_origin));
                added_velocity = add(added_velocity, scale(out, radial));
            }
            // Orbital velocity rotates the offset around the emitter.
            for k in 0..3 {
                let w = vel.orbital[k].evaluate(f, module_draws[k]);
                if w != 0.0 {
                    let offset = sub(position, emitter_origin);
                    let rotated = rotate_around(offset, ax[k], w * dt);
                    position = add(emitter_origin, rotated);
                }
            }
        }
        let speed_mod = system
            .velocity_over_lifetime
            .as_ref()
            .map(|vel| vel.speed_modifier.evaluate(f, module_draws[3]))
            .unwrap_or(1.0);
        let step_velocity = add(scale(velocity, speed_mod), added_velocity);
        position = add(position, scale(step_velocity, dt));
        elapsed += dt;
    }
    let final_velocity = add(velocity, added_velocity);

    // Size.
    let mut size = if system.start_size_3d {
        [
            system.start_size_axes[0].evaluate(0.0, size_draws[0]),
            system.start_size_axes[1].evaluate(0.0, size_draws[1]),
            system.start_size_axes[2].evaluate(0.0, size_draws[2]),
        ]
    } else {
        let s = system.start_size.evaluate(0.0, size_draws[0]);
        [s, s, s]
    };
    if let Some(over) = &system.size_over_lifetime {
        if over.separate_axes {
            for k in 0..3 {
                size[k] *= over.axes[k].evaluate(frac, module_draws[k]);
            }
        } else {
            let m = over.size.evaluate(frac, module_draws[0]);
            size = [size[0] * m, size[1] * m, size[2] * m];
        }
    }
    for k in 0..3 {
        if flip_draws[k] < system.flip[k].clamp(0.0, 1.0) {
            size[k] = -size[k];
        }
    }

    // Colour.
    let mut color = system.start_color.evaluate(frac, color_draw);
    if let Some(over) = &system.color_over_lifetime {
        let m = over.evaluate(frac, module_draws[1]);
        color = [
            color[0] * m[0],
            color[1] * m[1],
            color[2] * m[2],
            color[3] * m[3],
        ];
    }
    color = [
        color[0] * system.tint[0],
        color[1] * system.tint[1],
        color[2] * system.tint[2],
        color[3] * system.tint[3],
    ];

    // Rotation.
    let mut rotation = if system.start_rotation_3d {
        [
            system.start_rotation_axes[0].evaluate(0.0, rotation_draws[0]),
            system.start_rotation_axes[1].evaluate(0.0, rotation_draws[1]),
            system.start_rotation_axes[2].evaluate(0.0, rotation_draws[2]),
        ]
    } else {
        [
            0.0,
            0.0,
            system.start_rotation.evaluate(0.0, rotation_draws[2]),
        ]
    };
    if let Some(over) = &system.rotation_over_lifetime {
        // Integrate the angular-velocity curve approximately: its value at
        // the mid-age fraction times the age (exact for constant curves,
        // which is the common case).
        let mid = frac * 0.5;
        if over.separate_axes {
            for k in 0..3 {
                rotation[k] += over.axes[k].evaluate(mid, module_draws[k]) * age;
            }
        } else {
            rotation[2] += over.axes[0].evaluate(mid, module_draws[0]) * age;
        }
    }
    if direction_draws[2] < system.randomize_rotation_direction.clamp(0.0, 1.0) {
        rotation = [-rotation[0], -rotation[1], -rotation[2]];
    }

    Some(Particle {
        position,
        velocity: final_velocity,
        size,
        rotation,
        color,
        age,
        lifetime,
        ordinal,
    })
}

/// Spawn position and direction in emitter space for one particle.
fn shape_spawn(
    system: &ParticleSystem,
    birth: f32,
    draws: [f32; 4],
    direction_draws: [f32; 3],
) -> ([f32; 3], [f32; 3]) {
    let shape = &system.shape;
    if !shape.enabled {
        return ([0.0; 3], [0.0, 0.0, 1.0]);
    }
    let tau = std::f32::consts::TAU;
    let arc_fraction = match shape.arc_mode {
        // Loop / ping-pong sweep the arc over the cycle.
        1 => (birth / system.duration.max(1e-4)).rem_euclid(1.0),
        2 => {
            let p = (birth / system.duration.max(1e-4)).rem_euclid(2.0);
            if p <= 1.0 {
                p
            } else {
                2.0 - p
            }
        }
        _ => draws[0],
    };
    let mut arc_u = arc_fraction;
    if shape.arc_spread > 0.0 {
        let steps = (1.0 / shape.arc_spread).max(1.0);
        arc_u = (arc_u * steps).floor() / steps;
    }
    let phi = shape.arc_deg.to_radians() * arc_u;
    let thickness = shape.radius_thickness.clamp(0.0, 1.0);
    // Radial distribution honouring thickness: 0 = surface, 1 = volume.
    let radial_unit = |u: f32, power: f32| -> f32 {
        let inner = 1.0 - thickness;
        (inner.powf(power) + u * (1.0 - inner.powf(power))).powf(1.0 / power)
    };
    let random_unit = |a: f32, b: f32| -> [f32; 3] {
        let z = a * 2.0 - 1.0;
        let r = (1.0 - z * z).max(0.0).sqrt();
        let theta = b * tau;
        [r * theta.cos(), r * theta.sin(), z]
    };

    let (mut pos, mut dir) = match shape.kind {
        ParticleShapeKind::Cone => {
            let radial = shape.radius * radial_unit(draws[1], 2.0);
            let pos = [radial * phi.cos(), radial * phi.sin(), 0.0];
            let tilt = shape.angle_deg.to_radians()
                * if shape.radius > 0.0 {
                    (radial / shape.radius).clamp(0.0, 1.0)
                } else {
                    0.0
                };
            let dir = normalize([tilt.sin() * phi.cos(), tilt.sin() * phi.sin(), tilt.cos()]);
            (pos, dir)
        }
        ParticleShapeKind::Sphere | ParticleShapeKind::Mesh => {
            let dir = random_unit(draws[1], draws[2]);
            let r = shape.radius
                * if shape.shell {
                    1.0
                } else {
                    radial_unit(draws[3], 3.0)
                };
            (scale(dir, r), dir)
        }
        ParticleShapeKind::Hemisphere => {
            let mut dir = random_unit(draws[1], draws[2]);
            dir[1] = dir[1].abs();
            let dir = normalize(dir);
            let r = shape.radius
                * if shape.shell {
                    1.0
                } else {
                    radial_unit(draws[3], 3.0)
                };
            (scale(dir, r), dir)
        }
        ParticleShapeKind::Box => {
            let mut pos = [
                (draws[0] - 0.5) * shape.scale[0],
                (draws[1] - 0.5) * shape.scale[1],
                (draws[2] - 0.5) * shape.scale[2],
            ];
            if shape.shell {
                // Push to the nearest face along the dominant axis.
                let norm = [
                    if shape.scale[0] > 0.0 {
                        (pos[0] / (shape.scale[0] * 0.5)).abs()
                    } else {
                        0.0
                    },
                    if shape.scale[1] > 0.0 {
                        (pos[1] / (shape.scale[1] * 0.5)).abs()
                    } else {
                        0.0
                    },
                    if shape.scale[2] > 0.0 {
                        (pos[2] / (shape.scale[2] * 0.5)).abs()
                    } else {
                        0.0
                    },
                ];
                let axis = if norm[0] >= norm[1] && norm[0] >= norm[2] {
                    0
                } else if norm[1] >= norm[2] {
                    1
                } else {
                    2
                };
                pos[axis] = pos[axis].signum() * shape.scale[axis] * 0.5;
            }
            (pos, [0.0, 0.0, 1.0])
        }
        ParticleShapeKind::Circle => {
            let radial = shape.radius
                * if shape.shell {
                    1.0
                } else {
                    radial_unit(draws[1], 2.0)
                };
            (
                [radial * phi.cos(), radial * phi.sin(), 0.0],
                [0.0, 0.0, 1.0],
            )
        }
        ParticleShapeKind::Donut => {
            let tube_angle = draws[1] * tau;
            let ring = shape.radius + shape.donut_radius * tube_angle.cos();
            let pos = [
                ring * phi.cos(),
                ring * phi.sin(),
                shape.donut_radius * tube_angle.sin(),
            ];
            (pos, [0.0, 0.0, 1.0])
        }
        ParticleShapeKind::Rectangle => (
            [
                (draws[0] - 0.5) * shape.scale[0],
                (draws[1] - 0.5) * shape.scale[1],
                0.0,
            ],
            [0.0, 0.0, 1.0],
        ),
        ParticleShapeKind::Edge => (
            [(draws[0] - 0.5) * shape.radius * 2.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
        ),
    };

    // Shape scale (box/rectangle extents already rode on it), rotation and
    // offset, in that order as Unity applies them.
    if !matches!(
        shape.kind,
        ParticleShapeKind::Box | ParticleShapeKind::Rectangle
    ) {
        pos = [
            pos[0] * shape.scale[0],
            pos[1] * shape.scale[1],
            pos[2] * shape.scale[2],
        ];
    }
    let rotation = euler_matrix(shape.rotation_deg);
    pos = add(rotation.transform_point(pos), shape.position);
    dir = normalize(rotation.transform_vec3(dir));

    if shape.normal_offset != 0.0 {
        pos = add(pos, scale(dir, shape.normal_offset));
    }
    if shape.random_position_amount != 0.0 {
        let jitter = random_unit(direction_draws[0], direction_draws[1]);
        pos = add(pos, scale(jitter, shape.random_position_amount * draws[3]));
    }
    if shape.spherical_direction_amount > 0.0 {
        let spherical = normalize(sub(pos, shape.position));
        dir = normalize(lerp3(
            dir,
            spherical,
            shape.spherical_direction_amount.clamp(0.0, 1.0),
        ));
    }
    if shape.random_direction_amount > 0.0 {
        let random = random_unit(direction_draws[0], direction_draws[1]);
        dir = normalize(lerp3(
            dir,
            random,
            shape.random_direction_amount.clamp(0.0, 1.0),
        ));
    }
    (pos, dir)
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Euler degrees (Unity XYZ order) as a rotation matrix.
fn euler_matrix(deg: [f32; 3]) -> Mat4 {
    let (x, y, z) = (
        deg[0].to_radians() * 0.5,
        deg[1].to_radians() * 0.5,
        deg[2].to_radians() * 0.5,
    );
    let (sx, cx) = x.sin_cos();
    let (sy, cy) = y.sin_cos();
    let (sz, cz) = z.sin_cos();
    // q = qy * qx * qz (Unity's Euler order for Transform rotations).
    let q = [
        cy * sx * cz + sy * cx * sz,
        sy * cx * cz - cy * sx * sz,
        cy * cx * sz - sy * sx * cz,
        cy * cx * cz + sy * sx * sz,
    ];
    Mat4::from_trs([0.0; 3], q, [1.0; 3])
}

/// Rotate `v` around unit `axis` by `angle` radians (Rodrigues).
fn rotate_around(v: [f32; 3], axis: [f32; 3], angle: f32) -> [f32; 3] {
    let (sin, cos) = angle.sin_cos();
    let cross = [
        axis[1] * v[2] - axis[2] * v[1],
        axis[2] * v[0] - axis[0] * v[2],
        axis[0] * v[1] - axis[1] * v[0],
    ];
    let dot = axis[0] * v[0] + axis[1] * v[1] + axis[2] * v[2];
    [
        v[0] * cos + cross[0] * sin + axis[0] * dot * (1.0 - cos),
        v[1] * cos + cross[1] * sin + axis[1] * dot * (1.0 - cos),
        v[2] * cos + cross[2] * sin + axis[2] * dot * (1.0 - cos),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use unity_render_core::world::{
        Curve, Gradient, GradientMode, MinMaxGradient, ParticleBurst, ParticleShapeKind,
    };

    fn system() -> ParticleSystem {
        let mut system = ParticleSystem {
            duration: 5.0,
            looping: true,
            start_lifetime: MinMaxCurve::constant(2.0),
            start_speed: MinMaxCurve::constant(1.0),
            start_size: MinMaxCurve::constant(0.5),
            seed: 42,
            ..Default::default()
        };
        system.emission.rate_over_time = MinMaxCurve::constant(10.0);
        system.shape.kind = ParticleShapeKind::Cone;
        system.shape.radius = 0.0;
        system.shape.angle_deg = 0.0;
        system
    }

    #[test]
    fn simulation_is_deterministic() {
        let system = system();
        let a = simulate_particles(&system, 1.5, 1000);
        let b = simulate_particles(&system, 1.5, 1000);
        assert_eq!(a, b);
        assert!(!a.is_empty());
        // A different seed gives a different draw sequence.
        let mut other = system.clone();
        other.seed = 43;
        other.shape.radius = 1.0;
        other.shape.angle_deg = 25.0;
        let mut mine = system.clone();
        mine.shape.radius = 1.0;
        mine.shape.angle_deg = 25.0;
        assert_ne!(
            simulate_particles(&mine, 1.5, 1000),
            simulate_particles(&other, 1.5, 1000)
        );
    }

    #[test]
    fn rate_and_lifetime_bound_the_alive_count() {
        let system = system();
        // At t=0 nothing has been emitted yet.
        assert!(simulate_particles(&system, 0.0, 1000).is_empty());
        // 10/sec for 1s, lifetime 2s: about 10 alive.
        let at_one = simulate_particles(&system, 1.0, 1000);
        assert!(
            (8..=12).contains(&at_one.len()),
            "expected ~10, got {}",
            at_one.len()
        );
        // Steady state: rate × lifetime ≈ 20.
        let steady = simulate_particles(&system, 4.0, 1000);
        assert!(
            (16..=24).contains(&steady.len()),
            "expected ~20, got {}",
            steady.len()
        );
        // Ages never exceed the lifetime.
        assert!(steady.iter().all(|p| p.age < p.lifetime));
    }

    #[test]
    fn bursts_fire_and_expire() {
        let mut system = system();
        system.emission.rate_over_time = MinMaxCurve::constant(0.0);
        system.emission.bursts = vec![ParticleBurst {
            time: 0.0,
            count: MinMaxCurve::constant(30.0),
            ..Default::default()
        }];
        // The burst is alive right after t=0 (a static t=0 render shows it
        // once any time has passed; at exactly 0 age is 0 and it draws).
        assert_eq!(simulate_particles(&system, 0.0, 1000).len(), 30);
        assert_eq!(simulate_particles(&system, 1.0, 1000).len(), 30);
        // Lifetime is 2s; by 2.5s the first cycle's burst has died and the
        // next cycle (duration 5s) has not fired.
        assert!(simulate_particles(&system, 2.5, 1000).is_empty());
        // Looping: the burst fires again in the next cycle.
        assert_eq!(simulate_particles(&system, 5.5, 1000).len(), 30);
    }

    #[test]
    fn non_looping_stops_emitting() {
        let mut system = system();
        system.looping = false;
        system.duration = 1.0;
        assert!(!simulate_particles(&system, 0.5, 1000).is_empty());
        // Emission ended at 1s and the last particles die by 3s.
        assert!(simulate_particles(&system, 3.5, 1000).is_empty());
    }

    #[test]
    fn gravity_and_force_move_particles() {
        let mut system = system();
        system.emission.rate_over_time = MinMaxCurve::constant(0.0);
        system.emission.bursts = vec![ParticleBurst {
            count: MinMaxCurve::constant(1.0),
            ..Default::default()
        }];
        system.start_speed = MinMaxCurve::constant(0.0);
        system.gravity_modifier = MinMaxCurve::constant(1.0);
        let particles = simulate_particles(&system, 1.0, 1000);
        assert_eq!(particles.len(), 1);
        // Half of g·t² down after one second.
        assert!(
            (particles[0].position[1] + 4.905).abs() < 0.2,
            "y = {}",
            particles[0].position[1]
        );
        assert!(particles[0].velocity[1] < -9.0);
    }

    #[test]
    fn caps_bound_the_count() {
        let mut system = system();
        system.emission.rate_over_time = MinMaxCurve::constant(10000.0);
        system.max_particles = 50;
        assert_eq!(simulate_particles(&system, 1.0, 1000).len(), 50);
        // The caller's (quality tier's) cap wins when it is smaller.
        assert_eq!(simulate_particles(&system, 1.0, 10).len(), 10);
    }

    #[test]
    fn colour_and_size_over_lifetime_apply() {
        let mut system = system();
        system.emission.rate_over_time = MinMaxCurve::constant(0.0);
        system.emission.bursts = vec![ParticleBurst {
            count: MinMaxCurve::constant(1.0),
            ..Default::default()
        }];
        system.start_color = MinMaxGradient::color([1.0, 0.0, 0.0, 1.0]);
        system.color_over_lifetime = Some(MinMaxGradient {
            mode: GradientMode::Gradient,
            max_gradient: Gradient {
                color_keys: vec![(0.0, [1.0; 3]), (1.0, [1.0; 3])],
                alpha_keys: vec![(0.0, 1.0), (1.0, 0.0)],
                fixed: false,
            },
            ..Default::default()
        });
        let mut size_curve = MinMaxCurve::constant(1.0);
        size_curve.mode = unity_render_core::world::CurveMode::Curve;
        size_curve.max_curve = Curve {
            keys: vec![[0.0, 0.0, 0.0, 0.0], [1.0, 2.0, 0.0, 0.0]],
        };
        system.size_over_lifetime = Some(unity_render_core::world::ParticleSizeOverLifetime {
            size: size_curve,
            ..Default::default()
        });
        // Age 1 of lifetime 2: alpha halved, size multiplier 1.
        let particles = simulate_particles(&system, 1.0, 1000);
        assert_eq!(particles.len(), 1);
        assert!((particles[0].color[3] - 0.5).abs() < 0.05);
        assert_eq!(particles[0].color[0], 1.0);
        assert!((particles[0].size[0] - 0.5).abs() < 0.05);
    }

    #[test]
    fn cone_emits_forward_and_sphere_outward() {
        let mut system = system();
        system.shape.radius = 0.5;
        system.shape.angle_deg = 20.0;
        let particles = simulate_particles(&system, 1.0, 1000);
        assert!(particles.iter().all(|p| p.velocity[2] > 0.0));

        system.shape.kind = ParticleShapeKind::Sphere;
        system.shape.radius = 1.0;
        let particles = simulate_particles(&system, 0.5, 1000);
        assert!(!particles.is_empty());
        // Spawned on/inside the sphere and moving outward from the origin:
        // position and velocity stay roughly aligned.
        for p in &particles {
            let pos_len = length(p.position);
            if pos_len > 0.1 {
                let alignment = (p.position[0] * p.velocity[0]
                    + p.position[1] * p.velocity[1]
                    + p.position[2] * p.velocity[2])
                    / (pos_len * length(p.velocity).max(1e-6));
                assert!(alignment > 0.5, "alignment {alignment}");
            }
        }
    }

    #[test]
    fn distance_sort_is_back_to_front() {
        let mut system = system();
        system.sort_mode = ParticleSortMode::Distance;
        let particles = evaluate_particles(&system, 1.0, [0.0, 0.0, 10.0], 1000);
        let distances: Vec<f32> = particles
            .iter()
            .map(|p| length(sub(p.position, [0.0, 0.0, 10.0])))
            .collect();
        assert!(distances.windows(2).all(|w| w[0] >= w[1]));
    }

    #[test]
    fn prewarm_starts_in_steady_state() {
        let mut system = system();
        system.prewarm = true;
        let particles = simulate_particles(&system, 0.0, 1000);
        assert!(
            particles.len() >= 16,
            "prewarmed system should already be populated, got {}",
            particles.len()
        );
    }
}
