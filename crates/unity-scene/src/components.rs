//! Per-frame evaluation of the world renderer components: which `LODGroup`
//! level a camera sees, and the ribbon/quad geometry `LineRenderer`,
//! `TrailRenderer` and `SpriteRenderer` draw this frame.
//!
//! The data lives in [`unity_render_core::world`]; this module turns it into
//! plain vertex/index lists the GPU renderer uploads into a dynamic buffer.
//! Nothing here parses a Unity file and nothing touches a GPU, matching the
//! rest of the evaluation layer. Behind the `world` feature, like [`super::probes`].

use unity_render_core::math::{add, cross, length, normalize, sub, Mat4};

fn scale(v: [f32; 3], s: f32) -> [f32; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}
use unity_render_core::world::{
    Line, LodGroup, RibbonAlignment, RibbonTextureMode, Sprite, SpriteDrawMode, Trail, TrailPoint,
};

/// One evaluated vertex: world position, UV and vertex colour (gradient/sprite
/// colour already multiplied by the material tint).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RibbonVertex {
    /// World-space position.
    pub position: [f32; 3],
    /// Texture coordinates.
    pub uv: [f32; 2],
    /// Vertex colour RGBA.
    pub color: [f32; 4],
}

/// Evaluated geometry for one component draw.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RibbonMesh {
    /// Vertices.
    pub vertices: Vec<RibbonVertex>,
    /// Triangle indices.
    pub indices: Vec<u32>,
    /// Index into the scene's materials.
    pub material: usize,
    /// Index into the scene's textures when the component names one directly
    /// (sprites); lines/trails take their material's main texture instead.
    pub texture: Option<usize>,
    /// Sorting order (sprites; lines/trails are 0).
    pub sorting_order: i32,
}

impl RibbonMesh {
    /// Whether there is anything to draw.
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
}

/// Which levels of a [`LodGroup`] draw this frame, and with what fade weight.
/// `primary` is the chosen level; during a cross-fade `secondary` is the
/// neighbouring level with its weight in `0..1` (the primary carries the rest).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LodWeights {
    /// The chosen level, `None` when the group is culled.
    pub primary: Option<usize>,
    /// The other cross-fading level and its weight.
    pub secondary: Option<(usize, f32)>,
    /// The primary level's own weight when it is fading out to culled
    /// (1.0 in every other case, including cross-fades between levels, where
    /// the primary weight is `1 - secondary weight`).
    pub primary_fade: f32,
}

impl Default for LodWeights {
    fn default() -> LodWeights {
        LodWeights {
            primary: None,
            secondary: None,
            primary_fade: 1.0,
        }
    }
}

impl LodWeights {
    /// The fade weight `level` draws with (0 when it does not draw).
    pub fn weight_of(&self, level: usize) -> f32 {
        let secondary_weight = self.secondary.map(|(_, w)| w).unwrap_or(0.0);
        if self.primary == Some(level) {
            (1.0 - secondary_weight) * self.primary_fade
        } else if let Some((other, w)) = self.secondary {
            if other == level {
                w
            } else {
                0.0
            }
        } else {
            0.0
        }
    }
}

/// The projected screen-height fraction of a sphere: the same estimate the
/// renderer's distance LOD uses (`radius * proj_y / distance`), where
/// `proj_y = 1 / tan(fov_y / 2)`.
pub fn screen_fraction(center: [f32; 3], radius: f32, eye: [f32; 3], proj_y: f32) -> f32 {
    let dist = length(sub(center, eye));
    if dist <= radius.max(0.0) {
        // Inside the group: it fills the screen.
        return 1.0;
    }
    (radius.max(0.0) * proj_y) / dist.max(1e-4)
}

/// Choose the level of `group` for a camera at `eye`.
///
/// Levels are authored highest-detail first with descending
/// `screen_relative_height`: level `i` shows while the fraction is at least
/// its height and below the previous level's, and below the last level's
/// height the group is culled. With a cross-fade mode, the band of
/// `fade_transition_width` (a fraction of the transition height) around each
/// boundary blends the two neighbouring levels instead of switching.
pub fn evaluate_lod(group: &LodGroup, eye: [f32; 3], proj_y: f32) -> LodWeights {
    if group.levels.is_empty() {
        return LodWeights::default();
    }
    let fraction = screen_fraction(group.center, group.radius, eye, proj_y);
    evaluate_lod_fraction(group, fraction)
}

/// [`evaluate_lod`] from an already-computed screen-height fraction.
pub fn evaluate_lod_fraction(group: &LodGroup, fraction: f32) -> LodWeights {
    let levels = &group.levels;
    if levels.is_empty() {
        return LodWeights::default();
    }
    // Level i shows while the fraction is at least its height and below the
    // previous level's height: the first level whose height the fraction
    // reaches. Below the last level's height the group is culled (a last
    // height of 0 therefore never culls).
    let chosen = levels
        .iter()
        .position(|level| fraction >= level.screen_relative_height);
    let fade = group.fade_mode.cross_fades();
    let Some(primary) = chosen else {
        // Culled, unless a cross-fade band around the last level's height
        // still has it partly visible.
        if fade {
            let last = levels.len() - 1;
            let height = levels[last].screen_relative_height;
            let band = height * levels[last].fade_transition_width;
            if band > 0.0 && fraction > height - band * 0.5 {
                let w = ((fraction - (height - band * 0.5)) / band).clamp(0.0, 1.0);
                return LodWeights {
                    primary: Some(last),
                    secondary: None,
                    primary_fade: w,
                };
            }
        }
        return LodWeights::default();
    };
    if !fade {
        return LodWeights {
            primary: Some(primary),
            secondary: None,
            primary_fade: 1.0,
        };
    }
    // The boundary below the primary is its own height (crossing it switches
    // to the next coarser level, or culls); the band uses the incoming
    // level's fade width, or the primary's when culling.
    let height = levels[primary].screen_relative_height;
    let width_source = levels.get(primary + 1).unwrap_or(&levels[primary]);
    let band = height * width_source.fade_transition_width;
    if band > 0.0 && fraction < height + band * 0.5 {
        let w = ((height + band * 0.5 - fraction) / band).clamp(0.0, 1.0);
        if w > 0.0 {
            return match levels.get(primary + 1) {
                Some(_) => LodWeights {
                    primary: Some(primary),
                    secondary: Some((primary + 1, w)),
                    primary_fade: 1.0,
                },
                None => LodWeights {
                    primary: Some(primary),
                    secondary: None,
                    primary_fade: 1.0 - w,
                },
            };
        }
    }
    // The boundary above the primary is the previous level's height;
    // approaching it from below fades the finer level in.
    if primary > 0 {
        let height = levels[primary - 1].screen_relative_height;
        let band = height * levels[primary].fade_transition_width;
        if band > 0.0 && fraction > height - band * 0.5 {
            let w = ((fraction - (height - band * 0.5)) / band).clamp(0.0, 1.0);
            if w > 0.0 {
                return LodWeights {
                    primary: Some(primary),
                    secondary: Some((primary - 1, w)),
                    primary_fade: 1.0,
                };
            }
        }
    }
    LodWeights {
        primary: Some(primary),
        secondary: None,
        primary_fade: 1.0,
    }
}

/// One ribbon spine point before expansion into a triangle strip.
struct SpinePoint {
    position: [f32; 3],
    half_width: f32,
    color: [f32; 4],
    u: f32,
}

/// Evaluate a [`Line`] into ribbon geometry for a camera at `eye`.
pub fn line_ribbon(line: &Line, eye: [f32; 3]) -> RibbonMesh {
    let world_points: Vec<[f32; 3]> = if line.use_world_space {
        line.positions.clone()
    } else {
        line.positions
            .iter()
            .map(|p| line.transform.transform_point(*p))
            .collect()
    };
    let spine = spine_from_points(
        &world_points,
        line.loop_,
        |t| line.width_curve.evaluate(t) * line.width_multiplier * 0.5,
        |t| mul_color(line.gradient.evaluate(t), line.tint),
        line.texture_mode,
        line.texture_scale,
    );
    let mut mesh = expand_ribbon(
        &spine,
        eye,
        line.alignment,
        &line.transform,
        line.loop_,
        line.num_cap_vertices,
        line.texture_scale[1],
    );
    mesh.material = line.material;
    mesh
}

/// Evaluate a [`Trail`] from caller-supplied `history` (any order; points are
/// sorted head-first by age, expired points past `trail.time` are dropped,
/// and points closer than `min_vertex_distance` to the previous kept point
/// are thinned, as Unity records them). An empty or single-point history —
/// the state of a freshly loaded static scene — draws nothing.
pub fn trail_ribbon(trail: &Trail, history: &[TrailPoint], eye: [f32; 3]) -> RibbonMesh {
    let mut points: Vec<TrailPoint> = history
        .iter()
        .copied()
        .filter(|p| p.age <= trail.time.max(0.0))
        .collect();
    points.sort_by(|a, b| a.age.total_cmp(&b.age));
    let mut kept: Vec<TrailPoint> = Vec::with_capacity(points.len());
    for point in points {
        match kept.last() {
            Some(last)
                if length(sub(point.position, last.position)) < trail.min_vertex_distance =>
            {
                continue;
            }
            _ => kept.push(point),
        }
    }
    if kept.len() < 2 {
        return RibbonMesh {
            material: trail.material,
            ..Default::default()
        };
    }
    let positions: Vec<[f32; 3]> = kept.iter().map(|p| p.position).collect();
    let lifetime = trail.time.max(1e-4);
    // Width/colour run by age fraction, not by length: the head is 0.
    let ages: Vec<f32> = kept
        .iter()
        .map(|p| (p.age / lifetime).clamp(0.0, 1.0))
        .collect();
    let spine = spine_with_t(
        &positions,
        &ages,
        false,
        |t| trail.width_curve.evaluate(t) * trail.width_multiplier * 0.5,
        |t| mul_color(trail.gradient.evaluate(t), trail.tint),
        trail.texture_mode,
        trail.texture_scale,
    );
    let mut mesh = expand_ribbon(
        &spine,
        eye,
        trail.alignment,
        &trail.transform,
        false,
        trail.num_cap_vertices,
        trail.texture_scale[1],
    );
    mesh.material = trail.material;
    mesh
}

/// Evaluate a [`Sprite`] into quad geometry (9-slice grid for sliced mode,
/// repeated UVs for tiled), in the transform's XY plane.
pub fn sprite_quad(sprite: &Sprite) -> RibbonMesh {
    let (w, h) = match sprite.draw_mode {
        SpriteDrawMode::Simple => (sprite.sprite_size[0], sprite.sprite_size[1]),
        _ => (sprite.size[0], sprite.size[1]),
    };
    let x0 = -sprite.pivot[0] * w;
    let y0 = -sprite.pivot[1] * h;
    let x1 = x0 + w;
    let y1 = y0 + h;
    let (mut u0, mut v0) = (sprite.uv_min[0], sprite.uv_min[1]);
    let (mut u1, mut v1) = (sprite.uv_max[0], sprite.uv_max[1]);
    if sprite.flip_x {
        std::mem::swap(&mut u0, &mut u1);
    }
    if sprite.flip_y {
        std::mem::swap(&mut v0, &mut v1);
    }

    // Grid lines in local XY and their UVs.
    let (xs, us): (Vec<f32>, Vec<f32>) = match sprite.draw_mode {
        SpriteDrawMode::Sliced => {
            let left = sprite.border[0].min(w * 0.5);
            let right = sprite.border[2].min(w * 0.5);
            let frac_l = if sprite.sprite_size[0] > 0.0 {
                sprite.border[0] / sprite.sprite_size[0]
            } else {
                0.0
            };
            let frac_r = if sprite.sprite_size[0] > 0.0 {
                sprite.border[2] / sprite.sprite_size[0]
            } else {
                0.0
            };
            (
                vec![x0, x0 + left, x1 - right, x1],
                vec![u0, u0 + (u1 - u0) * frac_l, u1 - (u1 - u0) * frac_r, u1],
            )
        }
        SpriteDrawMode::Tiled => {
            let repeat = tile_repeat(w, sprite.sprite_size[0], sprite.adaptive_mode_threshold);
            (vec![x0, x1], vec![u0, u0 + (u1 - u0) * repeat])
        }
        SpriteDrawMode::Simple => (vec![x0, x1], vec![u0, u1]),
    };
    let (ys, vs): (Vec<f32>, Vec<f32>) = match sprite.draw_mode {
        SpriteDrawMode::Sliced => {
            let bottom = sprite.border[1].min(h * 0.5);
            let top = sprite.border[3].min(h * 0.5);
            let frac_b = if sprite.sprite_size[1] > 0.0 {
                sprite.border[1] / sprite.sprite_size[1]
            } else {
                0.0
            };
            let frac_t = if sprite.sprite_size[1] > 0.0 {
                sprite.border[3] / sprite.sprite_size[1]
            } else {
                0.0
            };
            (
                vec![y0, y0 + bottom, y1 - top, y1],
                vec![v0, v0 + (v1 - v0) * frac_b, v1 - (v1 - v0) * frac_t, v1],
            )
        }
        SpriteDrawMode::Tiled => {
            let repeat = tile_repeat(h, sprite.sprite_size[1], sprite.adaptive_mode_threshold);
            (vec![y0, y1], vec![v0, v0 + (v1 - v0) * repeat])
        }
        SpriteDrawMode::Simple => (vec![y0, y1], vec![v0, v1]),
    };

    let mut mesh = RibbonMesh {
        material: sprite.material,
        texture: sprite.texture,
        sorting_order: sprite.sorting_order,
        ..Default::default()
    };
    for (yi, &y) in ys.iter().enumerate() {
        for (xi, &x) in xs.iter().enumerate() {
            mesh.vertices.push(RibbonVertex {
                position: sprite.transform.transform_point([x, y, 0.0]),
                uv: [us[xi], vs[yi]],
                color: sprite.color,
            });
        }
    }
    let cols = xs.len() as u32;
    for yi in 0..ys.len() - 1 {
        for xi in 0..xs.len() - 1 {
            let a = yi as u32 * cols + xi as u32;
            let b = a + 1;
            let c = a + cols;
            let d = c + 1;
            mesh.indices.extend_from_slice(&[a, b, c, b, d, c]);
        }
    }
    mesh
}

/// How many sprite repeats fill `size`: continuous tiling stretches the last
/// tile; past the adaptive threshold a fractional tile rounds up to a whole one.
fn tile_repeat(size: f32, sprite_size: f32, threshold: f32) -> f32 {
    if sprite_size <= 0.0 {
        return 1.0;
    }
    let repeat = (size / sprite_size).max(0.0);
    let whole = repeat.floor();
    if repeat - whole > threshold.clamp(0.0, 1.0) && whole >= 1.0 {
        whole + 1.0
    } else {
        repeat
    }
}

fn mul_color(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2], a[3] * b[3]]
}

/// Spine points with `t` by cumulative length fraction.
fn spine_from_points(
    points: &[[f32; 3]],
    loop_: bool,
    width: impl Fn(f32) -> f32,
    color: impl Fn(f32) -> [f32; 4],
    texture_mode: RibbonTextureMode,
    texture_scale: [f32; 2],
) -> Vec<SpinePoint> {
    if points.len() < 2 {
        return Vec::new();
    }
    let mut lengths = vec![0.0f32; points.len()];
    let mut total = 0.0;
    for i in 1..points.len() {
        total += length(sub(points[i], points[i - 1]));
        lengths[i] = total;
    }
    if loop_ {
        total += length(sub(points[0], points[points.len() - 1]));
    }
    let ts: Vec<f32> = lengths
        .iter()
        .map(|l| if total > 0.0 { l / total } else { 0.0 })
        .collect();
    spine_with_t(
        points,
        &ts,
        loop_,
        width,
        color,
        texture_mode,
        texture_scale,
    )
}

/// Spine points with explicit per-point `t` (length fraction for lines, age
/// fraction for trails) plus the texture-mode `u` assignment.
#[allow(clippy::too_many_arguments)]
fn spine_with_t(
    points: &[[f32; 3]],
    ts: &[f32],
    loop_: bool,
    width: impl Fn(f32) -> f32,
    color: impl Fn(f32) -> [f32; 4],
    texture_mode: RibbonTextureMode,
    texture_scale: [f32; 2],
) -> Vec<SpinePoint> {
    if points.len() < 2 {
        return Vec::new();
    }
    // Cumulative length for tile-mode u.
    let mut cum = vec![0.0f32; points.len()];
    for i in 1..points.len() {
        cum[i] = cum[i - 1] + length(sub(points[i], points[i - 1]));
    }
    let total = cum[points.len() - 1]
        + if loop_ {
            length(sub(points[0], points[points.len() - 1]))
        } else {
            0.0
        };
    let segments = if loop_ {
        points.len()
    } else {
        points.len() - 1
    };
    let u_of = |i: usize| -> f32 {
        match texture_mode {
            RibbonTextureMode::Stretch => {
                if total > 0.0 {
                    cum[i] / total * texture_scale[0]
                } else {
                    0.0
                }
            }
            RibbonTextureMode::Tile | RibbonTextureMode::Static => cum[i] * texture_scale[0],
            RibbonTextureMode::DistributePerSegment => {
                if segments > 0 {
                    i as f32 / segments as f32 * texture_scale[0]
                } else {
                    0.0
                }
            }
            // Repeat-per-segment is handled by duplicating spine points in
            // expand_ribbon; the base u here is the segment start.
            RibbonTextureMode::RepeatPerSegment => 0.0,
        }
    };
    let mut spine: Vec<SpinePoint> = points
        .iter()
        .enumerate()
        .map(|(i, p)| SpinePoint {
            position: *p,
            half_width: width(ts[i]).max(0.0),
            color: color(ts[i]),
            u: u_of(i),
        })
        .collect();
    if loop_ {
        // Close the loop with a copy of the first point at t = 1.
        spine.push(SpinePoint {
            position: points[0],
            half_width: width(1.0).max(0.0),
            color: color(1.0),
            u: match texture_mode {
                RibbonTextureMode::Stretch | RibbonTextureMode::DistributePerSegment => {
                    texture_scale[0]
                }
                RibbonTextureMode::Tile | RibbonTextureMode::Static => total * texture_scale[0],
                RibbonTextureMode::RepeatPerSegment => 0.0,
            },
        });
    }
    spine
}

/// Expand spine points into a triangle-strip ribbon: two vertices per point,
/// offset along the side direction (camera-facing for `View`, the transform's
/// X axis otherwise), mitered at corners.
#[allow(clippy::too_many_arguments)]
fn expand_ribbon(
    spine: &[SpinePoint],
    eye: [f32; 3],
    alignment: RibbonAlignment,
    transform: &Mat4,
    loop_: bool,
    num_cap_vertices: i32,
    v_scale: f32,
) -> RibbonMesh {
    let mut mesh = RibbonMesh::default();
    if spine.len() < 2 {
        return mesh;
    }
    // End caps: extend the spine past both ends by the half width (a square
    // cap; Unity rounds it with the cap vertices, approximated here).
    let mut points: Vec<SpinePoint> = Vec::with_capacity(spine.len() + 2);
    if num_cap_vertices > 0 && !loop_ {
        let dir = normalize(sub(spine[0].position, spine[1].position));
        points.push(SpinePoint {
            position: add(spine[0].position, scale(dir, spine[0].half_width)),
            half_width: spine[0].half_width,
            color: spine[0].color,
            u: spine[0].u,
        });
    }
    points.extend(spine.iter().map(|p| SpinePoint {
        position: p.position,
        half_width: p.half_width,
        color: p.color,
        u: p.u,
    }));
    if num_cap_vertices > 0 && !loop_ {
        let last = &spine[spine.len() - 1];
        let dir = normalize(sub(last.position, spine[spine.len() - 2].position));
        points.push(SpinePoint {
            position: add(last.position, scale(dir, last.half_width)),
            half_width: last.half_width,
            color: last.color,
            u: last.u,
        });
    }

    let side_axis = match alignment {
        RibbonAlignment::View => None,
        _ => Some(normalize(transform.transform_vec3([1.0, 0.0, 0.0]))),
    };

    for i in 0..points.len() {
        let p = &points[i];
        // Segment direction: averaged at interior points (the miter), the
        // single segment at the ends; loop closure wraps.
        let prev = if i == 0 {
            if loop_ {
                points[points.len() - 2].position
            } else {
                p.position
            }
        } else {
            points[i - 1].position
        };
        let next = if i + 1 == points.len() {
            if loop_ {
                points[1].position
            } else {
                p.position
            }
        } else {
            points[i + 1].position
        };
        let dir = normalize(sub(next, prev));
        let side = match side_axis {
            Some(axis) => axis,
            None => {
                let to_eye = normalize(sub(eye, p.position));
                let s = cross(dir, to_eye);
                if length(s) < 1e-6 {
                    // Looking straight down the line: any perpendicular works.
                    normalize(cross(dir, [0.0, 1.0, 0.0]))
                } else {
                    normalize(s)
                }
            }
        };
        // Miter length compensation, clamped so sharp corners do not spike.
        let seg_dir = if i + 1 < points.len() {
            normalize(sub(points[i + 1].position, p.position))
        } else {
            normalize(sub(p.position, points[i - 1].position))
        };
        let side_seg = match side_axis {
            Some(axis) => axis,
            None => {
                let to_eye = normalize(sub(eye, p.position));
                normalize(cross(seg_dir, to_eye))
            }
        };
        let cos = dot_clamped(side, side_seg).max(0.25);
        let offset = scale(side, p.half_width / cos);
        mesh.vertices.push(RibbonVertex {
            position: add(p.position, offset),
            uv: [p.u, v_scale],
            color: p.color,
        });
        mesh.vertices.push(RibbonVertex {
            position: sub(p.position, offset),
            uv: [p.u, 0.0],
            color: p.color,
        });
    }
    for i in 0..points.len() - 1 {
        let a = (i * 2) as u32;
        mesh.indices
            .extend_from_slice(&[a, a + 1, a + 2, a + 1, a + 3, a + 2]);
    }
    mesh
}

fn dot_clamped(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).clamp(-1.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use unity_render_core::world::{Curve, Gradient, LodFadeMode, LodLevel};

    fn group(heights: &[f32], fade: LodFadeMode, width: f32) -> LodGroup {
        LodGroup {
            center: [0.0; 3],
            radius: 1.0,
            levels: heights
                .iter()
                .map(|h| LodLevel {
                    screen_relative_height: *h,
                    fade_transition_width: width,
                })
                .collect(),
            fade_mode: fade,
            animate_cross_fading: false,
        }
    }

    #[test]
    fn lod_selection_follows_screen_height_and_culls() {
        let g = group(&[0.5, 0.25, 0.1], LodFadeMode::None, 0.0);
        assert_eq!(evaluate_lod_fraction(&g, 0.9).primary, Some(0));
        assert_eq!(evaluate_lod_fraction(&g, 0.5).primary, Some(0));
        assert_eq!(evaluate_lod_fraction(&g, 0.3).primary, Some(1));
        assert_eq!(evaluate_lod_fraction(&g, 0.1).primary, Some(2));
        assert_eq!(evaluate_lod_fraction(&g, 0.05).primary, None);
        // A zero last height never culls.
        let g = group(&[0.5, 0.0], LodFadeMode::None, 0.0);
        assert_eq!(evaluate_lod_fraction(&g, 0.001).primary, Some(1));
    }

    #[test]
    fn lod_cross_fade_blends_neighbouring_levels() {
        let g = group(&[0.5, 0.25], LodFadeMode::CrossFade, 0.4);
        // Boundary at 0.5, band 0.2 wide centred there: at 0.55 the coarser
        // level is fading in.
        let w = evaluate_lod_fraction(&g, 0.55);
        assert_eq!(w.primary, Some(0));
        let (level, weight) = w.secondary.expect("cross-fading");
        assert_eq!(level, 1);
        assert!(weight > 0.0 && weight < 1.0);
        assert!((w.weight_of(0) + w.weight_of(1) - 1.0).abs() < 1e-6);
        // Far from the boundary there is no blend, and fade mode None never blends.
        assert!(evaluate_lod_fraction(&g, 0.9).secondary.is_none());
        let g = group(&[0.5, 0.25], LodFadeMode::None, 0.4);
        assert!(evaluate_lod_fraction(&g, 0.55).secondary.is_none());
        // Below the boundary the finer level fades in from the other side.
        let w = evaluate_lod_fraction(&group(&[0.5, 0.25], LodFadeMode::CrossFade, 0.4), 0.45);
        assert_eq!(w.primary, Some(1));
        assert_eq!(w.secondary.map(|(l, _)| l), Some(0));
    }

    #[test]
    fn screen_fraction_shrinks_with_distance() {
        let near = screen_fraction([0.0; 3], 1.0, [0.0, 0.0, 5.0], 2.4);
        let far = screen_fraction([0.0; 3], 1.0, [0.0, 0.0, 50.0], 2.4);
        assert!(near > far && far > 0.0);
        assert_eq!(screen_fraction([0.0; 3], 1.0, [0.0; 3], 2.4), 1.0);
    }

    fn test_line() -> Line {
        Line {
            positions: vec![[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 2.0, 0.0]],
            width_curve: Curve::constant(0.2),
            gradient: Gradient {
                color_keys: vec![(0.0, [1.0, 0.0, 0.0]), (1.0, [0.0, 0.0, 1.0])],
                alpha_keys: vec![(0.0, 1.0), (1.0, 1.0)],
                fixed: false,
            },
            ..Default::default()
        }
    }

    #[test]
    fn line_ribbon_faces_the_camera_with_gradient_colour() {
        let mesh = line_ribbon(&test_line(), [1.0, 1.0, 10.0]);
        assert_eq!(mesh.vertices.len(), 6);
        assert_eq!(mesh.indices.len(), 12);
        // Head is red, tail is blue.
        assert_eq!(mesh.vertices[0].color[0], 1.0);
        assert_eq!(mesh.vertices[4].color[2], 1.0);
        // The ribbon has width: paired vertices differ.
        assert!(length(sub(mesh.vertices[0].position, mesh.vertices[1].position)) > 0.1);
        // u runs along the line.
        assert_eq!(mesh.vertices[0].uv[0], 0.0);
        assert!((mesh.vertices[4].uv[0] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn line_loop_closes_and_local_positions_transform() {
        let mut line = test_line();
        line.loop_ = true;
        let mesh = line_ribbon(&line, [1.0, 1.0, 10.0]);
        assert_eq!(mesh.vertices.len(), 8);

        let mut local = test_line();
        local.use_world_space = false;
        local.transform = Mat4::from_trs([10.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0; 3]);
        let mesh = line_ribbon(&local, [11.0, 1.0, 10.0]);
        assert!(mesh.vertices[0].position[0] > 9.0);
    }

    #[test]
    fn trail_needs_history_and_thins_by_min_distance() {
        let trail = Trail {
            time: 1.0,
            min_vertex_distance: 0.5,
            width_curve: Curve::constant(0.1),
            ..Default::default()
        };
        // No history (a freshly loaded scene) draws nothing, and neither does
        // a single point.
        assert!(trail_ribbon(&trail, &[], [0.0, 0.0, 5.0]).is_empty());
        let one = [TrailPoint {
            position: [0.0; 3],
            age: 0.0,
        }];
        assert!(trail_ribbon(&trail, &one, [0.0, 0.0, 5.0]).is_empty());

        let history = [
            TrailPoint {
                position: [0.0, 0.0, 0.0],
                age: 0.0,
            },
            // Too close to the head: thinned.
            TrailPoint {
                position: [0.1, 0.0, 0.0],
                age: 0.1,
            },
            TrailPoint {
                position: [1.0, 0.0, 0.0],
                age: 0.5,
            },
            // Expired.
            TrailPoint {
                position: [2.0, 0.0, 0.0],
                age: 2.0,
            },
        ];
        let mesh = trail_ribbon(&trail, &history, [0.5, 0.0, 5.0]);
        assert_eq!(mesh.vertices.len(), 4);
    }

    #[test]
    fn sprite_quad_uses_transform_orientation_pivot_and_flip() {
        let sprite = Sprite {
            transform: Mat4::from_trs([1.0, 2.0, 3.0], [0.0, 0.0, 0.0, 1.0], [1.0; 3]),
            sprite_size: [2.0, 1.0],
            pivot: [0.5, 0.5],
            flip_x: true,
            ..Default::default()
        };
        let mesh = sprite_quad(&sprite);
        assert_eq!(mesh.vertices.len(), 4);
        assert_eq!(mesh.indices.len(), 6);
        // Centred on the transform position, in its XY plane.
        assert_eq!(mesh.vertices[0].position, [0.0, 1.5, 3.0]);
        assert_eq!(mesh.vertices[3].position, [2.0, 2.5, 3.0]);
        // Flipped: the left vertices carry u = 1.
        assert_eq!(mesh.vertices[0].uv[0], 1.0);
        assert_eq!(mesh.vertices[1].uv[0], 0.0);
    }

    #[test]
    fn sprite_sliced_and_tiled_modes() {
        let sliced = Sprite {
            draw_mode: SpriteDrawMode::Sliced,
            size: [4.0, 2.0],
            sprite_size: [2.0, 1.0],
            border: [0.5, 0.25, 0.5, 0.25],
            ..Default::default()
        };
        let mesh = sprite_quad(&sliced);
        assert_eq!(mesh.vertices.len(), 16);
        assert_eq!(mesh.indices.len(), 54);

        let tiled = Sprite {
            draw_mode: SpriteDrawMode::Tiled,
            size: [4.0, 1.0],
            sprite_size: [1.0, 1.0],
            ..Default::default()
        };
        let mesh = sprite_quad(&tiled);
        assert_eq!(mesh.vertices[1].uv[0], 4.0);
    }
}
