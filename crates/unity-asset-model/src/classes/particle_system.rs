//! `ParticleSystem` (class 198) and `ParticleSystemRenderer` (class 199):
//! the shuriken particle emitter and the component that draws its particles.
//!
//! The main module's fields sit at the top level of the serialized form
//! (`lengthInSec`, `startLifetime`, `startSpeed`, ...); every other module is
//! a nested struct (`EmissionModule`, `ShapeModule`, ...). Values that vary
//! per particle or over time use Unity's `MinMaxCurve` / `MinMaxGradient`
//! wrapper types, modelled here with their evaluation so a renderer does not
//! need to know the serialized layout.
//!
//! Parsing is tolerant in the same way as the other world components: a
//! missing field takes the Unity default, an unrecognised extra field stays
//! in the residual, and a malformed nested module degrades to its default
//! instead of failing the whole component. Modules this layer does not model
//! (noise, collision, sub-emitters, texture-sheet animation, ...) stay in
//! [`ParticleSystem::rest`] untouched.

use super::curves::{AnimationCurve, Gradient};
use super::ids;
use crate::fields::{i, models_val, obj, Model, Residual};
use crate::math::Vec3;
use crate::types::{Color, PPtr};
use anyhow::Result;
use unity_asset_io::Val;

/// The `ParticleSystemCurveMode` values serialized into `minMaxState`.
pub mod curve_mode {
    /// One constant (`scalar`).
    pub const CONSTANT: i32 = 0;
    /// One curve (`maxCurve`), scaled by `scalar`.
    pub const CURVE: i32 = 1;
    /// A random blend of two curves (`minCurve`..`maxCurve`), scaled by `scalar`.
    pub const TWO_CURVES: i32 = 2;
    /// A random value between two constants (`minScalar`..`scalar`).
    pub const TWO_CONSTANTS: i32 = 3;
}

/// The `ParticleSystemGradientMode` values serialized into `minMaxState`.
pub mod gradient_mode {
    /// One colour (`maxColor`).
    pub const COLOR: i32 = 0;
    /// One gradient (`maxGradient`) over the particle's lifetime.
    pub const GRADIENT: i32 = 1;
    /// A random colour between two colours.
    pub const TWO_COLORS: i32 = 2;
    /// A random blend of two gradients over the lifetime.
    pub const TWO_GRADIENTS: i32 = 3;
    /// A random point of one gradient, fixed for the particle's life.
    pub const RANDOM_COLOR: i32 = 4;
}

/// The `ParticleSystemSimulationSpace` values.
pub mod simulation_space {
    /// Particles live in the emitter's local space.
    pub const LOCAL: i32 = 0;
    /// Particles live in world space (they stay behind when the emitter moves).
    pub const WORLD: i32 = 1;
    /// Particles live in a custom transform's space.
    pub const CUSTOM: i32 = 2;
}

/// The `ParticleSystemShapeType` values serialized into `ShapeModule.type`.
pub mod shape_type {
    /// Inside a sphere.
    pub const SPHERE: i32 = 0;
    /// On a sphere's surface.
    pub const SPHERE_SHELL: i32 = 1;
    /// Inside a hemisphere.
    pub const HEMISPHERE: i32 = 2;
    /// On a hemisphere's surface.
    pub const HEMISPHERE_SHELL: i32 = 3;
    /// A cone (the Unity default shape).
    pub const CONE: i32 = 4;
    /// Inside a box.
    pub const BOX: i32 = 5;
    /// From a mesh's surface.
    pub const MESH: i32 = 6;
    /// On a cone's surface.
    pub const CONE_SHELL: i32 = 7;
    /// Inside a cone volume.
    pub const CONE_VOLUME: i32 = 8;
    /// On a cone volume's surface.
    pub const CONE_VOLUME_SHELL: i32 = 9;
    /// Inside a circle.
    pub const CIRCLE: i32 = 10;
    /// On a circle's edge.
    pub const CIRCLE_EDGE: i32 = 11;
    /// Along one edge.
    pub const SINGLE_SIDED_EDGE: i32 = 12;
    /// From a mesh renderer's surface.
    pub const MESH_RENDERER: i32 = 13;
    /// From a skinned mesh renderer's surface.
    pub const SKINNED_MESH_RENDERER: i32 = 14;
    /// On a box's surface.
    pub const BOX_SHELL: i32 = 15;
    /// On a box's edges.
    pub const BOX_EDGE: i32 = 16;
    /// Inside a donut (torus).
    pub const DONUT: i32 = 17;
    /// Inside a rectangle.
    pub const RECTANGLE: i32 = 18;
    /// From a sprite.
    pub const SPRITE: i32 = 19;
    /// From a sprite renderer's sprite.
    pub const SPRITE_RENDERER: i32 = 20;
}

/// The `ParticleSystemRenderMode` values serialized into `m_RenderMode`.
pub mod render_mode {
    /// Camera-facing quads.
    pub const BILLBOARD: i32 = 0;
    /// Quads stretched along the particle velocity.
    pub const STRETCH: i32 = 1;
    /// Quads lying in the XZ plane.
    pub const HORIZONTAL_BILLBOARD: i32 = 2;
    /// Quads upright around the Y axis, facing the camera horizontally.
    pub const VERTICAL_BILLBOARD: i32 = 3;
    /// A mesh instanced per particle.
    pub const MESH: i32 = 4;
    /// Nothing is drawn (trails/sub-emitters only).
    pub const NONE: i32 = 5;
}

/// The `ParticleSystemSortMode` values serialized into `m_SortMode`.
pub mod sort_mode {
    /// No sorting.
    pub const NONE: i32 = 0;
    /// Back to front by distance from the camera.
    pub const DISTANCE: i32 = 1;
    /// Oldest particles in front.
    pub const OLDEST_IN_FRONT: i32 = 2;
    /// Youngest particles in front.
    pub const YOUNGEST_IN_FRONT: i32 = 3;
}

// ---------------------------------------------------------------------------
// Tolerant field access: a wrong-typed or absent field is "not there", never
// an error, so one odd module cannot sink the whole component.
// ---------------------------------------------------------------------------

fn residual(v: &Val, modelled: &[&str]) -> Residual {
    Residual::split(v, modelled).unwrap_or_default()
}

fn f32_of(v: &Val, names: &[&str]) -> Option<f32> {
    names.iter().find_map(|n| v.get(n).and_then(Val::as_f32))
}

fn i32_of(v: &Val, names: &[&str]) -> Option<i32> {
    names
        .iter()
        .find_map(|n| v.get(n).and_then(Val::as_i64))
        .map(|n| n as i32)
}

fn bool_of(v: &Val, names: &[&str]) -> Option<bool> {
    names.iter().find_map(|n| v.get(n).and_then(Val::as_bool))
}

fn model_of<T: Model>(v: &Val, names: &[&str]) -> Option<T> {
    names
        .iter()
        .find_map(|n| v.get(n).and_then(|val| T::from_val(val).ok()))
}

fn vec3_of(v: &Val, names: &[&str]) -> Option<Vec3> {
    model_of(v, names)
}

fn pptr_of(v: &Val, names: &[&str]) -> Option<PPtr> {
    model_of(v, names)
}

/// A typed `MinMaxCurve`: a constant, a curve, or a random blend of two
/// constants/curves. `scalar` is the constant in [`curve_mode::CONSTANT`]
/// mode and the curve multiplier in the curve modes, as Unity serializes it.
#[derive(Clone, Debug, PartialEq)]
pub struct MinMaxCurve {
    /// `minMaxState`: one of [`curve_mode`].
    pub state: i32,
    /// `scalar`.
    pub scalar: f32,
    /// `minScalar`.
    pub min_scalar: f32,
    /// `maxCurve`.
    pub max_curve: AnimationCurve,
    /// `minCurve`.
    pub min_curve: AnimationCurve,
    /// Fields not modelled above.
    pub rest: Residual,
}

impl Default for MinMaxCurve {
    fn default() -> MinMaxCurve {
        MinMaxCurve::constant(0.0)
    }
}

impl MinMaxCurve {
    /// A constant curve holding `value`.
    pub fn constant(value: f32) -> MinMaxCurve {
        MinMaxCurve {
            state: curve_mode::CONSTANT,
            scalar: value,
            min_scalar: value,
            max_curve: AnimationCurve::constant(1.0),
            min_curve: AnimationCurve::constant(1.0),
            rest: Residual::default(),
        }
    }

    /// Evaluate at normalized `time` (0..=1 for lifetime/duration curves).
    /// `random01` is the per-particle random draw the two-value modes blend
    /// with; the constant and single-curve modes ignore it, so a caller that
    /// passes a fixed draw gets a deterministic value.
    pub fn evaluate(&self, time: f32, random01: f32) -> f32 {
        let r = random01.clamp(0.0, 1.0);
        match self.state {
            curve_mode::CURVE => self.max_curve.evaluate(time) * self.scalar,
            curve_mode::TWO_CURVES => {
                let lo = self.min_curve.evaluate(time);
                let hi = self.max_curve.evaluate(time);
                (lo + (hi - lo) * r) * self.scalar
            }
            curve_mode::TWO_CONSTANTS => self.min_scalar + (self.scalar - self.min_scalar) * r,
            _ => self.scalar,
        }
    }
}

const MIN_MAX_CURVE_MODELLED: &[&str] =
    &["minMaxState", "scalar", "minScalar", "maxCurve", "minCurve"];

impl Model for MinMaxCurve {
    fn from_val(v: &Val) -> Result<MinMaxCurve> {
        // A bare number is a constant (some text forms flatten it).
        if let Some(value) = v.as_f32() {
            if v.obj().is_none() {
                return Ok(MinMaxCurve::constant(value));
            }
        }
        let scalar = f32_of(v, &["scalar"]).unwrap_or(0.0);
        Ok(MinMaxCurve {
            state: i32_of(v, &["minMaxState"]).unwrap_or(curve_mode::CONSTANT),
            scalar,
            min_scalar: f32_of(v, &["minScalar"]).unwrap_or(scalar),
            max_curve: model_of(v, &["maxCurve"]).unwrap_or_default(),
            min_curve: model_of(v, &["minCurve"]).unwrap_or_default(),
            rest: residual(v, MIN_MAX_CURVE_MODELLED),
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("minMaxState", i(self.state)),
            ("scalar", Val::F32(self.scalar)),
            ("minScalar", Val::F32(self.min_scalar)),
            ("maxCurve", self.max_curve.to_val()),
            ("minCurve", self.min_curve.to_val()),
        ])
    }
}

/// A typed `MinMaxGradient`: one colour, one gradient, or a random blend of
/// two colours/gradients.
#[derive(Clone, Debug, PartialEq)]
pub struct MinMaxGradient {
    /// `minMaxState`: one of [`gradient_mode`].
    pub state: i32,
    /// `minColor`.
    pub min_color: Color,
    /// `maxColor` (the colour itself in [`gradient_mode::COLOR`] mode).
    pub max_color: Color,
    /// `minGradient`.
    pub min_gradient: Gradient,
    /// `maxGradient` (the gradient itself in [`gradient_mode::GRADIENT`] mode).
    pub max_gradient: Gradient,
    /// Fields not modelled above.
    pub rest: Residual,
}

impl Default for MinMaxGradient {
    fn default() -> MinMaxGradient {
        MinMaxGradient::color(Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        })
    }
}

impl MinMaxGradient {
    /// A single-colour gradient.
    pub fn color(color: Color) -> MinMaxGradient {
        MinMaxGradient {
            state: gradient_mode::COLOR,
            min_color: color,
            max_color: color,
            min_gradient: Gradient::default(),
            max_gradient: Gradient::default(),
            rest: Residual::default(),
        }
    }

    /// Evaluate at normalized lifetime `time`; `random01` is the per-particle
    /// draw the two-value modes blend with (and the sample point of
    /// [`gradient_mode::RANDOM_COLOR`]).
    pub fn evaluate(&self, time: f32, random01: f32) -> [f32; 4] {
        let r = random01.clamp(0.0, 1.0);
        let of = |c: Color| [c.r, c.g, c.b, c.a];
        match self.state {
            gradient_mode::GRADIENT => self.max_gradient.evaluate(time),
            gradient_mode::TWO_COLORS => {
                let (lo, hi) = (of(self.min_color), of(self.max_color));
                [
                    lo[0] + (hi[0] - lo[0]) * r,
                    lo[1] + (hi[1] - lo[1]) * r,
                    lo[2] + (hi[2] - lo[2]) * r,
                    lo[3] + (hi[3] - lo[3]) * r,
                ]
            }
            gradient_mode::TWO_GRADIENTS => {
                let lo = self.min_gradient.evaluate(time);
                let hi = self.max_gradient.evaluate(time);
                [
                    lo[0] + (hi[0] - lo[0]) * r,
                    lo[1] + (hi[1] - lo[1]) * r,
                    lo[2] + (hi[2] - lo[2]) * r,
                    lo[3] + (hi[3] - lo[3]) * r,
                ]
            }
            gradient_mode::RANDOM_COLOR => self.max_gradient.evaluate(r),
            _ => of(self.max_color),
        }
    }
}

const MIN_MAX_GRADIENT_MODELLED: &[&str] = &[
    "minMaxState",
    "minColor",
    "maxColor",
    "minGradient",
    "maxGradient",
];

impl Model for MinMaxGradient {
    fn from_val(v: &Val) -> Result<MinMaxGradient> {
        let white = Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let max_color = model_of(v, &["maxColor"]).unwrap_or(white);
        Ok(MinMaxGradient {
            state: i32_of(v, &["minMaxState"]).unwrap_or(gradient_mode::COLOR),
            min_color: model_of(v, &["minColor"]).unwrap_or(max_color),
            max_color,
            min_gradient: model_of(v, &["minGradient"]).unwrap_or_default(),
            max_gradient: model_of(v, &["maxGradient"]).unwrap_or_default(),
            rest: residual(v, MIN_MAX_GRADIENT_MODELLED),
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("minMaxState", i(self.state)),
            ("minColor", self.min_color.to_val()),
            ("maxColor", self.max_color.to_val()),
            ("minGradient", self.min_gradient.to_val()),
            ("maxGradient", self.max_gradient.to_val()),
        ])
    }
}

/// One emission burst (`EmissionModule.bursts[]`).
#[derive(Clone, Debug, PartialEq)]
pub struct ParticleBurst {
    /// `time`: seconds into the cycle the burst fires.
    pub time: f32,
    /// `count`: how many particles one firing emits.
    pub count: MinMaxCurve,
    /// `cycleCount`: firings per cycle (0 = every cycle, forever when looping).
    pub cycle_count: i32,
    /// `repeatInterval`: seconds between firings within a cycle.
    pub repeat_interval: f32,
    /// `probability`: chance a firing happens at all.
    pub probability: f32,
    /// Fields not modelled above.
    pub rest: Residual,
}

impl Default for ParticleBurst {
    fn default() -> ParticleBurst {
        ParticleBurst {
            time: 0.0,
            count: MinMaxCurve::constant(30.0),
            cycle_count: 1,
            repeat_interval: 0.01,
            probability: 1.0,
            rest: Residual::default(),
        }
    }
}

const BURST_MODELLED: &[&str] = &[
    "time",
    "count",
    "cycleCount",
    "repeatInterval",
    "probability",
];

impl Model for ParticleBurst {
    fn from_val(v: &Val) -> Result<ParticleBurst> {
        Ok(ParticleBurst {
            time: f32_of(v, &["time"]).unwrap_or(0.0),
            count: model_of(v, &["count"]).unwrap_or_else(|| MinMaxCurve::constant(30.0)),
            cycle_count: i32_of(v, &["cycleCount"]).unwrap_or(1),
            repeat_interval: f32_of(v, &["repeatInterval"]).unwrap_or(0.01),
            probability: f32_of(v, &["probability"]).unwrap_or(1.0),
            rest: residual(v, BURST_MODELLED),
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("time", Val::F32(self.time)),
            ("count", self.count.to_val()),
            ("cycleCount", i(self.cycle_count)),
            ("repeatInterval", Val::F32(self.repeat_interval)),
            ("probability", Val::F32(self.probability)),
        ])
    }
}

/// `EmissionModule`: continuous rate plus bursts.
#[derive(Clone, Debug, PartialEq)]
pub struct EmissionModule {
    /// `enabled`.
    pub enabled: bool,
    /// `rateOverTime`: particles per second (curve time is the cycle fraction).
    pub rate_over_time: MinMaxCurve,
    /// `rateOverDistance`: particles per world unit travelled.
    pub rate_over_distance: MinMaxCurve,
    /// `bursts`.
    pub bursts: Vec<ParticleBurst>,
    /// Fields not modelled above.
    pub rest: Residual,
}

impl Default for EmissionModule {
    fn default() -> EmissionModule {
        EmissionModule {
            enabled: true,
            rate_over_time: MinMaxCurve::constant(10.0),
            rate_over_distance: MinMaxCurve::constant(0.0),
            bursts: Vec::new(),
            rest: Residual::default(),
        }
    }
}

const EMISSION_MODELLED: &[&str] = &["enabled", "rateOverTime", "rateOverDistance", "bursts"];

impl Model for EmissionModule {
    fn from_val(v: &Val) -> Result<EmissionModule> {
        let bursts = match v.get("bursts") {
            Some(Val::Arr(items)) => items
                .iter()
                .filter_map(|item| ParticleBurst::from_val(item).ok())
                .collect(),
            _ => Vec::new(),
        };
        Ok(EmissionModule {
            enabled: bool_of(v, &["enabled"]).unwrap_or(true),
            rate_over_time: model_of(v, &["rateOverTime"])
                .unwrap_or_else(|| MinMaxCurve::constant(10.0)),
            rate_over_distance: model_of(v, &["rateOverDistance"]).unwrap_or_default(),
            bursts,
            rest: residual(v, EMISSION_MODELLED),
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("enabled", Val::Bool(self.enabled)),
            ("rateOverTime", self.rate_over_time.to_val()),
            ("rateOverDistance", self.rate_over_distance.to_val()),
            ("bursts", models_val(&self.bursts)),
        ])
    }
}

/// `ShapeModule`: where particles spawn and which way they initially head.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeModule {
    /// `enabled` (a disabled shape emits from the emitter point, forward).
    pub enabled: bool,
    /// `type`: one of [`shape_type`].
    pub shape_type: i32,
    /// `angle`: cone half-angle in degrees.
    pub angle: f32,
    /// `radius`: sphere/cone/circle/donut radius.
    pub radius: f32,
    /// `radiusThickness`: 0 = surface only, 1 = full volume.
    pub radius_thickness: f32,
    /// `arc`: emission arc in degrees (circle/cone/donut).
    pub arc: f32,
    /// `arcMode` (0 random, 1 loop, 2 ping-pong, 3 burst spread).
    pub arc_mode: i32,
    /// `arcSpread`: arc quantization step as a fraction.
    pub arc_spread: f32,
    /// `length`: cone length.
    pub length: f32,
    /// `boxThickness`: box shell thickness per axis (0..=1).
    pub box_thickness: Vec3,
    /// `donutRadius`: the torus tube radius.
    pub donut_radius: f32,
    /// `position`: shape offset in emitter space.
    pub position: Vec3,
    /// `rotation`: shape rotation in emitter space, Euler degrees.
    pub rotation: Vec3,
    /// `scale`: shape scale (the box/rectangle extents ride on this).
    pub scale: Vec3,
    /// `alignToDirection`: orient particles along their initial velocity.
    pub align_to_direction: bool,
    /// `randomDirectionAmount`: 0..=1 blend toward a random direction.
    pub random_direction_amount: f32,
    /// `sphericalDirectionAmount`: 0..=1 blend toward the spherical direction.
    pub spherical_direction_amount: f32,
    /// `randomPositionAmount`: spawn jitter amount.
    pub random_position_amount: f32,
    /// `normalOffset`: spawn offset along the shape normal.
    pub normal_offset: f32,
    /// `mesh`: the mesh shape types emit from, when assigned.
    pub mesh: Option<PPtr>,
    /// Fields not modelled above.
    pub rest: Residual,
}

impl Default for ShapeModule {
    fn default() -> ShapeModule {
        ShapeModule {
            enabled: true,
            shape_type: shape_type::CONE,
            angle: 25.0,
            radius: 1.0,
            radius_thickness: 1.0,
            arc: 360.0,
            arc_mode: 0,
            arc_spread: 0.0,
            length: 5.0,
            box_thickness: Vec3::new(0.0, 0.0, 0.0),
            donut_radius: 0.2,
            position: Vec3::new(0.0, 0.0, 0.0),
            rotation: Vec3::new(0.0, 0.0, 0.0),
            scale: Vec3::new(1.0, 1.0, 1.0),
            align_to_direction: false,
            random_direction_amount: 0.0,
            spherical_direction_amount: 0.0,
            random_position_amount: 0.0,
            normal_offset: 0.0,
            mesh: None,
            rest: Residual::default(),
        }
    }
}

const SHAPE_MODELLED: &[&str] = &[
    "enabled",
    "type",
    "shapeType",
    "angle",
    "radius",
    "radiusThickness",
    "arc",
    "arcMode",
    "arcSpread",
    "length",
    "boxThickness",
    "donutRadius",
    "position",
    "rotation",
    "scale",
    "alignToDirection",
    "randomDirectionAmount",
    "sphericalDirectionAmount",
    "randomPositionAmount",
    "normalOffset",
    "mesh",
];

impl Model for ShapeModule {
    fn from_val(v: &Val) -> Result<ShapeModule> {
        let d = ShapeModule::default();
        Ok(ShapeModule {
            enabled: bool_of(v, &["enabled"]).unwrap_or(true),
            shape_type: i32_of(v, &["type", "shapeType"]).unwrap_or(d.shape_type),
            angle: f32_of(v, &["angle"]).unwrap_or(d.angle),
            radius: f32_of(v, &["radius"]).unwrap_or(d.radius),
            radius_thickness: f32_of(v, &["radiusThickness"]).unwrap_or(d.radius_thickness),
            arc: f32_of(v, &["arc"]).unwrap_or(d.arc),
            arc_mode: i32_of(v, &["arcMode"]).unwrap_or(0),
            arc_spread: f32_of(v, &["arcSpread"]).unwrap_or(0.0),
            length: f32_of(v, &["length"]).unwrap_or(d.length),
            box_thickness: vec3_of(v, &["boxThickness"]).unwrap_or(d.box_thickness),
            donut_radius: f32_of(v, &["donutRadius"]).unwrap_or(d.donut_radius),
            position: vec3_of(v, &["position"]).unwrap_or(d.position),
            rotation: vec3_of(v, &["rotation"]).unwrap_or(d.rotation),
            scale: vec3_of(v, &["scale"]).unwrap_or(d.scale),
            align_to_direction: bool_of(v, &["alignToDirection"]).unwrap_or(false),
            random_direction_amount: f32_of(v, &["randomDirectionAmount"]).unwrap_or(0.0),
            spherical_direction_amount: f32_of(v, &["sphericalDirectionAmount"]).unwrap_or(0.0),
            random_position_amount: f32_of(v, &["randomPositionAmount"]).unwrap_or(0.0),
            normal_offset: f32_of(v, &["normalOffset"]).unwrap_or(0.0),
            mesh: pptr_of(v, &["mesh"]).filter(|p| !p.is_null()),
            rest: residual(v, SHAPE_MODELLED),
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("enabled", Val::Bool(self.enabled)),
            ("type", i(self.shape_type)),
            ("angle", Val::F32(self.angle)),
            ("radius", Val::F32(self.radius)),
            ("radiusThickness", Val::F32(self.radius_thickness)),
            ("arc", Val::F32(self.arc)),
            ("arcMode", i(self.arc_mode)),
            ("arcSpread", Val::F32(self.arc_spread)),
            ("length", Val::F32(self.length)),
            ("boxThickness", self.box_thickness.to_val()),
            ("donutRadius", Val::F32(self.donut_radius)),
            ("position", self.position.to_val()),
            ("rotation", self.rotation.to_val()),
            ("scale", self.scale.to_val()),
            ("alignToDirection", Val::Bool(self.align_to_direction)),
            (
                "randomDirectionAmount",
                Val::F32(self.random_direction_amount),
            ),
            (
                "sphericalDirectionAmount",
                Val::F32(self.spherical_direction_amount),
            ),
            (
                "randomPositionAmount",
                Val::F32(self.random_position_amount),
            ),
            ("normalOffset", Val::F32(self.normal_offset)),
            ("mesh", self.mesh.unwrap_or_default().to_val()),
        ])
    }
}

/// `VelocityOverLifetimeModule`: a velocity added over the particle's life
/// (curve time is the lifetime fraction).
#[derive(Clone, Debug, PartialEq)]
pub struct VelocityOverLifetimeModule {
    /// `enabled`.
    pub enabled: bool,
    /// `x` / `y` / `z` linear velocity per axis.
    pub x: MinMaxCurve,
    /// See [`Self::x`].
    pub y: MinMaxCurve,
    /// See [`Self::x`].
    pub z: MinMaxCurve,
    /// `orbitalX` / `orbitalY` / `orbitalZ` orbital velocity (radians/sec).
    pub orbital_x: MinMaxCurve,
    /// See [`Self::orbital_x`].
    pub orbital_y: MinMaxCurve,
    /// See [`Self::orbital_x`].
    pub orbital_z: MinMaxCurve,
    /// `radial`: velocity away from the emitter centre.
    pub radial: MinMaxCurve,
    /// `speedModifier`: multiplier on the particle's current speed.
    pub speed_modifier: MinMaxCurve,
    /// `inWorldSpace`: evaluate in world axes instead of emitter axes.
    pub in_world_space: bool,
    /// Fields not modelled above.
    pub rest: Residual,
}

impl Default for VelocityOverLifetimeModule {
    fn default() -> VelocityOverLifetimeModule {
        VelocityOverLifetimeModule {
            enabled: false,
            x: MinMaxCurve::default(),
            y: MinMaxCurve::default(),
            z: MinMaxCurve::default(),
            orbital_x: MinMaxCurve::default(),
            orbital_y: MinMaxCurve::default(),
            orbital_z: MinMaxCurve::default(),
            radial: MinMaxCurve::default(),
            speed_modifier: MinMaxCurve::constant(1.0),
            in_world_space: false,
            rest: Residual::default(),
        }
    }
}

const VELOCITY_MODELLED: &[&str] = &[
    "enabled",
    "x",
    "y",
    "z",
    "orbitalX",
    "orbitalY",
    "orbitalZ",
    "radial",
    "speedModifier",
    "inWorldSpace",
    "space",
];

impl Model for VelocityOverLifetimeModule {
    fn from_val(v: &Val) -> Result<VelocityOverLifetimeModule> {
        Ok(VelocityOverLifetimeModule {
            enabled: bool_of(v, &["enabled"]).unwrap_or(true),
            x: model_of(v, &["x"]).unwrap_or_default(),
            y: model_of(v, &["y"]).unwrap_or_default(),
            z: model_of(v, &["z"]).unwrap_or_default(),
            orbital_x: model_of(v, &["orbitalX"]).unwrap_or_default(),
            orbital_y: model_of(v, &["orbitalY"]).unwrap_or_default(),
            orbital_z: model_of(v, &["orbitalZ"]).unwrap_or_default(),
            radial: model_of(v, &["radial"]).unwrap_or_default(),
            speed_modifier: model_of(v, &["speedModifier"])
                .unwrap_or_else(|| MinMaxCurve::constant(1.0)),
            in_world_space: bool_of(v, &["inWorldSpace"])
                .or_else(|| i32_of(v, &["space"]).map(|s| s == 1))
                .unwrap_or(false),
            rest: residual(v, VELOCITY_MODELLED),
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("enabled", Val::Bool(self.enabled)),
            ("x", self.x.to_val()),
            ("y", self.y.to_val()),
            ("z", self.z.to_val()),
            ("orbitalX", self.orbital_x.to_val()),
            ("orbitalY", self.orbital_y.to_val()),
            ("orbitalZ", self.orbital_z.to_val()),
            ("radial", self.radial.to_val()),
            ("speedModifier", self.speed_modifier.to_val()),
            ("inWorldSpace", Val::Bool(self.in_world_space)),
        ])
    }
}

/// `ColorOverLifetimeModule`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColorOverLifetimeModule {
    /// `enabled`.
    pub enabled: bool,
    /// `color`: multiplied into the start colour over the lifetime.
    pub color: MinMaxGradient,
    /// Fields not modelled above.
    pub rest: Residual,
}

impl Model for ColorOverLifetimeModule {
    fn from_val(v: &Val) -> Result<ColorOverLifetimeModule> {
        Ok(ColorOverLifetimeModule {
            enabled: bool_of(v, &["enabled"]).unwrap_or(true),
            color: model_of(v, &["color"]).unwrap_or_default(),
            rest: residual(v, &["enabled", "color"]),
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("enabled", Val::Bool(self.enabled)),
            ("color", self.color.to_val()),
        ])
    }
}

/// `SizeOverLifetimeModule`: a size multiplier over the lifetime.
#[derive(Clone, Debug, PartialEq)]
pub struct SizeOverLifetimeModule {
    /// `enabled`.
    pub enabled: bool,
    /// `size`: the uniform multiplier (when not [`Self::separate_axes`]).
    pub size: MinMaxCurve,
    /// `x` / `y` / `z` per-axis multipliers (separate-axes mode).
    pub x: MinMaxCurve,
    /// See [`Self::x`].
    pub y: MinMaxCurve,
    /// See [`Self::x`].
    pub z: MinMaxCurve,
    /// `separateAxes`.
    pub separate_axes: bool,
    /// Fields not modelled above.
    pub rest: Residual,
}

impl Default for SizeOverLifetimeModule {
    fn default() -> SizeOverLifetimeModule {
        SizeOverLifetimeModule {
            enabled: false,
            size: MinMaxCurve::constant(1.0),
            x: MinMaxCurve::constant(1.0),
            y: MinMaxCurve::constant(1.0),
            z: MinMaxCurve::constant(1.0),
            separate_axes: false,
            rest: Residual::default(),
        }
    }
}

const SIZE_MODELLED: &[&str] = &["enabled", "size", "x", "y", "z", "separateAxes"];

impl Model for SizeOverLifetimeModule {
    fn from_val(v: &Val) -> Result<SizeOverLifetimeModule> {
        let one = || MinMaxCurve::constant(1.0);
        Ok(SizeOverLifetimeModule {
            enabled: bool_of(v, &["enabled"]).unwrap_or(true),
            size: model_of(v, &["size"]).unwrap_or_else(one),
            x: model_of(v, &["x"]).unwrap_or_else(one),
            y: model_of(v, &["y"]).unwrap_or_else(one),
            z: model_of(v, &["z"]).unwrap_or_else(one),
            separate_axes: bool_of(v, &["separateAxes"]).unwrap_or(false),
            rest: residual(v, SIZE_MODELLED),
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("enabled", Val::Bool(self.enabled)),
            ("size", self.size.to_val()),
            ("x", self.x.to_val()),
            ("y", self.y.to_val()),
            ("z", self.z.to_val()),
            ("separateAxes", Val::Bool(self.separate_axes)),
        ])
    }
}

/// `RotationOverLifetimeModule`: angular velocity over the lifetime
/// (radians/sec as serialized).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RotationOverLifetimeModule {
    /// `enabled`.
    pub enabled: bool,
    /// `x`: the Z-axis (billboard roll) angular velocity when not separate.
    pub x: MinMaxCurve,
    /// `y` (separate-axes mode).
    pub y: MinMaxCurve,
    /// `z` (separate-axes mode).
    pub z: MinMaxCurve,
    /// `separateAxes`.
    pub separate_axes: bool,
    /// Fields not modelled above.
    pub rest: Residual,
}

const ROTATION_MODELLED: &[&str] = &["enabled", "x", "y", "z", "separateAxes"];

impl Model for RotationOverLifetimeModule {
    fn from_val(v: &Val) -> Result<RotationOverLifetimeModule> {
        Ok(RotationOverLifetimeModule {
            enabled: bool_of(v, &["enabled"]).unwrap_or(true),
            x: model_of(v, &["x"]).unwrap_or_default(),
            y: model_of(v, &["y"]).unwrap_or_default(),
            z: model_of(v, &["z"]).unwrap_or_default(),
            separate_axes: bool_of(v, &["separateAxes"]).unwrap_or(false),
            rest: residual(v, ROTATION_MODELLED),
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("enabled", Val::Bool(self.enabled)),
            ("x", self.x.to_val()),
            ("y", self.y.to_val()),
            ("z", self.z.to_val()),
            ("separateAxes", Val::Bool(self.separate_axes)),
        ])
    }
}

/// `ForceOverLifetimeModule`: a constant acceleration over the lifetime.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ForceOverLifetimeModule {
    /// `enabled`.
    pub enabled: bool,
    /// `x` / `y` / `z` acceleration per axis.
    pub x: MinMaxCurve,
    /// See [`Self::x`].
    pub y: MinMaxCurve,
    /// See [`Self::x`].
    pub z: MinMaxCurve,
    /// `inWorldSpace`.
    pub in_world_space: bool,
    /// `randomized`: re-draw the force every frame instead of per particle.
    pub randomized: bool,
    /// Fields not modelled above.
    pub rest: Residual,
}

const FORCE_MODELLED: &[&str] = &[
    "enabled",
    "x",
    "y",
    "z",
    "inWorldSpace",
    "space",
    "randomized",
];

impl Model for ForceOverLifetimeModule {
    fn from_val(v: &Val) -> Result<ForceOverLifetimeModule> {
        Ok(ForceOverLifetimeModule {
            enabled: bool_of(v, &["enabled"]).unwrap_or(true),
            x: model_of(v, &["x"]).unwrap_or_default(),
            y: model_of(v, &["y"]).unwrap_or_default(),
            z: model_of(v, &["z"]).unwrap_or_default(),
            in_world_space: bool_of(v, &["inWorldSpace"])
                .or_else(|| i32_of(v, &["space"]).map(|s| s == 1))
                .unwrap_or(false),
            randomized: bool_of(v, &["randomized"]).unwrap_or(false),
            rest: residual(v, FORCE_MODELLED),
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("enabled", Val::Bool(self.enabled)),
            ("x", self.x.to_val()),
            ("y", self.y.to_val()),
            ("z", self.z.to_val()),
            ("inWorldSpace", Val::Bool(self.in_world_space)),
            ("randomized", Val::Bool(self.randomized)),
        ])
    }
}

/// A typed `ParticleSystem`. The main module is flattened into this struct
/// (that is how Unity serializes it); the nested modules are fields.
#[derive(Clone, Debug, PartialEq)]
pub struct ParticleSystem {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Enabled`.
    pub enabled: bool,
    /// `lengthInSec`: one emission cycle's duration.
    pub duration: f32,
    /// `looping`.
    pub looping: bool,
    /// `prewarm`: start as if one cycle had already run (looping only).
    pub prewarm: bool,
    /// `startDelay`.
    pub start_delay: MinMaxCurve,
    /// `startLifetime`.
    pub start_lifetime: MinMaxCurve,
    /// `startSpeed`.
    pub start_speed: MinMaxCurve,
    /// `startSize` (uniform; see [`Self::start_size_3d`]).
    pub start_size: MinMaxCurve,
    /// `startSizeX` / `startSizeY` / `startSizeZ` (3D mode).
    pub start_size_x: MinMaxCurve,
    /// See [`Self::start_size_x`].
    pub start_size_y: MinMaxCurve,
    /// See [`Self::start_size_x`].
    pub start_size_z: MinMaxCurve,
    /// `startSize3D`.
    pub start_size_3d: bool,
    /// `startRotation`: billboard roll at spawn, radians as serialized.
    pub start_rotation: MinMaxCurve,
    /// `startRotationX` / `startRotationY` / `startRotationZ` (3D mode, radians).
    pub start_rotation_x: MinMaxCurve,
    /// See [`Self::start_rotation_x`].
    pub start_rotation_y: MinMaxCurve,
    /// See [`Self::start_rotation_x`].
    pub start_rotation_z: MinMaxCurve,
    /// `startRotation3D`.
    pub start_rotation_3d: bool,
    /// `randomizeRotationDirection`: chance a particle spins the other way.
    pub randomize_rotation_direction: f32,
    /// `startColor`.
    pub start_color: MinMaxGradient,
    /// `gravityModifier`: multiplier on the scene gravity (9.81 down).
    pub gravity_modifier: MinMaxCurve,
    /// `simulationSpace`: one of [`simulation_space`].
    pub simulation_space: i32,
    /// `simulationSpeed`.
    pub simulation_speed: f32,
    /// `maxNumParticles`: the hard particle cap.
    pub max_particles: i32,
    /// `playOnAwake`.
    pub play_on_awake: bool,
    /// `autoRandomSeed`.
    pub auto_random_seed: bool,
    /// `randomSeed` (used when `auto_random_seed` is off).
    pub random_seed: u32,
    /// `scalingMode` (0 hierarchy, 1 local, 2 shape).
    pub scaling_mode: i32,
    /// `EmissionModule`.
    pub emission: EmissionModule,
    /// `ShapeModule`.
    pub shape: ShapeModule,
    /// `VelocityOverLifetimeModule`.
    pub velocity_over_lifetime: VelocityOverLifetimeModule,
    /// `ColorOverLifetimeModule`.
    pub color_over_lifetime: ColorOverLifetimeModule,
    /// `SizeOverLifetimeModule`.
    pub size_over_lifetime: SizeOverLifetimeModule,
    /// `RotationOverLifetimeModule`.
    pub rotation_over_lifetime: RotationOverLifetimeModule,
    /// `ForceOverLifetimeModule`.
    pub force_over_lifetime: ForceOverLifetimeModule,
    /// Fields not modelled above (unmodelled modules included).
    pub rest: Residual,
}

const SYSTEM_MODELLED: &[&str] = &[
    "m_GameObject",
    "m_Enabled",
    "lengthInSec",
    "duration",
    "looping",
    "prewarm",
    "startDelay",
    "startLifetime",
    "startSpeed",
    "startSize",
    "startSizeX",
    "startSizeY",
    "startSizeZ",
    "startSize3D",
    "startRotation",
    "startRotationX",
    "startRotationY",
    "startRotationZ",
    "startRotation3D",
    "randomizeRotationDirection",
    "startColor",
    "gravityModifier",
    "simulationSpace",
    "simulationSpeed",
    "maxNumParticles",
    "m_MaxNumParticles",
    "playOnAwake",
    "autoRandomSeed",
    "randomSeed",
    "m_RandomSeed",
    "scalingMode",
    "EmissionModule",
    "ShapeModule",
    "VelocityOverLifetimeModule",
    "ColorOverLifetimeModule",
    "SizeOverLifetimeModule",
    "RotationOverLifetimeModule",
    "ForceOverLifetimeModule",
];

impl Model for ParticleSystem {
    fn from_val(v: &Val) -> Result<ParticleSystem> {
        // Older Unity nested the main fields in `InitialModule`; read through
        // it when the top level does not carry them.
        let initial = v.get("InitialModule").cloned();
        let main = |names: &[&str]| -> Option<&Val> {
            names.iter().find_map(|n| v.get(n)).or_else(|| {
                initial
                    .as_ref()
                    .and_then(|m| names.iter().find_map(|n| m.get(n)))
            })
        };
        let main_f32 = |names: &[&str]| main(names).and_then(Val::as_f32);
        let main_i32 = |names: &[&str]| main(names).and_then(Val::as_i64).map(|n| n as i32);
        let main_bool = |names: &[&str]| main(names).and_then(Val::as_bool);
        let main_curve = |names: &[&str], fallback: f32| {
            main(names)
                .and_then(|val| MinMaxCurve::from_val(val).ok())
                .unwrap_or_else(|| MinMaxCurve::constant(fallback))
        };
        Ok(ParticleSystem {
            game_object: pptr_of(v, &["m_GameObject"]).unwrap_or_default(),
            enabled: bool_of(v, &["m_Enabled"]).unwrap_or(true),
            duration: main_f32(&["lengthInSec", "duration"]).unwrap_or(5.0),
            looping: main_bool(&["looping"]).unwrap_or(true),
            prewarm: main_bool(&["prewarm"]).unwrap_or(false),
            start_delay: main_curve(&["startDelay"], 0.0),
            start_lifetime: main_curve(&["startLifetime"], 5.0),
            start_speed: main_curve(&["startSpeed"], 5.0),
            start_size: main_curve(&["startSize"], 1.0),
            start_size_x: main_curve(&["startSizeX"], 1.0),
            start_size_y: main_curve(&["startSizeY"], 1.0),
            start_size_z: main_curve(&["startSizeZ"], 1.0),
            start_size_3d: main_bool(&["startSize3D"]).unwrap_or(false),
            start_rotation: main_curve(&["startRotation"], 0.0),
            start_rotation_x: main_curve(&["startRotationX"], 0.0),
            start_rotation_y: main_curve(&["startRotationY"], 0.0),
            start_rotation_z: main_curve(&["startRotationZ"], 0.0),
            start_rotation_3d: main_bool(&["startRotation3D"]).unwrap_or(false),
            randomize_rotation_direction: main_f32(&["randomizeRotationDirection"]).unwrap_or(0.0),
            start_color: main(&["startColor"])
                .and_then(|val| MinMaxGradient::from_val(val).ok())
                .unwrap_or_default(),
            gravity_modifier: main_curve(&["gravityModifier"], 0.0),
            simulation_space: main_i32(&["simulationSpace"]).unwrap_or(simulation_space::LOCAL),
            simulation_speed: main_f32(&["simulationSpeed"]).unwrap_or(1.0),
            max_particles: main_i32(&["maxNumParticles", "m_MaxNumParticles"]).unwrap_or(1000),
            play_on_awake: main_bool(&["playOnAwake"]).unwrap_or(true),
            auto_random_seed: main_bool(&["autoRandomSeed"]).unwrap_or(true),
            random_seed: main_i32(&["randomSeed", "m_RandomSeed"]).unwrap_or(0) as u32,
            scaling_mode: main_i32(&["scalingMode"]).unwrap_or(0),
            emission: model_of(v, &["EmissionModule"]).unwrap_or_default(),
            shape: model_of(v, &["ShapeModule"]).unwrap_or_default(),
            velocity_over_lifetime: model_of(v, &["VelocityOverLifetimeModule"])
                .unwrap_or_default(),
            color_over_lifetime: model_of(v, &["ColorOverLifetimeModule"]).unwrap_or_default(),
            size_over_lifetime: model_of(v, &["SizeOverLifetimeModule"]).unwrap_or_default(),
            rotation_over_lifetime: model_of(v, &["RotationOverLifetimeModule"])
                .unwrap_or_default(),
            force_over_lifetime: model_of(v, &["ForceOverLifetimeModule"]).unwrap_or_default(),
            rest: residual(v, SYSTEM_MODELLED),
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_GameObject", self.game_object.to_val()),
            ("m_Enabled", Val::Bool(self.enabled)),
            ("lengthInSec", Val::F32(self.duration)),
            ("looping", Val::Bool(self.looping)),
            ("prewarm", Val::Bool(self.prewarm)),
            ("startDelay", self.start_delay.to_val()),
            ("startLifetime", self.start_lifetime.to_val()),
            ("startSpeed", self.start_speed.to_val()),
            ("startSize", self.start_size.to_val()),
            ("startSizeX", self.start_size_x.to_val()),
            ("startSizeY", self.start_size_y.to_val()),
            ("startSizeZ", self.start_size_z.to_val()),
            ("startSize3D", Val::Bool(self.start_size_3d)),
            ("startRotation", self.start_rotation.to_val()),
            ("startRotationX", self.start_rotation_x.to_val()),
            ("startRotationY", self.start_rotation_y.to_val()),
            ("startRotationZ", self.start_rotation_z.to_val()),
            ("startRotation3D", Val::Bool(self.start_rotation_3d)),
            (
                "randomizeRotationDirection",
                Val::F32(self.randomize_rotation_direction),
            ),
            ("startColor", self.start_color.to_val()),
            ("gravityModifier", self.gravity_modifier.to_val()),
            ("simulationSpace", i(self.simulation_space)),
            ("simulationSpeed", Val::F32(self.simulation_speed)),
            ("maxNumParticles", i(self.max_particles)),
            ("playOnAwake", Val::Bool(self.play_on_awake)),
            ("autoRandomSeed", Val::Bool(self.auto_random_seed)),
            ("randomSeed", i(i64::from(self.random_seed))),
            ("scalingMode", i(self.scaling_mode)),
            ("EmissionModule", self.emission.to_val()),
            ("ShapeModule", self.shape.to_val()),
            (
                "VelocityOverLifetimeModule",
                self.velocity_over_lifetime.to_val(),
            ),
            ("ColorOverLifetimeModule", self.color_over_lifetime.to_val()),
            ("SizeOverLifetimeModule", self.size_over_lifetime.to_val()),
            (
                "RotationOverLifetimeModule",
                self.rotation_over_lifetime.to_val(),
            ),
            ("ForceOverLifetimeModule", self.force_over_lifetime.to_val()),
        ])
    }
}

impl crate::object::Class for ParticleSystem {
    const CLASS_ID: i32 = ids::PARTICLE_SYSTEM;
}

/// A typed `ParticleSystemRenderer`. Renderer-base fields other than the
/// material list and sorting stay in [`Self::rest`].
#[derive(Clone, Debug, PartialEq)]
pub struct ParticleSystemRenderer {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_Materials` (the first draws the particles).
    pub materials: Vec<PPtr>,
    /// `m_RenderMode`: one of [`render_mode`].
    pub render_mode: i32,
    /// `m_SortMode`: one of [`sort_mode`].
    pub sort_mode: i32,
    /// `m_SortingOrder`.
    pub sorting_order: i32,
    /// `m_SortingFudge`.
    pub sorting_fudge: f32,
    /// `m_MinParticleSize` (fraction of the viewport).
    pub min_particle_size: f32,
    /// `m_MaxParticleSize` (fraction of the viewport; 0 = no clamp in newer Unity).
    pub max_particle_size: f32,
    /// `m_VelocityScale` (stretched billboards).
    pub velocity_scale: f32,
    /// `m_LengthScale` (stretched billboards).
    pub length_scale: f32,
    /// `m_CameraVelocityScale` (stretched billboards).
    pub camera_velocity_scale: f32,
    /// `m_NormalDirection` (1 = toward the camera).
    pub normal_direction: f32,
    /// `m_Flip` (per-axis flip chance).
    pub flip: Vec3,
    /// `m_Pivot` (billboard pivot offset).
    pub pivot: Vec3,
    /// `m_Mesh` (mesh render mode), when assigned.
    pub mesh: Option<PPtr>,
    /// `m_EnableGPUInstancing`.
    pub enable_gpu_instancing: bool,
    /// `m_AllowRoll`.
    pub allow_roll: bool,
    /// `m_RenderAlignment` (0 view, 1 world, 2 local, 3 facing, 4 velocity).
    pub render_alignment: i32,
    /// Fields not modelled above.
    pub rest: Residual,
}

const RENDERER_MODELLED: &[&str] = &[
    "m_GameObject",
    "m_Enabled",
    "m_Materials",
    "m_RenderMode",
    "m_SortMode",
    "m_SortingOrder",
    "m_SortingFudge",
    "m_MinParticleSize",
    "m_MaxParticleSize",
    "m_VelocityScale",
    "m_LengthScale",
    "m_CameraVelocityScale",
    "m_NormalDirection",
    "m_Flip",
    "m_Pivot",
    "m_Mesh",
    "m_EnableGPUInstancing",
    "m_AllowRoll",
    "m_RenderAlignment",
];

impl Model for ParticleSystemRenderer {
    fn from_val(v: &Val) -> Result<ParticleSystemRenderer> {
        let materials = match v.get("m_Materials") {
            Some(Val::Arr(items)) => items
                .iter()
                .filter_map(|item| PPtr::from_val(item).ok())
                .collect(),
            _ => Vec::new(),
        };
        Ok(ParticleSystemRenderer {
            game_object: pptr_of(v, &["m_GameObject"]).unwrap_or_default(),
            enabled: bool_of(v, &["m_Enabled"]).unwrap_or(true),
            materials,
            render_mode: i32_of(v, &["m_RenderMode"]).unwrap_or(render_mode::BILLBOARD),
            sort_mode: i32_of(v, &["m_SortMode"]).unwrap_or(sort_mode::NONE),
            sorting_order: i32_of(v, &["m_SortingOrder"]).unwrap_or(0),
            sorting_fudge: f32_of(v, &["m_SortingFudge"]).unwrap_or(0.0),
            min_particle_size: f32_of(v, &["m_MinParticleSize"]).unwrap_or(0.0),
            max_particle_size: f32_of(v, &["m_MaxParticleSize"]).unwrap_or(0.5),
            velocity_scale: f32_of(v, &["m_VelocityScale"]).unwrap_or(0.0),
            length_scale: f32_of(v, &["m_LengthScale"]).unwrap_or(2.0),
            camera_velocity_scale: f32_of(v, &["m_CameraVelocityScale"]).unwrap_or(0.0),
            normal_direction: f32_of(v, &["m_NormalDirection"]).unwrap_or(1.0),
            flip: vec3_of(v, &["m_Flip"]).unwrap_or(Vec3::new(0.0, 0.0, 0.0)),
            pivot: vec3_of(v, &["m_Pivot"]).unwrap_or(Vec3::new(0.0, 0.0, 0.0)),
            mesh: pptr_of(v, &["m_Mesh"]).filter(|p| !p.is_null()),
            enable_gpu_instancing: bool_of(v, &["m_EnableGPUInstancing"]).unwrap_or(false),
            allow_roll: bool_of(v, &["m_AllowRoll"]).unwrap_or(true),
            render_alignment: i32_of(v, &["m_RenderAlignment"]).unwrap_or(0),
            rest: residual(v, RENDERER_MODELLED),
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_GameObject", self.game_object.to_val()),
            ("m_Enabled", Val::Bool(self.enabled)),
            ("m_Materials", models_val(&self.materials)),
            ("m_RenderMode", i(self.render_mode)),
            ("m_SortMode", i(self.sort_mode)),
            ("m_SortingOrder", i(self.sorting_order)),
            ("m_SortingFudge", Val::F32(self.sorting_fudge)),
            ("m_MinParticleSize", Val::F32(self.min_particle_size)),
            ("m_MaxParticleSize", Val::F32(self.max_particle_size)),
            ("m_VelocityScale", Val::F32(self.velocity_scale)),
            ("m_LengthScale", Val::F32(self.length_scale)),
            (
                "m_CameraVelocityScale",
                Val::F32(self.camera_velocity_scale),
            ),
            ("m_NormalDirection", Val::F32(self.normal_direction)),
            ("m_Flip", self.flip.to_val()),
            ("m_Pivot", self.pivot.to_val()),
            ("m_Mesh", self.mesh.unwrap_or_default().to_val()),
            (
                "m_EnableGPUInstancing",
                Val::Bool(self.enable_gpu_instancing),
            ),
            ("m_AllowRoll", Val::Bool(self.allow_roll)),
            ("m_RenderAlignment", i(self.render_alignment)),
        ])
    }
}

impl crate::object::Class for ParticleSystemRenderer {
    const CLASS_ID: i32 = ids::PARTICLE_SYSTEM_RENDERER;
}

/// A struct value helper for tests in this module.
pub fn system_val(fields: Vec<(&str, Val)>) -> Val {
    obj(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve_val(state: i32, scalar: f32, min_scalar: f32) -> Val {
        MinMaxCurve {
            state,
            scalar,
            min_scalar,
            ..MinMaxCurve::constant(scalar)
        }
        .to_val()
    }

    #[test]
    fn min_max_curve_modes_evaluate() {
        let constant = MinMaxCurve::constant(3.0);
        assert_eq!(constant.evaluate(0.5, 0.9), 3.0);

        let two = MinMaxCurve {
            state: curve_mode::TWO_CONSTANTS,
            scalar: 4.0,
            min_scalar: 2.0,
            ..MinMaxCurve::constant(4.0)
        };
        assert_eq!(two.evaluate(0.0, 0.0), 2.0);
        assert_eq!(two.evaluate(0.0, 0.5), 3.0);
        assert_eq!(two.evaluate(0.0, 1.0), 4.0);

        // Curve mode: the curve is scaled by `scalar`.
        let curved = MinMaxCurve {
            state: curve_mode::CURVE,
            scalar: 10.0,
            max_curve: AnimationCurve::constant(0.25),
            ..MinMaxCurve::constant(10.0)
        };
        assert_eq!(curved.evaluate(0.3, 0.0), 2.5);

        let two_curves = MinMaxCurve {
            state: curve_mode::TWO_CURVES,
            scalar: 2.0,
            min_curve: AnimationCurve::constant(0.0),
            max_curve: AnimationCurve::constant(1.0),
            ..MinMaxCurve::constant(2.0)
        };
        assert_eq!(two_curves.evaluate(0.0, 0.25), 0.5);
    }

    #[test]
    fn min_max_gradient_modes_evaluate() {
        let red = Color {
            r: 1.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };
        let blue = Color {
            r: 0.0,
            g: 0.0,
            b: 1.0,
            a: 0.5,
        };
        let two = MinMaxGradient {
            state: gradient_mode::TWO_COLORS,
            min_color: red,
            max_color: blue,
            ..MinMaxGradient::color(red)
        };
        let mid = two.evaluate(0.0, 0.5);
        assert_eq!(mid, [0.5, 0.0, 0.5, 0.75]);
        assert_eq!(
            MinMaxGradient::color(red).evaluate(0.7, 0.2),
            [1.0, 0.0, 0.0, 1.0]
        );
    }

    #[test]
    fn particle_system_reads_modules_and_defaults() {
        let v = obj(vec![
            (
                "m_GameObject",
                PPtr {
                    file_id: 0,
                    path_id: 9,
                }
                .to_val(),
            ),
            ("lengthInSec", Val::F32(2.0)),
            ("looping", Val::Bool(false)),
            (
                "startLifetime",
                curve_val(curve_mode::TWO_CONSTANTS, 3.0, 1.0),
            ),
            ("startSpeed", curve_val(curve_mode::CONSTANT, 7.0, 7.0)),
            ("maxNumParticles", i(250)),
            (
                "EmissionModule",
                obj(vec![
                    ("enabled", Val::Bool(true)),
                    ("rateOverTime", curve_val(curve_mode::CONSTANT, 40.0, 40.0)),
                    (
                        "bursts",
                        Val::Arr(vec![obj(vec![
                            ("time", Val::F32(0.5)),
                            ("count", curve_val(curve_mode::CONSTANT, 12.0, 12.0)),
                            ("cycleCount", i(0)),
                        ])]),
                    ),
                ]),
            ),
            (
                "ShapeModule",
                obj(vec![
                    ("enabled", Val::Bool(true)),
                    ("type", i(shape_type::SPHERE)),
                    ("radius", Val::F32(0.5)),
                ]),
            ),
            // An unmodelled module rides along in the residual.
            ("NoiseModule", obj(vec![("enabled", Val::Bool(true))])),
        ]);
        let system = ParticleSystem::from_val(&v).expect("parse");
        assert_eq!(system.duration, 2.0);
        assert!(!system.looping);
        assert_eq!(system.start_lifetime.evaluate(0.0, 0.5), 2.0);
        assert_eq!(system.start_speed.scalar, 7.0);
        assert_eq!(system.max_particles, 250);
        assert_eq!(system.emission.rate_over_time.scalar, 40.0);
        assert_eq!(system.emission.bursts.len(), 1);
        assert_eq!(system.emission.bursts[0].count.scalar, 12.0);
        assert_eq!(system.emission.bursts[0].cycle_count, 0);
        assert_eq!(system.shape.shape_type, shape_type::SPHERE);
        assert_eq!(system.shape.radius, 0.5);
        // Absent over-lifetime modules default to disabled.
        assert!(!system.color_over_lifetime.enabled);
        assert!(!system.size_over_lifetime.enabled);
        assert!(system.rest.get("NoiseModule").is_some());

        let back = ParticleSystem::from_val(&system.to_val()).expect("re-parse");
        assert_eq!(back.duration, 2.0);
        assert_eq!(back.emission.bursts.len(), 1);
        assert!(back.rest.get("NoiseModule").is_some());
    }

    #[test]
    fn particle_system_renderer_reads_render_mode_and_material() {
        let v = obj(vec![
            (
                "m_GameObject",
                PPtr {
                    file_id: 0,
                    path_id: 9,
                }
                .to_val(),
            ),
            (
                "m_Materials",
                models_val(&[PPtr {
                    file_id: 0,
                    path_id: 42,
                }]),
            ),
            ("m_RenderMode", i(render_mode::STRETCH)),
            ("m_SortMode", i(sort_mode::DISTANCE)),
            ("m_SortingOrder", i(3)),
            ("m_VelocityScale", Val::F32(0.1)),
            ("m_LengthScale", Val::F32(1.5)),
            ("m_CastShadows", i(0)),
        ]);
        let renderer = ParticleSystemRenderer::from_val(&v).expect("parse");
        assert_eq!(renderer.render_mode, render_mode::STRETCH);
        assert_eq!(renderer.sort_mode, sort_mode::DISTANCE);
        assert_eq!(renderer.sorting_order, 3);
        assert_eq!(renderer.materials[0].path_id, 42);
        assert!(renderer.rest.get("m_CastShadows").is_some());
        let back = ParticleSystemRenderer::from_val(&renderer.to_val()).expect("re-parse");
        assert_eq!(back.render_mode, render_mode::STRETCH);
        assert_eq!(back.materials.len(), 1);
    }

    #[test]
    fn malformed_modules_degrade_to_defaults() {
        let v = obj(vec![
            ("EmissionModule", Val::F32(1.0)),
            (
                "ShapeModule",
                obj(vec![("radius", Val::Str("wide".into()))]),
            ),
            ("startLifetime", Val::F32(2.5)),
        ]);
        let system = ParticleSystem::from_val(&v).expect("parse");
        assert_eq!(system.emission.rate_over_time.scalar, 10.0);
        assert_eq!(system.shape.radius, 1.0);
        assert_eq!(system.start_lifetime.scalar, 2.5);
    }
}
