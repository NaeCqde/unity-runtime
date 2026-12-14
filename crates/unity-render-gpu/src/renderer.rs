//! The wgpu renderer: upload a render scene once, then draw it per frame.
//!
//! # Architecture
//!
//! - **Dual shaders**: [`ShaderMode::Pbr`] (metallic-roughness GGX, normal/mask/emission maps) and
//!   [`ShaderMode::Lite`] (Lambert + Blinn-Phong) share the same bind-group layouts and vertex
//!   formats, so switching at runtime requires no re-upload.
//! - **GPU instancing**: static meshes that share geometry and material slots upload their vertex
//!   and index buffers once and draw all visible instances in a single instanced draw call per
//!   LOD bucket via a per-instance vertex buffer (`VertexStepMode::Instance`) carrying the model
//!   matrix and the instance's lightmap scale/offset.
//! - **Baked lightmaps**: a mesh with a second UV set and a lightmap assignment samples its atlas
//!   page (colour, plus the dominant-direction texture in CombinedDirectional scenes) in place of
//!   the ambient term, in both shaders. The quality tier gates it like shadow sampling: off at
//!   [`QualityTier::Low`], on at Medium and High; a mesh without UV2 always falls back to the
//!   analytic ambient term.
//! - **Cascaded directional shadows**: the scene's key directional light (or the viewer's
//!   fallback key light for a scene with no lights) renders up to four shadow cascades —
//!   view-frustum slices fitted with orthographic boxes — into a depth texture array, sampled
//!   with PCF in both shaders (3x3 in PBR, 2x2 in lite, one tap for hard shadows). The tier
//!   decides the cascade count and resolution ceiling and Low renders no shadow map at all;
//!   the light's own shadow type, strength, bias, normal bias and resolution setting are
//!   honoured under that ceiling. A fully baked directional contributes neither direct light
//!   nor a shadow map (both are in the lightmaps), and a mixed directional's baked shadow
//!   mask replaces the realtime cascade for lightmapped receivers. The key light's
//!   `m_ShadowAngle` widens the cascade PCF tap spacing.
//! - **Spot / point shadows** (`world` feature): extra spot lights render a 2D
//!   perspective shadow map and extra point lights a six-face (cube) shadow map,
//!   sampled with PCF in both mesh shaders and both terrain shaders (3x3 in PBR,
//!   2x2 in lite, one tap for hard shadows), honouring each light's strength, bias,
//!   normal bias, near plane, resolution request and `m_ShadowRadius` soft-filter
//!   width. The tier caps how many may cast at once (Low none, Medium two spot and
//!   one point, High four spot and two point) and their resolution ceilings; slots
//!   are assigned per frame by priority (intensity and camera distance), so a
//!   brighter or nearer caster wins a slot over a dimmer or farther one. Fully
//!   baked lights never enter the extra-light loop, so they cast nothing either.
//!   Mirror reflections re-render the same maps through the world pass, and
//!   post-processing composites the already-shadowed HDR frame, so both stay
//!   consistent without extra work.
//! - **Reflection / light probes**: each object samples the reflection probe whose
//!   influence box contains it (selected per object by `unity-scene` at upload; the batch
//!   key carries the probe like the lightmap page) for environment specular in both
//!   shaders, with box projection, and dynamic objects carry their light-probe SH as seven
//!   packed per-instance `vec4`s for indirect diffuse. The tier gates both: off at
//!   [`QualityTier::Low`] (disabled dummy group, zero SH record), on at Medium and High.
//! - **Post-processing** (`world` feature): when the scene carries an effective authored
//!   profile (bloom / tonemapping / vignette from a PPv2 or URP global volume) and the quality
//!   tier is Medium or High, world + 3D UI render into a linear RGBA16F HDR target and a bloom
//!   mip chain plus final composite (exposure, colour adjustments, ACES/Neutral tonemapping,
//!   vignette) produce the frame; screen-space UI draws after, unprocessed. No profile, an empty
//!   profile, or Low tier keeps the direct-to-target path pixel-identical.
//! - **Planar mirrors** (`world` feature): each enabled
//!   [`unity_render_core::world::Mirror`] renders the scene from its reflected view
//!   (oblique near-plane clipping at the mirror plane, flipped front-face convention for
//!   the mirrored winding) into a reflection texture in the same format as the frame
//!   target — linear HDR under post-processing, so bloom/tonemapping apply once over the
//!   composite — and the surface quad samples it projectively. The tier caps the
//!   reflection resolution and count and disables reflections entirely at
//!   [`QualityTier::Low`] (dark fallback surface); mirror-in-mirror recursion is one
//!   level deep. Mirrors are supplied through the scene model or the runtime
//!   [`GpuScene`] API, never guessed from component names.
//! - **Terrain foliage** (`world` feature): painted detail grass draws
//!   as instanced billboards, crossed quads or prototype meshes, thinned
//!   by the quality tier's density/distance/count caps; trees past their
//!   billboard distance draw as instanced billboards (authored texture
//!   when present, a baked or procedural silhouette otherwise).
//! - **Skybox** (`world` feature): the `RenderSettings` skybox (cubemap,
//!   six-sided, panoramic, procedural or gradient) draws as one fullscreen
//!   triangle at far depth before the world geometry, in the main view and
//!   in mirror reflections alike, at every quality tier.
//! - **Frustum culling & distance LOD**: each static instance (and skinned mesh) is tested against
//!   the view frustum every frame, and large static meshes automatically generate spatial-clustered
//!   LOD1/LOD2 index ranges sharing the original vertex buffer.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
#[cfg(any(feature = "png", feature = "gif"))]
use std::path::Path;

use anyhow::{bail, Result};
use bytemuck::{Pod, Zeroable};
use unity_render_core::camera::{Camera, View};
use unity_render_core::culling::{
    select_lod, simplify_indices, vertical_projection_scale, BoundingSphere, Frustum, LodSettings,
};
use unity_render_core::math::{self, Mat4};
use unity_render_core::model::{
    BlendShape, Bone, Material, RenderLayer, RenderScene, ShaderFamily, SkinWeights, Surface,
};
use unity_render_core::ui::{UiDrawList, UiTexture};
use unity_scene::anim;
use unity_scene::skin;
use unity_scene::ugui::{GlyphAtlas, UguiEvent, UguiInteractionState, UguiLayout, UguiScene};
use wgpu::util::DeviceExt;

use crate::shaders::{self, QualityTier, ShaderMode};

/// The format the offscreen path draws into: sRGB, so the shader works in linear and the hardware
/// converts on write.
pub const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// The depth format.
pub(crate) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// The most shadow cascades the shaders and the shadow texture array carry.
pub const MAX_SHADOW_CASCADES: usize = 4;
/// The most spot shadow maps (slots) the shaders and the spot shadow texture
/// array carry; the quality tier caps how many are used at once.
pub const MAX_SPOT_SHADOWS: usize = 4;
/// The most point shadow maps (slots) the shaders and the point shadow
/// texture array carry, six cube faces per slot; the quality tier caps how
/// many are used at once.
pub const MAX_POINT_SHADOWS: usize = 2;
/// The Medium tier's per-cascade shadow resolution; kept as the named default size.
pub const SHADOW_SIZE: u32 = 1024;
/// The stride of the core's interleaved vertex stream: `position, normal, tangent, uv`.
const VERTEX_STRIDE: u64 = 11 * 4;
/// Textures at least this large (in either axis) get mipmaps.
const MIP_MIN_SIZE: u32 = 64;
/// Minimum triangle count of a static submesh before generating automatic LOD1/LOD2 index buffers.
const LOD_MIN_TRIANGLES: usize = 192;
/// The key light's direction, pointing at the surface.
const LIGHT_DIR: [f32; 3] = [-0.4, -0.9, -0.3];

#[cfg(feature = "vr")]
/// Foveated rendering configuration applied exclusively to [`RenderLayer::World`].
///
/// 3D world-space UI ([`RenderLayer::Ui`]) and 2D screen-space overlays ([`UiDrawList`]) are
/// always rendered at full native resolution so UI text and thin lines are never degraded.
///
/// Works on both desktop and VR (set `center` per eye from eye-tracking data for dynamic
/// foveated rendering, or leave at `[0.5, 0.5]` for fixed foveated rendering).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoveationConfig {
    /// Whether foveated rendering is active for [`RenderLayer::World`].
    pub enabled: bool,
    /// Peripheral (outer) resolution scale for the world pass, clamped to `0.2..=1.0`.
    pub outer_scale: f32,
    /// Radius of the native-resolution inner fovea region, in half-viewport-height units
    /// (`0.0..=1.0`, e.g. `0.35`). Set to `0.0` to render the entire world at `outer_scale` in a
    /// single pass while keeping all UI at native resolution.
    pub inner_radius: f32,
    /// Radial transition width between the inner full-resolution fovea and the outer periphery.
    pub feather: f32,
    /// Gaze / fovea centre in normalized screen UV (`[0.0..1.0, 0.0..1.0]`, `[0.5, 0.5]` = centre).
    pub center: [f32; 2],
}

#[cfg(feature = "vr")]
impl Default for FoveationConfig {
    fn default() -> Self {
        Self::disabled()
    }
}

#[cfg(feature = "vr")]
impl FoveationConfig {
    /// Disabled: the 3D world renders directly at native resolution in a single pass.
    pub const fn disabled() -> Self {
        Self {
            enabled: false,
            outer_scale: 1.0,
            inner_radius: 0.35,
            feather: 0.08,
            center: [0.5, 0.5],
        }
    }

    /// Balanced fixed foveated rendering (50% peripheral scale, crisp central fovea).
    pub const fn balanced() -> Self {
        Self {
            enabled: true,
            outer_scale: 0.5,
            inner_radius: 0.38,
            feather: 0.08,
            center: [0.5, 0.5],
        }
    }

    /// Aggressive foveated rendering for low-spec GPUs or high-resolution VR headsets.
    pub const fn aggressive() -> Self {
        Self {
            enabled: true,
            outer_scale: 0.35,
            inner_radius: 0.28,
            feather: 0.06,
            center: [0.5, 0.5],
        }
    }

    /// Uniform resolution scaling of `RenderLayer::World` only (no inner refinement pass), while
    /// all 3D and 2D UI remains at 100% native resolution.
    pub fn world_scale(scale: f32) -> Self {
        let clamped = scale.clamp(0.2, 1.0);
        Self {
            enabled: clamped < 0.999,
            outer_scale: clamped,
            inner_radius: 0.0,
            feather: 0.0,
            center: [0.5, 0.5],
        }
    }

    /// Parse a CLI preset (`off`, `balanced`, `aggressive`, or a float world scale like `0.5`).
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" | "false" => Some(Self::disabled()),
            "on" | "balanced" | "medium" | "default" => Some(Self::balanced()),
            "aggressive" | "high" | "fast" => Some(Self::aggressive()),
            other => other
                .parse::<f32>()
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.2 && *v <= 1.0)
                .map(Self::world_scale),
        }
    }

    /// Whether foveation actually downscales the world pass.
    pub fn is_active(&self) -> bool {
        self.enabled && self.outer_scale < 0.999
    }
}

/// Where skinned vertices are evaluated: the GPU vertex shader (the default, and what a
/// performance-capable environment wants) or the CPU (unity-scene transforms the vertex
/// stream and the renderer uploads it with an identity palette). Switchable at runtime;
/// the same framework is meant to carry later evaluation work (e.g. PhysBone) so a
/// low-spec environment can keep work off a weak GPU and vice versa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SkinningMode {
    #[default]
    Gpu,
    Cpu,
}

/// Per-frame culling, instancing, LOD and UI counters recorded by [`Renderer`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// Total mesh instances in the scene (static instances + skinned meshes).
    pub total_instances: u32,
    /// Instances that survived frustum and distance culling and were submitted to the GPU.
    pub drawn_instances: u32,
    /// Instances rejected by the view frustum.
    pub frustum_culled: u32,
    /// Instances rejected because their projected screen size fell below `min_screen_fraction`.
    pub distance_culled: u32,
    /// Number of `draw_indexed` calls issued across world + UI passes.
    pub draw_calls: u32,
    /// Total triangles submitted across world + UI passes (summed across instances).
    pub triangles: u32,
    /// Number of static world instances drawn at `[LOD0, LOD1, LOD2]`.
    pub lod_counts: [u32; 3],
    /// Number of 3D world-space UI (`RenderLayer::Ui`) instances drawn at native resolution.
    pub ui_3d_instances: u32,
    /// Number of 2D screen-space UI (`UiDrawList`) draw calls issued at native resolution.
    pub ui_2d_draw_calls: u32,
    /// Number of world-component draws (line/trail ribbons, sprite quads) issued.
    pub ribbon_draws: u32,
    /// Terrain surface draws this frame (chunks × splat passes).
    pub terrain_draws: u32,
    /// Tree instances drawn this frame as full meshes.
    pub tree_instances: u32,
    /// Tree instances drawn this frame as billboards (past the terrain's
    /// billboard distance, cross-fade band included).
    pub tree_billboards: u32,
    /// Terrain detail (grass) instances drawn this frame, after the
    /// quality tier's density, distance and count thinning.
    pub detail_instances: u32,
    /// Terrain detail instanced draws issued this frame (one per
    /// prototype or prototype part that drew).
    pub detail_draws: u32,
    /// Particle-system draws issued this frame (one instanced draw each).
    pub particle_draws: u32,
    /// Particles drawn this frame, across all systems.
    pub particles: u32,
    /// Post-processing fullscreen draws this frame (bloom chain plus the
    /// composite); zero when no profile applied or the tier is Low.
    pub post_process_draws: u32,
    /// Planar-mirror reflection passes rendered this frame (one per
    /// mirror whose reflection was drawn, plus the preliminary round
    /// when several mirrors reflect each other); zero at
    /// [`QualityTier::Low`], with mirrors off, or with no mirror in
    /// range and facing the eye.
    pub mirror_reflections: u32,
    /// Mirror surface quads drawn into the frame (including fallback
    /// surfaces that show no reflection).
    pub mirror_quads: u32,
    /// Draw calls issued through the real-shader path (converted Unity
    /// programs); zero when the path is inactive or every material fell
    /// back to reproduction. Included in `draw_calls`.
    pub real_draw_calls: u32,
    /// Skybox background draws this frame (one per world pass that cleared
    /// with a skybox present, mirror reflections included).
    pub skybox_draws: u32,
    /// Spot/point shadow-map depth passes rendered this frame (one per spot
    /// slot, six per point slot, mirror reflections included); zero at
    /// [`QualityTier::Low`] or with no positional shadow caster in range.
    pub positional_shadow_passes: u32,
}

/// The per-frame constants: the view, the key light and its shadow cascades. The layout
/// mirrors `Globals` in both WGSL shaders field for field.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view_proj: [f32; 16],
    /// One light view-projection per shadow cascade; entries past the cascade count are unused.
    cascade_view_proj: [[f32; 16]; MAX_SHADOW_CASCADES],
    cam_pos: [f32; 4],
    /// `xyz` = direction the key light shines along, `w` unused.
    light_dir: [f32; 4],
    /// `x` = ambient, `y` = key, `z` = ground ambient, `w` = unused.
    params: [f32; 4],
    /// `x` = shadow texel size, `y` = depth bias, `z` = shadows on, `w` = shadow strength.
    shadow: [f32; 4],
    /// `x` = cascade count, `y` = normal bias in texels, `z` = soft shadows,
    /// `w` = PCF tap spacing in texels (from the key light's shadow angle).
    shadow_params: [f32; 4],
    /// `rgb` = key light colour times intensity, `w` unused.
    key_color: [f32; 4],
    /// View-distance upper bound of each cascade.
    cascade_splits: [f32; 4],
    /// World-space texel size of each cascade.
    cascade_texel: [f32; 4],
    /// One light view-projection per spot shadow-map slot; entries past the
    /// assigned slots are unused.
    spot_shadow_view_proj: [[f32; 16]; MAX_SPOT_SHADOWS],
    /// Scene lights and fog; zero when the input carried none.
    world: WorldGlobals,
}

/// The shadow settings of the key light, flattened out of the core model so the renderer
/// needs no `world` feature to carry them.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ShadowSettings {
    /// Whether the light renders a shadow map at all (type set, strength non-zero).
    casts: bool,
    /// PCF-filtered (soft) or single-tap (hard) comparison.
    soft: bool,
    /// Shadow darkness multiplier (Unity `m_Strength`).
    strength: f32,
    /// Depth bias (Unity `m_Bias`).
    bias: f32,
    /// Normal bias in shadow texels (Unity `m_NormalBias`).
    normal_bias: f32,
    /// Shadow camera near plane (Unity `m_NearPlane`).
    near_plane: f32,
    /// Texels the light asks for, before the quality tier's ceiling; `None` inherits.
    requested_resolution: Option<u32>,
    /// Soft-shadow filter radius in world units (Unity `m_ShadowRadius`, point/spot).
    radius: f32,
    /// Soft-shadow cone angle in degrees (Unity `m_ShadowAngle`, directional).
    angle: f32,
    /// Mixed bake mode: lightmapped receivers read the baked shadow mask instead of the
    /// realtime cascades.
    mixed: bool,
}

/// The one directional light the frame shades and shadows with: the scene's key
/// directional when it has one, the viewer's fallback key light for a lightless scene
/// (an avatar), or nothing when the scene's sun is fully baked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct KeyLight {
    /// Direction the light shines along.
    pub(crate) dir: [f32; 3],
    /// Colour times intensity.
    pub(crate) color: [f32; 3],
    /// Whether the key light contributes direct light at all.
    pub(crate) enabled: bool,
    shadow: ShadowSettings,
}

impl KeyLight {
    /// The viewer's own key light, for scenes that carry no directional light of their own.
    fn fallback() -> KeyLight {
        KeyLight {
            dir: LIGHT_DIR,
            color: [0.95, 0.95, 0.95],
            enabled: true,
            shadow: ShadowSettings {
                casts: true,
                soft: true,
                strength: 1.0,
                bias: 0.05,
                normal_bias: 0.4,
                near_plane: 0.2,
                requested_resolution: None,
                radius: 0.0,
                angle: 0.0,
                mixed: false,
            },
        }
    }

    /// No key light: the scene's directional light is fully baked, so its direct light is
    /// already in the lightmaps and adding the fallback would double-light the scene.
    /// Only reachable with the `world` feature (or in tests).
    #[cfg(any(feature = "world", test))]
    fn disabled() -> KeyLight {
        KeyLight {
            dir: LIGHT_DIR,
            color: [0.0; 3],
            enabled: false,
            shadow: ShadowSettings {
                casts: false,
                soft: false,
                strength: 0.0,
                bias: 0.05,
                normal_bias: 0.4,
                near_plane: 0.2,
                requested_resolution: None,
                radius: 0.0,
                angle: 0.0,
                mixed: false,
            },
        }
    }
}

/// One frame's shadow cascades: a light view-projection, view-distance split and texel
/// world size per cascade. Pure data, computed from the view so the fitting math is
/// testable without a GPU adapter.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CascadeSet {
    matrices: [[f32; 16]; MAX_SHADOW_CASCADES],
    splits: [f32; 4],
    texel_world: [f32; 4],
    count: usize,
}

impl CascadeSet {
    fn empty() -> CascadeSet {
        CascadeSet {
            matrices: [IDENTITY; MAX_SHADOW_CASCADES],
            splits: [f32::MAX; 4],
            texel_world: [0.0; 4],
            count: 0,
        }
    }
}

/// Per-material uniform constants (shared across every instance that uses the material).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MaterialUniform {
    tint: [f32; 4],
    /// `x` = cutout, `y` = cutoff, `z` = metallic, `w` = smoothness.
    params: [f32; 4],
    /// `rgb` = HDR emission colour, `w` = transparent.
    emission: [f32; 4],
    /// `x` = unlit (1 bypasses lighting and shadows), `yzw` = unused.
    flags: [f32; 4],
}

/// Per-lightmap-page uniform constants: one bind group per atlas page, plus a disabled dummy
/// bound for unlightmapped draws so both shaders keep one bind-group layout.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LightmapUniform {
    /// `x` = enabled, `y` = directional, `z` = intensity multiplier, `w` = shadow mask on.
    params: [f32; 4],
}

impl LightmapUniform {
    /// The disabled page: the shaders keep their analytic ambient term.
    fn disabled() -> LightmapUniform {
        LightmapUniform {
            params: [0.0, 0.0, 1.0, 0.0],
        }
    }
}

/// Per-reflection-probe uniform constants: one bind group per probe, plus a disabled
/// dummy bound for objects outside every probe box so both shaders keep one layout.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ProbeUniform {
    /// `x` = enabled, `y` = intensity, `z` = box projection, `w` = highest cubemap mip.
    params: [f32; 4],
    /// `xyz` = capture position, `w` unused.
    probe_pos: [f32; 4],
    /// `xyz` = influence box minimum corner, `w` unused.
    box_min: [f32; 4],
    /// `xyz` = influence box maximum corner, `w` unused.
    box_max: [f32; 4],
}

impl ProbeUniform {
    /// The disabled probe: the shaders keep their analytic environment term.
    fn disabled() -> ProbeUniform {
        ProbeUniform {
            params: [0.0, 1.0, 0.0, 0.0],
            probe_pos: [0.0; 4],
            box_min: [0.0; 4],
            box_max: [0.0; 4],
        }
    }
}

/// One object's packed light-probe SH: the seven `vec4`s `unity_scene::probes::pack_sh`
/// prepares (the last record's `w` is the enabled flag).
type ShRecord = [[f32; 4]; 7];

/// The SH record of an object with no light probe (or a tier that does not sample them):
/// all zero, enabled flag off.
const NO_SH: ShRecord = [[0.0; 4]; 7];

/// One per-instance vertex record: the model matrix, the lightmap scale/offset (`xy`
/// scale, `zw` offset) mapping the instance's second UV set into its atlas page, the
/// packed light-probe SH record, and the LOD cross-fade weight (`x`; 1 = fully shown,
/// dithered/alpha-faded below that during an authored LODGroup transition).
pub(crate) type InstanceRecord = [f32; 52];

/// Build one [`InstanceRecord`] from a model matrix, a lightmap scale/offset, the
/// object's packed light-probe SH and its LOD fade weight.
fn instance_record(
    model: [f32; 16],
    lightmap_st: [f32; 4],
    sh: ShRecord,
    fade: f32,
) -> InstanceRecord {
    let mut record = [0.0; 52];
    record[..16].copy_from_slice(&model);
    record[16..20].copy_from_slice(&lightmap_st);
    for (i, row) in sh.iter().enumerate() {
        record[20 + i * 4..24 + i * 4].copy_from_slice(row);
    }
    record[48] = fade;
    record
}

/// The scene-wide lighting extras every mesh shader reads: up to [`MAX_LIGHTS`] point/spot/directional
/// lights beyond the single key light, plus fog. All zero when the input carried none, which keeps
/// the shading identical to what it was before world lighting existed.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
pub(crate) struct WorldGlobals {
    /// `xyz` position, `w` kind flag (0 spot, 1 directional, 2 point, 3 rectangle).
    pub(crate) lights_pos: [[f32; 4]; MAX_LIGHTS],
    /// `rgb` colour times intensity, `w` range (0 = unlimited).
    pub(crate) lights_color: [[f32; 4]; MAX_LIGHTS],
    /// `x` outer cone angle rad, `y` inner cone angle rad, `z` unused, `w` unused.
    pub(crate) lights_cone: [[f32; 4]; MAX_LIGHTS],
    /// `xyz` forward axis of each light in world space, `w` unused.
    pub(crate) lights_forward: [[f32; 4]; MAX_LIGHTS],
    /// Per-light shadow record: `x` shadow-map slot assigned this frame (-1 =
    /// none), `y` shadow strength, `z` depth bias, `w` soft flag (-1 = casts
    /// nothing, 0 = hard, 1 = soft PCF).
    pub(crate) lights_shadow: [[f32; 4]; MAX_LIGHTS],
    /// Per-light shadow record, second half: `x` normal bias in shadow texels,
    /// `y` shadow radius in world units (`m_ShadowRadius`), `z` shadow near
    /// plane, `w` shadow far plane.
    pub(crate) lights_shadow2: [[f32; 4]; MAX_LIGHTS],
    /// `x` light count, `y` spot shadow texel size, `z` point shadow texel
    /// size, `w` positional shadows enabled.
    pub(crate) count_and_flags: [f32; 4],
    /// `rgb` fog colour at full density, `w` enabled flag.
    pub(crate) fog_color: [f32; 4],
    /// `x` density, `y` linear start, `z` linear end, `w` mode as float (0 none .. 4 exp2).
    pub(crate) fog_params: [f32; 4],
}

impl WorldGlobals {
    /// An all-zero world block: no extra lights and no fog. The shadow slots
    /// start at -1 (no shadow map) rather than the zeroed 0, so a block that
    /// never went through per-frame slot assignment samples nothing.
    fn zeroed() -> WorldGlobals {
        let mut world = WorldGlobals::default();
        for record in &mut world.lights_shadow {
            record[0] = -1.0;
            record[3] = -1.0;
        }
        world
    }
}

/// The most lights one frame carries into the shader; extras are dropped with a warning at upload.
pub(crate) const MAX_LIGHTS: usize = 8;

/// The linear HDR format the world pass renders into when post-processing
/// is active (`world` feature). Half float keeps emission and bright
/// speculars above 1.0 for the bloom threshold and the tonemapper, and is
/// filterable without an optional device feature.
#[cfg(feature = "world")]
const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Uniform parameters for the post-processing passes (`post_process.wgsl`),
/// mirroring `PostParams` there field for field.
#[cfg(feature = "world")]
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PostParams {
    bloom: [f32; 4],
    bloom_color: [f32; 4],
    grade: [f32; 4],
    grade2: [f32; 4],
    color_filter: [f32; 4],
    vignette: [f32; 4],
    vignette_color: [f32; 4],
    vignette_center: [f32; 4],
    texel: [f32; 4],
}

/// Cached HDR + bloom-mip intermediate targets for post-processing, with
/// the bind group of every pass prebuilt (they only change with the frame
/// size or the bloom plan).
#[cfg(feature = "world")]
struct PostTargets {
    size: (u32, u32),
    bloom_divisor: u32,
    _hdr: wgpu::Texture,
    hdr_view: wgpu::TextureView,
    _bloom: Vec<wgpu::Texture>,
    bloom_views: Vec<wgpu::TextureView>,
    bloom_sizes: Vec<(u32, u32)>,
    prefilter_group: wgpu::BindGroup,
    down_groups: Vec<wgpu::BindGroup>,
    up_groups: Vec<wgpu::BindGroup>,
    composite_group: wgpu::BindGroup,
}

/// The bloom mip plan for one profile at one tier: `(levels, first-mip
/// divisor)`. No effective bloom means no mips at all (the composite still
/// runs for tonemapping / vignette). The authored `diffusion` asks for a
/// level count, the tier caps it, and `fastMode` (or the Medium tier)
/// starts the chain at quarter resolution instead of half.
#[cfg(feature = "world")]
fn bloom_plan(post: &unity_render_core::world::PostProcess, tier: QualityTier) -> (usize, u32) {
    let Some(bloom) = post.bloom.filter(|b| b.is_effective()) else {
        return (0, 2);
    };
    let divisor = if bloom.fast_mode {
        4
    } else {
        tier.bloom_divisor()
    };
    let wanted = bloom.diffusion.round().clamp(1.0, 8.0) as usize;
    (wanted.min(tier.bloom_levels()).max(1), divisor)
}

/// Uniform parameters for the planar mirror surface (`mirror.wgsl`),
/// mirroring `MirrorUniform` there field for field.
#[cfg(feature = "world")]
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MirrorUniform {
    view_proj: [f32; 16],
    /// `xyz` eye position, `w` reflection intensity.
    eye: [f32; 4],
    /// `rgb` tint, `w` has-reflection flag.
    tint: [f32; 4],
    /// `xyz` surface normal, `w` unused.
    normal: [f32; 4],
    /// `rgb` fog colour, `w` fog enabled (the `WorldGlobals` packing).
    fog_color: [f32; 4],
    /// `x` density, `y` linear start, `z` linear end, `w` mode.
    fog_params: [f32; 4],
}

/// One cached reflection target: colour (sampled by the mirror quad) and
/// depth, rebuilt when the size or format it is asked for changes. The
/// bind group is rebuilt with it; it binds the renderer's shared mirror
/// uniform buffer, whose contents are rewritten per quad draw.
#[cfg(feature = "world")]
struct MirrorTarget {
    size: (u32, u32),
    format: wgpu::TextureFormat,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    _depth: wgpu::Texture,
    depth_view: wgpu::TextureView,
    group: wgpu::BindGroup,
}

/// One frame's mirror work: which mirrors got a reflection texture (and
/// in which cached target slot), and what the reflection passes cost.
/// Produced by `Renderer::render_mirrors` before the world pass and
/// consumed by `Renderer::draw_mirror_quads` after it.
#[cfg(feature = "world")]
struct MirrorFrame {
    /// `(mirror index, target slot)` for every mirror whose reflection
    /// was rendered this frame.
    reflected: Vec<(usize, usize)>,
    reflections: u32,
    draw_calls: u32,
    triangles: u32,
}

/// Uniform parameters for the skybox background (`skybox.wgsl`),
/// mirroring `SkyboxUniform` there field for field.
#[cfg(feature = "world")]
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SkyboxUniform {
    inv_view_proj: [f32; 16],
    /// `xyz` eye position, `w` mode (0 cubemap, 1 panoramic, 2 procedural,
    /// 3 gradient).
    eye_mode: [f32; 4],
    tint: [f32; 4],
    sky_color: [f32; 4],
    horizon_color: [f32; 4],
    ground_color: [f32; 4],
    /// `x` exposure, `y` rotation radians, `z` atmosphere thickness,
    /// `w` sun size.
    params: [f32; 4],
    /// `xyz` direction toward the sun, `w` sun convergence.
    sun_dir: [f32; 4],
    /// `rgb` sun colour, `w` fog horizon blend enabled.
    sun_color: [f32; 4],
    fog_color: [f32; 4],
}

/// One uploaded skybox: its bind group (the renderer's shared skybox
/// uniform buffer plus the cube / 2D texture it samples, dummies for the
/// slots its mode does not read) and the mode/parameters snapshot.
#[cfg(feature = "world")]
struct GpuSkybox {
    group: wgpu::BindGroup,
    /// The kept-alive cube view, when the sky samples one.
    _cube_view: Option<wgpu::TextureView>,
    mode: f32,
    sky: unity_render_core::world::Skybox,
}

/// Uniform parameters for the foveated composite pass (`foveate_composite.wgsl`).
#[cfg(feature = "vr")]
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FoveateParams {
    center_radius_feather: [f32; 4],
    fovea_rect: [f32; 4],
    flags: [f32; 4],
}

/// Uniform parameters for the 2D screen-space UI overlay pass (`ui_2d.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Ui2dUniform {
    inv_viewport: [f32; 4],
}

/// GPU vertex layout matching [`unity_render_core::ui::UiVertex`].
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Ui2dVertexGpu {
    position: [f32; 2],
    uv: [f32; 2],
    color: [f32; 4],
}

/// GPU vertex layout for evaluated world-component geometry (ribbons/quads).
#[cfg(feature = "world")]
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct RibbonVertexGpu {
    position: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
}

/// One evaluated component draw ready for the pass: a range of the dynamic
/// ribbon buffers plus the texture and blend mode it draws with.
#[cfg(feature = "world")]
struct RibbonDraw {
    index_start: u32,
    index_count: u32,
    vertex_offset: i32,
    texture: Option<usize>,
    transparent: bool,
}

/// GPU vertex layout for particle geometry: the unit quad (billboard
/// modes) or an authored mesh (mesh mode), position plus UV.
#[cfg(feature = "world")]
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ParticleVertexGpu {
    position: [f32; 3],
    uv: [f32; 2],
}

/// GPU instance layout for one simulated particle. `params` carries the
/// per-system constants (render mode, velocity/length scale, min size) so
/// one shared camera uniform serves every system; `params2` carries the
/// max size and pivot.
#[cfg(feature = "world")]
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ParticleInstanceGpu {
    center: [f32; 3],
    size: [f32; 3],
    rotation: [f32; 3],
    color: [f32; 4],
    velocity: [f32; 3],
    params: [f32; 4],
    params2: [f32; 4],
}

/// One particle system's instanced draw ready for the pass.
#[cfg(feature = "world")]
struct ParticleDraw {
    instance_start: u32,
    instance_count: u32,
    texture: Option<usize>,
    blend: unity_render_core::world::ParticleBlend,
    /// Index into the scene's uploaded particle meshes, for mesh mode.
    mesh: Option<usize>,
}

/// GPU vertex layout for foliage geometry: the crossed-quad unit geometry
/// or an authored prototype mesh part, position plus UV. The second
/// crossed quad is marked by `position.z = 1`.
#[cfg(feature = "world")]
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FoliageVertexGpu {
    position: [f32; 3],
    uv: [f32; 2],
}

/// GPU instance layout for one foliage instance. `params` is
/// `(mode, width, height, alpha cutoff)`; the modes are the ones
/// `foliage.wgsl` documents.
#[cfg(feature = "world")]
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FoliageInstanceGpu {
    model: [f32; 16],
    color: [f32; 4],
    params: [f32; 4],
}

/// Uniform parameters for the foliage shader (`foliage.wgsl`), mirroring
/// `FoliageUniform` there field for field.
#[cfg(feature = "world")]
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FoliageUniform {
    view_proj: [f32; 16],
    cam_right: [f32; 4],
    cam_up: [f32; 4],
    eye: [f32; 4],
    ambient: [f32; 4],
    key_dir: [f32; 4],
    key_color: [f32; 4],
    fog_color: [f32; 4],
    fog_params: [f32; 4],
}

/// Which foliage population a draw belongs to, for the frame stats.
#[cfg(feature = "world")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum FoliageKind {
    Detail,
    TreeBillboard,
}

/// The geometry one foliage draw instances.
#[cfg(feature = "world")]
#[derive(Clone, Copy)]
enum FoliageGeometry {
    /// The shared crossed-quad geometry (billboard modes draw one quad
    /// of it, crossed mode both).
    Quad,
    /// A detail prototype mesh part: `(terrain, prototype, part)`.
    DetailMesh(usize, usize, usize),
}

/// One foliage instanced draw ready for the pass.
#[cfg(feature = "world")]
struct FoliageDraw {
    instance_start: u32,
    instance_count: u32,
    index_count: u32,
    /// Scene texture index, or `None` for the white fallback (the
    /// procedural modes ignore it).
    texture: Option<usize>,
    /// A ready-made texture bind group (a baked tree billboard), which
    /// wins over `texture` when present.
    texture_group: Option<wgpu::BindGroup>,
    geometry: FoliageGeometry,
    kind: FoliageKind,
    /// Cross-fading tree billboards blend; everything else is cutout
    /// opaque with depth writes.
    transparent: bool,
}

/// One uploaded detail-prototype mesh part, reduced to what the foliage
/// shader needs: position/UV geometry plus the first submesh material's
/// texture, tint and cutoff.
#[cfg(feature = "world")]
struct GpuDetailPart {
    vertex: wgpu::Buffer,
    index: wgpu::Buffer,
    index_count: u32,
    texture: Option<usize>,
    color: [f32; 4],
    cutoff: f32,
    transform: Mat4,
}

/// One uploaded detail prototype.
#[cfg(feature = "world")]
struct GpuDetailPrototype {
    texture: Option<usize>,
    render_mode: i32,
    is_mesh: bool,
    parts: Vec<GpuDetailPart>,
}

/// One evaluated detail instance with its world placement precomputed at
/// upload, so a frame only filters and packs.
#[cfg(feature = "world")]
struct GpuDetailInstance {
    /// Terrain-local evaluated instance (size, colour, threshold).
    local: unity_scene::terrain::DetailInstance,
    /// World-space base position.
    base: [f32; 3],
    /// World-space bounding sphere centre (base plus half height).
    center: [f32; 3],
    radius: f32,
}

/// Per-splat-pass uniform constants: four layers' tiling and surface
/// parameters. The layout mirrors `TerrainUniform` in both terrain shaders.
#[cfg(feature = "world")]
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TerrainUniform {
    /// Per layer: `xy` texture repeats across the terrain, `zw` offset.
    tile: [[f32; 4]; 4],
    /// Per layer: metallic, smoothness, normal scale, has-normal flag.
    surface: [[f32; 4]; 4],
    /// Per layer: specular RGB, has-mask flag.
    specular: [[f32; 4]; 4],
    /// `x` layers in this pass, `y` first-pass flag, `zw` unused.
    params: [f32; 4],
}

/// One uploaded terrain chunk: geometry plus its LOD index ranges.
#[cfg(feature = "world")]
struct GpuTerrainChunk {
    vertex: wgpu::Buffer,
    uv2: wgpu::Buffer,
    index: wgpu::Buffer,
    /// Index ranges by density: `[full, half, quarter]`.
    lod_ranges: Vec<Range<u32>>,
    center: [f32; 3],
    radius: f32,
}

/// One uploaded tree-prototype part.
#[cfg(feature = "world")]
struct GpuTerrainTreePart {
    vertex: wgpu::Buffer,
    uv2: wgpu::Buffer,
    index: wgpu::Buffer,
    submeshes: Vec<GpuSkinnedSubmesh>,
    transform: Mat4,
}

/// One uploaded tree prototype's billboard data, parallel to
/// [`GpuTerrain::tree_prototypes`].
#[cfg(feature = "world")]
struct GpuTreePrototypeInfo {
    /// Prototype-local bounds over all parts (zero when partless).
    bounds_min: [f32; 3],
    bounds_max: [f32; 3],
    /// Authored billboard texture index, when the prefab carried one.
    billboard_texture: Option<usize>,
    /// Baked billboard bind group, when the renderer rendered the mesh
    /// parts into an impostor at upload.
    billboard_group: Option<wgpu::BindGroup>,
    /// The baked billboard view, kept alive for its bind group.
    _billboard_view: Option<wgpu::TextureView>,
    /// Tint over the billboard image.
    billboard_color: [f32; 4],
    /// Alpha cutoff for the billboard image.
    billboard_cutoff: f32,
}

/// The billboard fade weight of one tree at `distance` from the eye:
/// `None` while the full mesh alone draws, `Some(alpha)` once the
/// billboard joins (alpha ramping over the cross-fade length past the
/// tier-scaled billboard distance, 1 when the mesh stops). A terrain
/// that authored no billboard distance never billboards.
#[cfg(feature = "world")]
fn tree_billboard_alpha(terrain: &GpuTerrain, distance: f32, tier: QualityTier) -> Option<f32> {
    if terrain.tree_billboard_distance <= 0.0 {
        return None;
    }
    let start = terrain.tree_billboard_distance * tier.tree_billboard_distance_scale();
    if distance < start {
        return None;
    }
    if terrain.tree_cross_fade_length <= 0.0 {
        return Some(1.0);
    }
    Some(((distance - start) / terrain.tree_cross_fade_length).clamp(0.0, 1.0))
}

/// One uploaded terrain: surface chunks with their splat-pass bind groups,
/// and tree prototypes with their instances.
#[cfg(feature = "world")]
struct GpuTerrain {
    transform: Mat4,
    chunks: Vec<GpuTerrainChunk>,
    /// One bind group per splat pass (four layers each, additive after the
    /// first).
    passes: Vec<wgpu::BindGroup>,
    lightmap: Option<usize>,
    lightmap_st: [f32; 4],
    reflection_probe: Option<usize>,
    sh: ShRecord,
    casts_shadow: bool,
    draw_heightmap: bool,
    draw_trees: bool,
    tree_distance: f32,
    tree_billboard_distance: f32,
    tree_cross_fade_length: f32,
    /// Tree prototypes, each a list of parts.
    tree_prototypes: Vec<Vec<GpuTerrainTreePart>>,
    /// Billboard data per tree prototype, parallel to `tree_prototypes`.
    tree_prototype_info: Vec<GpuTreePrototypeInfo>,
    trees: Vec<unity_render_core::world::TerrainTreeInstance>,
    /// Per-instance terrain-local matrix, precomputed at upload.
    tree_local: Vec<Mat4>,
    /// Per-instance world bounding sphere `(centre, radius)` for culling.
    tree_bounds: Vec<([f32; 3], f32)>,
    detail_prototype_count: usize,
    /// Detail prototypes with their mesh parts, parallel to the core
    /// terrain's prototypes.
    detail_prototypes: Vec<GpuDetailPrototype>,
    /// Evaluated detail instances, sorted by their stable density
    /// threshold so a tier's density fraction is a prefix.
    detail_instances: Vec<GpuDetailInstance>,
    /// Authored detail draw distance (0 = the Unity default).
    detail_distance: f32,
    /// Terrain axis scales `(x, y, z)` lengths, for sizing billboards.
    axis_scale: [f32; 3],
}

/// One frame's terrain draw plan: which chunks (at which LOD) and which
/// tree instances (grouped by prototype part) draw, as ranges into the
/// shared instance buffer.
#[cfg(feature = "world")]
#[derive(Default)]
struct TerrainPlan {
    /// `(chunk index, lod, first instance)`.
    chunks: Vec<(usize, usize, u32)>,
    /// `(prototype index, part index, first instance, count)`.
    trees: Vec<(usize, usize, u32, u32)>,
}

/// Cached offscreen intermediate targets used by foveated rendering of [`RenderLayer::World`].
#[cfg(feature = "vr")]
struct FoveateTargets {
    format: wgpu::TextureFormat,
    outer_size: (u32, u32),
    inner_size: (u32, u32),
    _outer_color: wgpu::Texture,
    outer_color_view: wgpu::TextureView,
    _outer_depth: wgpu::Texture,
    outer_depth_view: wgpu::TextureView,
    _inner_color: wgpu::Texture,
    inner_color_view: wgpu::TextureView,
    _inner_depth: wgpu::Texture,
    inner_depth_view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

/// The four colour pipelines of one `(target format, shader mode)` pair.
struct ColorPipelines {
    static_opaque: wgpu::RenderPipeline,
    static_blend: wgpu::RenderPipeline,
    skinned_opaque: wgpu::RenderPipeline,
    skinned_blend: wgpu::RenderPipeline,
}

/// A 2D UI texture owned by [`Renderer`] that supports zero-leak in-place dynamic updates.
struct GpuUiTexture {
    texture: wgpu::Texture,
    _view: wgpu::TextureView,
    group: wgpu::BindGroup,
    width: u32,
    height: u32,
    srgb: bool,
}

/// The uploader and the pipelines: create one and reuse it for every scene.
pub struct Renderer {
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    draw_layout: wgpu::BindGroupLayout,
    bones_layout: wgpu::BindGroupLayout,
    shadow_layout: wgpu::BindGroupLayout,
    /// Kept for building per-page groups at upload; unused in a build without the world feature.
    _lightmap_layout: wgpu::BindGroupLayout,
    /// The disabled lightmap page, bound whenever a draw does not sample a baked page.
    dummy_lightmap: wgpu::BindGroup,
    _dummy_lightmap_views: [wgpu::TextureView; 3],
    /// Kept for building per-probe groups at upload; unused without the world feature.
    _probe_layout: wgpu::BindGroupLayout,
    /// The disabled reflection probe, bound whenever a draw samples no probe cubemap.
    dummy_probe: wgpu::BindGroup,
    _dummy_probe_view: wgpu::TextureView,
    /// A 1x1 depth texture array bound as the shadow map during the shadow pass itself,
    /// whose pipeline layout includes the shadow group (the real shadow map is the depth
    /// target there and cannot also be sampled).
    dummy_shadow: wgpu::BindGroup,
    _dummy_shadow_view: wgpu::TextureView,
    pipeline_layout: wgpu::PipelineLayout,
    pbr_module: wgpu::ShaderModule,
    lite_module: wgpu::ShaderModule,
    static_buffers: Vec<wgpu::VertexBufferLayout<'static>>,
    skinned_buffers: Vec<wgpu::VertexBufferLayout<'static>>,
    /// Colour pipelines cached by `(target format, shader mode)`.
    pipelines: RefCell<HashMap<(wgpu::TextureFormat, ShaderMode, bool), ColorPipelines>>,
    shadow_static: wgpu::RenderPipeline,
    shadow_skinned: wgpu::RenderPipeline,
    pub(crate) sampler: wgpu::Sampler,
    shadow_sampler: wgpu::Sampler,
    dummy_bones: wgpu::BindGroup,
    globals_buffer: wgpu::Buffer,
    pub(crate) globals_group: wgpu::BindGroup,
    shadow_globals_buffer: wgpu::Buffer,
    shadow_globals_group: wgpu::BindGroup,
    /// Dynamic GPU vertex buffer carrying per-instance `mat4x4<f32>` model matrices.
    instance_buffer: RefCell<wgpu::Buffer>,
    instance_capacity: Cell<usize>,
    /// CPU scratch space reused across frames.
    pub(crate) instance_scratch: RefCell<Vec<InstanceRecord>>,
    palette: RefCell<Vec<[f32; 16]>>,
    palette_flat: RefCell<Vec<f32>>,
    /// CPU/GPU evaluation switch for skinning (see [`SkinningMode`]).
    skinning_mode: Cell<SkinningMode>,
    /// User-selected precision level for approximation paths.
    precision: Cell<unity_render_core::Precision>,
    /// The mode the uploaded skinned buffers currently reflect; a change forces re-upload.
    skinning_applied: Cell<Option<SkinningMode>>,
    /// CPU scratch for the CPU skinning path's transformed vertex stream.
    skin_scratch: RefCell<Vec<f32>>,
    /// CPU scratch for the blend-shape-morphed bind-pose stream a skinned
    /// mesh's skinning (CPU or GPU) starts from.
    morph_scratch: RefCell<Vec<f32>>,
    /// Runtime-switchable shading model (`Pbr` or `Lite`).
    shader_mode: Cell<ShaderMode>,
    /// The reproduction-path quality tier: light cap, shadow gating and the default shader mode.
    pub(crate) quality: Cell<QualityTier>,
    /// An explicit shader-mode override set through [`Renderer::set_shader_mode`]; `None` means the
    /// tier and the materials' families decide every pass.
    pub(crate) shader_override: Cell<Option<ShaderMode>>,
    /// Runtime-switchable frustum culling and distance LOD settings.
    lod_settings: Cell<LodSettings>,
    /// Runtime-switchable foveated rendering config (applied to `RenderLayer::World` only).
    #[cfg(feature = "vr")]
    foveation: Cell<FoveationConfig>,
    /// Whether ScreenSpace uGUI canvases are rendered automatically during draw passes.
    ugui_enabled: Cell<bool>,
    /// Stats recorded by the most recent draw call(s).
    last_stats: Cell<FrameStats>,
    /// Runtime switch for the real-shader path (see `crate::real_draw`).
    pub(crate) real_shaders_enabled: Cell<bool>,
    /// The last frame time `prepare` was given, for `_Time` built-ins.
    pub(crate) frame_time: Cell<f32>,
    /// The last frame-time step, for `unity_DeltaTime`.
    pub(crate) frame_delta: Cell<f32>,
    // --- Foveated composite resources (VR view only) ---
    clamp_sampler: wgpu::Sampler,
    #[cfg(feature = "vr")]
    foveate_layout: wgpu::BindGroupLayout,
    #[cfg(feature = "vr")]
    foveate_pipeline_layout: wgpu::PipelineLayout,
    #[cfg(feature = "vr")]
    foveate_module: wgpu::ShaderModule,
    #[cfg(feature = "vr")]
    foveate_pipelines: RefCell<HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>>,
    #[cfg(feature = "vr")]
    foveate_params_buffer: wgpu::Buffer,
    #[cfg(feature = "vr")]
    foveate_targets: RefCell<Option<FoveateTargets>>,
    // --- Full-resolution 2D UI overlay resources ---
    ui_2d_tex_layout: wgpu::BindGroupLayout,
    ui_2d_pipeline_layout: wgpu::PipelineLayout,
    ui_2d_module: wgpu::ShaderModule,
    ui_2d_pipelines: RefCell<HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>>,
    ui_2d_uniform_buffer: wgpu::Buffer,
    ui_2d_uniform_group: wgpu::BindGroup,
    ui_2d_vertex_buffer: RefCell<wgpu::Buffer>,
    ui_2d_vertex_capacity: Cell<usize>,
    ui_2d_index_buffer: RefCell<wgpu::Buffer>,
    ui_2d_index_capacity: Cell<usize>,
    ui_2d_vertex_scratch: RefCell<Vec<Ui2dVertexGpu>>,
    _ui_white_view: wgpu::TextureView,
    ui_white_group: wgpu::BindGroup,
    ui_textures: RefCell<Vec<GpuUiTexture>>,
    // --- World-component ribbon resources (`world` feature only) ---
    #[cfg(feature = "world")]
    ribbon_module: wgpu::ShaderModule,
    #[cfg(feature = "world")]
    ribbon_pipeline_layout: wgpu::PipelineLayout,
    #[cfg(feature = "world")]
    ribbon_pipelines: RefCell<HashMap<(wgpu::TextureFormat, bool), wgpu::RenderPipeline>>,
    /// Terrain splat-pass bind-group layout (group 1 of the terrain
    /// shaders) and pipeline layout (globals, splat, shadows, lightmap,
    /// probe), with the PBR/lite modules and per-format pipelines keyed by
    /// `(format, mode, additive pass)`.
    #[cfg(feature = "world")]
    terrain_layout: wgpu::BindGroupLayout,
    #[cfg(feature = "world")]
    terrain_pipeline_layout: wgpu::PipelineLayout,
    #[cfg(feature = "world")]
    terrain_pbr_module: wgpu::ShaderModule,
    #[cfg(feature = "world")]
    terrain_lite_module: wgpu::ShaderModule,
    #[cfg(feature = "world")]
    terrain_pipelines:
        RefCell<HashMap<(wgpu::TextureFormat, ShaderMode, bool, bool), wgpu::RenderPipeline>>,
    #[cfg(feature = "world")]
    ribbon_uniform_buffer: wgpu::Buffer,
    #[cfg(feature = "world")]
    ribbon_uniform_group: wgpu::BindGroup,
    #[cfg(feature = "world")]
    ribbon_vertex_buffer: RefCell<wgpu::Buffer>,
    #[cfg(feature = "world")]
    ribbon_vertex_capacity: Cell<usize>,
    #[cfg(feature = "world")]
    ribbon_index_buffer: RefCell<wgpu::Buffer>,
    #[cfg(feature = "world")]
    ribbon_index_capacity: Cell<usize>,
    // --- ParticleSystem resources (`world` feature only) ---
    #[cfg(feature = "world")]
    particle_module: wgpu::ShaderModule,
    #[cfg(feature = "world")]
    particle_pipeline_layout: wgpu::PipelineLayout,
    /// Particle pipelines keyed by `(format, blend)` where blend is
    /// 0 alpha, 1 additive, 2 opaque.
    #[cfg(feature = "world")]
    particle_pipelines: RefCell<HashMap<(wgpu::TextureFormat, u8), wgpu::RenderPipeline>>,
    #[cfg(feature = "world")]
    particle_uniform_buffer: wgpu::Buffer,
    #[cfg(feature = "world")]
    particle_uniform_group: wgpu::BindGroup,
    #[cfg(feature = "world")]
    particle_instance_buffer: RefCell<wgpu::Buffer>,
    #[cfg(feature = "world")]
    particle_instance_capacity: Cell<usize>,
    #[cfg(feature = "world")]
    particle_quad_vertex: wgpu::Buffer,
    #[cfg(feature = "world")]
    particle_quad_index: wgpu::Buffer,
    // --- Terrain foliage resources (`world` feature only) ---
    #[cfg(feature = "world")]
    foliage_module: wgpu::ShaderModule,
    #[cfg(feature = "world")]
    foliage_pipeline_layout: wgpu::PipelineLayout,
    /// Foliage pipelines keyed by `(format, transparent)`.
    #[cfg(feature = "world")]
    foliage_pipelines: RefCell<HashMap<(wgpu::TextureFormat, bool), wgpu::RenderPipeline>>,
    #[cfg(feature = "world")]
    foliage_uniform_buffer: wgpu::Buffer,
    #[cfg(feature = "world")]
    foliage_uniform_group: wgpu::BindGroup,
    #[cfg(feature = "world")]
    foliage_instance_buffer: RefCell<wgpu::Buffer>,
    #[cfg(feature = "world")]
    foliage_instance_capacity: Cell<usize>,
    #[cfg(feature = "world")]
    foliage_quad_vertex: wgpu::Buffer,
    #[cfg(feature = "world")]
    foliage_quad_index: wgpu::Buffer,
    // --- Post-processing resources (`world` feature only) ---
    #[cfg(feature = "world")]
    post_layout: wgpu::BindGroupLayout,
    #[cfg(feature = "world")]
    post_pipeline_layout: wgpu::PipelineLayout,
    #[cfg(feature = "world")]
    post_module: wgpu::ShaderModule,
    /// Post pipelines keyed by `(entry point, target format)`.
    #[cfg(feature = "world")]
    post_pipelines: RefCell<HashMap<(&'static str, wgpu::TextureFormat), wgpu::RenderPipeline>>,
    #[cfg(feature = "world")]
    post_params_buffer: wgpu::Buffer,
    #[cfg(feature = "world")]
    post_targets: RefCell<Option<PostTargets>>,
    /// 1x1 black view bound in the bloom slot of passes that do not read it.
    #[cfg(feature = "world")]
    _post_dummy_view: wgpu::TextureView,
    // --- Planar mirror resources (`world` feature only) ---
    /// Runtime on/off for mirror reflections (the surface quads still
    /// draw, as the dark fallback, so the mirror stays an object).
    #[cfg(feature = "world")]
    mirrors_enabled: Cell<bool>,
    #[cfg(feature = "world")]
    mirror_module: wgpu::ShaderModule,
    #[cfg(feature = "world")]
    mirror_layout: wgpu::BindGroupLayout,
    #[cfg(feature = "world")]
    mirror_pipeline_layout: wgpu::PipelineLayout,
    /// Mirror surface pipelines keyed by target format.
    #[cfg(feature = "world")]
    mirror_pipelines: RefCell<HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>>,
    #[cfg(feature = "world")]
    mirror_uniform_buffer: wgpu::Buffer,
    /// Dynamic quad vertex buffer (four world-space corners, rewritten
    /// per mirror draw).
    #[cfg(feature = "world")]
    mirror_vertex_buffer: wgpu::Buffer,
    #[cfg(feature = "world")]
    mirror_index_buffer: wgpu::Buffer,
    /// Cached reflection targets, one slot per simultaneously reflected
    /// mirror (slot order is the frame's active-mirror order).
    #[cfg(feature = "world")]
    mirror_targets: RefCell<Vec<MirrorTarget>>,
    /// Bind group over a 1x1 black texture, for fallback mirror surfaces.
    #[cfg(feature = "world")]
    mirror_dummy_group: wgpu::BindGroup,
    #[cfg(feature = "world")]
    _mirror_dummy_view: wgpu::TextureView,
    // --- Skybox resources (`world` feature only) ---
    #[cfg(feature = "world")]
    skybox_module: wgpu::ShaderModule,
    #[cfg(feature = "world")]
    skybox_layout: wgpu::BindGroupLayout,
    #[cfg(feature = "world")]
    skybox_pipeline_layout: wgpu::PipelineLayout,
    /// Skybox pipelines keyed by target format.
    #[cfg(feature = "world")]
    skybox_pipelines: RefCell<HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>>,
    #[cfg(feature = "world")]
    skybox_uniform_buffer: wgpu::Buffer,
}

impl Renderer {
    /// Open a GPU device with no window, for the offscreen path.
    /// Rendering defaults to the primary device (discrete GPU first).
    pub fn new() -> Result<Self> {
        Self::new_with_device(&crate::GpuDeviceSelector::Auto)
    }

    /// Like [`Self::new`], on the selected GPU device
    /// (`--gpu-device`-style selector; unmatched selectors fall back
    /// to the primary device with a warning on stderr).
    pub fn new_with_device(selector: &crate::GpuDeviceSelector) -> Result<Self> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = request_adapter(&instance, None, selector)?;
        Self::build(adapter)
    }

    /// Open a GPU device for a window, and create the surface it draws into.
    pub fn for_surface(
        target: impl Into<wgpu::SurfaceTarget<'static>>,
    ) -> Result<(Self, wgpu::Surface<'static>, wgpu::SurfaceConfiguration)> {
        Self::for_surface_with_device(target, &crate::GpuDeviceSelector::Auto)
    }

    /// Like [`Self::for_surface`], rendering on the selected GPU
    /// device. The default keeps rendering on the discrete GPU;
    /// background compute can be assigned to the iGPU separately
    /// (see `gpu_devices` and `--backend <feature>=gpu:igpu`).
    pub fn for_surface_with_device(
        target: impl Into<wgpu::SurfaceTarget<'static>>,
        selector: &crate::GpuDeviceSelector,
    ) -> Result<(Self, wgpu::Surface<'static>, wgpu::SurfaceConfiguration)> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let surface = instance.create_surface(target)?;
        let adapter = request_adapter(&instance, Some(&surface), selector)?;
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.has_srgb_suffix())
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| anyhow::anyhow!("the surface offers no texture format"))?;
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else if caps.present_modes.contains(&wgpu::PresentMode::Immediate) {
            wgpu::PresentMode::Immediate
        } else {
            wgpu::PresentMode::Fifo
        };
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: Default::default(),
            width: 1,
            height: 1,
            present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps
                .alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Opaque),
            view_formats: vec![],
        };
        let renderer = Self::build(adapter)?;
        Ok((renderer, surface, config))
    }

    /// Resize and reconfigure a window surface. A zero size (a minimised window) is ignored.
    pub fn configure_surface(
        &self,
        surface: &wgpu::Surface<'_>,
        config: &mut wgpu::SurfaceConfiguration,
        width: u32,
        height: u32,
    ) {
        if width == 0 || height == 0 {
            return;
        }
        config.width = width;
        config.height = height;
        surface.configure(&self.device, config);
    }

    /// Current shading model ([`ShaderMode::Pbr`] or [`ShaderMode::Lite`]).
    pub fn shader_mode(&self) -> ShaderMode {
        self.shader_mode.get()
    }

    /// Switch between [`ShaderMode::Pbr`] and [`ShaderMode::Lite`] at runtime. This is an explicit
    /// override: it wins over the quality tier and over the materials' families until cleared with
    /// [`Renderer::clear_shader_override`], which puts the decision back on the tier.
    pub fn set_shader_mode(&self, mode: ShaderMode) {
        self.shader_override.set(Some(mode));
        self.shader_mode.set(mode);
    }

    /// Drop an explicit [`Renderer::set_shader_mode`] override so the quality tier and the materials'
    /// families choose the shading model again.
    pub fn clear_shader_override(&self) {
        self.shader_override.set(None);
        self.shader_mode
            .set(self.quality.get().default_shader_mode());
    }

    /// Current reproduction-path quality tier (light cap, shadows, post-process, default mode).
    pub fn quality(&self) -> QualityTier {
        self.quality.get()
    }

    /// Set the reproduction-path quality tier at runtime. Lowering a tier caps the lights carried into
    /// the shader block and stops shadow rendering and sampling; raising it to
    /// [`QualityTier::High`] additionally allows PBR shading for PBR-capable surface shaders when
    /// no mode override is set. Shadow cascade textures are allocated at upload for the tier in
    /// effect then, so set the tier before [`Renderer::upload`] to get its full cascade count and
    /// resolution; raising it afterwards samples at most the allocated cascades.
    pub fn set_quality(&self, tier: QualityTier) {
        self.quality.set(tier);
        if self.shader_override.get().is_none() {
            self.shader_mode.set(tier.default_shader_mode());
        }
    }

    /// Current CPU/GPU skinning evaluation mode.
    pub fn skinning_mode(&self) -> SkinningMode {
        self.skinning_mode.get()
    }

    /// Switch skinning evaluation between CPU and GPU at runtime (takes effect next frame).
    pub fn set_skinning_mode(&self, mode: SkinningMode) {
        self.skinning_mode.set(mode);
    }

    /// Current user-selected precision level.
    pub fn precision(&self) -> unity_render_core::Precision {
        self.precision.get()
    }

    /// Set the precision level for approximation paths: CPU skinning
    /// influences, texture mip skipping at upload, and (via the
    /// caller) LOD thresholds, hidden-mesh ray counts and foveation.
    /// Set before [`Renderer::upload`] for the texture effect;
    /// skinning takes effect next frame. Default
    /// [`unity_render_core::Precision::Exact`] preserves output.
    pub fn set_precision(&self, precision: unity_render_core::Precision) {
        self.precision.set(precision);
    }

    /// Current frustum culling and distance LOD settings.
    pub fn lod_settings(&self) -> LodSettings {
        self.lod_settings.get()
    }

    /// Update frustum culling and distance LOD settings at runtime.
    pub fn set_lod_settings(&self, settings: LodSettings) {
        self.lod_settings.set(settings);
    }

    /// Current foveated rendering configuration (applied to [`RenderLayer::World`] only).
    #[cfg(feature = "vr")]
    pub fn foveation(&self) -> FoveationConfig {
        self.foveation.get()
    }

    /// Update foveated rendering settings at runtime (zero re-upload; takes effect next frame).
    #[cfg(feature = "vr")]
    pub fn set_foveation(&self, config: FoveationConfig) {
        self.foveation.set(config);
    }

    /// Whether ScreenSpace uGUI canvases are rendered automatically during draw passes.
    pub fn ugui_enabled(&self) -> bool {
        self.ugui_enabled.get()
    }

    /// Enable or disable ScreenSpace uGUI canvas rendering at runtime.
    pub fn set_ugui_enabled(&self, enabled: bool) {
        self.ugui_enabled.set(enabled);
    }

    /// Whether the real-shader path is switched on (default on). It still
    /// needs the `real-shaders` feature, a tier above
    /// [`QualityTier::Low`], and no explicit shader-mode override to draw;
    /// see [`Renderer::material_route_labels`] for the per-material result.
    pub fn real_shaders_enabled(&self) -> bool {
        self.real_shaders_enabled.get()
    }

    /// Switch the real-shader path on or off at runtime. Off draws every
    /// material through the reproduction path, exactly as a build without
    /// the feature does.
    pub fn set_real_shaders_enabled(&self, enabled: bool) {
        self.real_shaders_enabled.set(enabled);
    }

    /// One debug label per uploaded material (plus the trailing default),
    /// saying which path draws it under the current configuration and why:
    /// `[real] Body (converted SPIR-V (lilToon / FORWARD))` or
    /// `[repro:Toon] Body (no SPIR-V program in bundle)`.
    pub fn material_route_labels(&self, scene: &GpuScene) -> Vec<String> {
        let active = self.real_shaders_active();
        scene
            .materials
            .iter()
            .zip(&scene.material_names)
            .map(|(material, name)| {
                if !active && material.route.route == crate::real_shaders::ShaderRoute::Real {
                    let reason = if !cfg!(feature = "real-shaders") {
                        "real-shaders feature disabled in this build"
                    } else if !self.real_shaders_enabled.get() {
                        "real-shader path switched off"
                    } else if self.quality.get() == QualityTier::Low {
                        "quality tier Low uses the reproduction path"
                    } else {
                        "explicit shader-mode override uses the reproduction path"
                    };
                    format!("[repro:{:?}] {name} ({reason})", material.route.family)
                } else {
                    material.route.debug_label(name)
                }
            })
            .collect()
    }

    /// Whether planar-mirror reflections render (default on; the quality
    /// tier still gates them, and Low never reflects).
    #[cfg(feature = "world")]
    pub fn mirrors_enabled(&self) -> bool {
        self.mirrors_enabled.get()
    }

    /// Turn mirror reflections on or off at runtime. Off still draws
    /// each mirror's surface as a dark fallback quad — the mirror stays
    /// an object in the world, it just stops costing a scene draw. To
    /// remove a mirror entirely, disable it on the scene
    /// ([`GpuScene::set_mirror_enabled`]).
    #[cfg(feature = "world")]
    pub fn set_mirrors_enabled(&self, enabled: bool) {
        self.mirrors_enabled.set(enabled);
    }

    fn create_ui_texture_raw(
        &self,
        width: u32,
        height: u32,
        srgb: bool,
        rgba: &[u8],
    ) -> GpuUiTexture {
        let (width, height) = (width.max(1), height.max(1));
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ui 2d texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let group = self.ui_texture_group(&view);
        GpuUiTexture {
            texture,
            _view: view,
            group,
            width,
            height,
            srgb,
        }
    }

    /// Upload a custom RGBA8 texture for use in 2D [`UiDrawList`] overlays (icons, font atlases,
    /// HUD panels). Returns a [`UiTexture::Custom`] handle valid for the lifetime of this renderer.
    pub fn upload_ui_texture(&self, texture: &unity_render_core::Texture) -> UiTexture {
        self.upload_ui_texture_bytes(texture.width, texture.height, texture.srgb, &texture.data)
    }

    /// Upload raw RGBA8 bytes as a single-mip 2D UI texture, returning a [`UiTexture::Custom`]
    /// handle that can later be updated in-place via [`Self::update_ui_texture_bytes`].
    pub fn upload_ui_texture_bytes(
        &self,
        width: u32,
        height: u32,
        srgb: bool,
        rgba: &[u8],
    ) -> UiTexture {
        let gpu = self.create_ui_texture_raw(width, height, srgb, rgba);
        let mut list = self.ui_textures.borrow_mut();
        let id = list.len() as u32;
        list.push(gpu);
        UiTexture::Custom(id)
    }

    /// Update an existing [`UiTexture::Custom`] slot in-place.
    ///
    /// When `(width, height, srgb)` match the existing GPU texture, pixel data is uploaded via
    /// `queue.write_texture` with zero texture reallocation; otherwise the slot is replaced
    /// in-place, dropping the previous GPU texture cleanly.
    pub fn update_ui_texture_bytes(
        &self,
        handle: UiTexture,
        width: u32,
        height: u32,
        srgb: bool,
        rgba: &[u8],
    ) -> bool {
        let UiTexture::Custom(id) = handle else {
            return false;
        };
        let mut list = self.ui_textures.borrow_mut();
        let Some(entry) = list.get_mut(id as usize) else {
            return false;
        };
        let (w, h) = (width.max(1), height.max(1));
        if entry.width == w && entry.height == h && entry.srgb == srgb {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &entry.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
        } else {
            *entry = self.create_ui_texture_raw(w, h, srgb, rgba);
        }
        true
    }

    /// Culling, instancing, LOD and UI counters from the last frame.
    pub fn last_stats(&self) -> FrameStats {
        self.last_stats.get()
    }

    fn build(adapter: wgpu::Adapter) -> Result<Self> {
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("unity-render"),
                required_features: wgpu::Features::empty(),
                required_limits: adapter.limits(),
                ..Default::default()
            }))?;

        let uniform_entry =
            |binding: u32, visibility: wgpu::ShaderStages| wgpu::BindGroupLayoutEntry {
                binding,
                visibility,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            };
        let texture_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT)],
        });
        let draw_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("material"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
                texture_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture_entry(3),
                texture_entry(4),
                texture_entry(5),
            ],
        });
        let bones_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bones"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        // Depth texture arrays: one layer per directional shadow cascade
        // (binding 0), one per spot shadow slot (binding 2) and six cube
        // faces per point shadow slot (binding 3), sharing the comparison
        // sampler at binding 1.
        let depth_array_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        };
        let shadow_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow"),
            entries: &[
                depth_array_entry(0),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                depth_array_entry(2),
                depth_array_entry(3),
            ],
        });

        let lightmap_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lightmap"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
                texture_entry(1),
                texture_entry(2),
                // Binding 4 is the baked shadow mask; binding 3 below is the shared sampler.
                texture_entry(4),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let probe_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("reflection probe"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::Cube,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let compile_shader = |label: &str, src: &str| -> Result<wgpu::ShaderModule> {
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(src.into()),
            });
            if let Some(error) = pollster::block_on(scope.pop()) {
                let info = pollster::block_on(module.get_compilation_info());
                bail!("shader `{label}` failed to compile: {error}\n{info:#?}");
            }
            Ok(module)
        };
        let pbr_module = compile_shader("pbr", shaders::PBR)?;
        let lite_module = compile_shader("lite", shaders::LITE)?;
        #[cfg(feature = "vr")]
        let foveate_module = compile_shader("foveate_composite", shaders::FOVEATE_COMPOSITE)?;
        let ui_2d_module = compile_shader("ui_2d", shaders::UI_2D)?;
        #[cfg(feature = "world")]
        let ribbon_module = compile_shader("ribbon", shaders::RIBBON)?;
        #[cfg(feature = "world")]
        let particle_module = compile_shader("particle", shaders::PARTICLE)?;
        #[cfg(feature = "world")]
        let foliage_module = compile_shader("foliage", shaders::FOLIAGE)?;
        #[cfg(feature = "world")]
        let post_module = compile_shader("post_process", shaders::POST_PROCESS)?;
        #[cfg(feature = "world")]
        let mirror_module = compile_shader("mirror", shaders::MIRROR)?;
        #[cfg(feature = "world")]
        let skybox_module = compile_shader("skybox", shaders::SKYBOX)?;

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("unity-render"),
            bind_group_layouts: &[
                Some(&globals_layout),
                Some(&draw_layout),
                Some(&bones_layout),
                Some(&shadow_layout),
                Some(&lightmap_layout),
                Some(&probe_layout),
            ],
            immediate_size: 0,
        });

        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: VERTEX_STRIDE,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 12,
                    shader_location: 1,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 24,
                    shader_location: 2,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 36,
                    shader_location: 3,
                },
            ],
        };
        // The second UV set (lightmap UVs) travels in its own buffer so meshes without one
        // upload zeros instead of widening the interleaved vertex stream every consumer shares.
        let uv2_layout = wgpu::VertexBufferLayout {
            array_stride: 8,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 10,
            }],
        };
        let instance_layout = wgpu::VertexBufferLayout {
            array_stride: 208,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 0,
                    shader_location: 6,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 16,
                    shader_location: 7,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 32,
                    shader_location: 8,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 48,
                    shader_location: 9,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 64,
                    shader_location: 11,
                },
                // The packed light-probe SH record (seven vec4s).
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 80,
                    shader_location: 12,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 96,
                    shader_location: 13,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 112,
                    shader_location: 14,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 128,
                    shader_location: 15,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 144,
                    shader_location: 16,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 160,
                    shader_location: 17,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 176,
                    shader_location: 18,
                },
                // The LOD cross-fade weight (x; the rest is padding).
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 192,
                    shader_location: 19,
                },
            ],
        };

        let static_buffers: Vec<wgpu::VertexBufferLayout<'static>> = vec![
            vertex_layout.clone(),
            uv2_layout.clone(),
            instance_layout.clone(),
        ];
        let skinned_buffers: Vec<wgpu::VertexBufferLayout<'static>> = vec![
            vertex_layout,
            wgpu::VertexBufferLayout {
                array_stride: 16,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &[wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Uint32x4,
                    offset: 0,
                    shader_location: 4,
                }],
            },
            wgpu::VertexBufferLayout {
                array_stride: 16,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &[wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 0,
                    shader_location: 5,
                }],
            },
            uv2_layout,
            instance_layout,
        ];

        let shadow_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("shadow"),
                bind_group_layouts: &[
                    Some(&globals_layout),
                    Some(&draw_layout),
                    Some(&bones_layout),
                    Some(&shadow_layout),
                    Some(&lightmap_layout),
                    Some(&probe_layout),
                ],
                immediate_size: 0,
            });

        let shadow_pipeline =
            |label: &str, vertex: &str, layouts: &[wgpu::VertexBufferLayout<'static>]| {
                let buffers: Vec<Option<wgpu::VertexBufferLayout>> =
                    layouts.iter().cloned().map(Some).collect();
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&shadow_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &pbr_module,
                        entry_point: Some(vertex),
                        compilation_options: Default::default(),
                        buffers: &buffers,
                    },
                    fragment: None,
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::Less),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState {
                            constant: 2,
                            slope_scale: 2.0,
                            clamp: 0.0,
                        },
                    }),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };
        let shadow_static =
            shadow_pipeline("shadow static", shaders::STATIC_VERTEX, &static_buffers);
        let shadow_skinned =
            shadow_pipeline("shadow skinned", shaders::SKINNED_VERTEX, &skinned_buffers);

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("base"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });

        let dummy_bones_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bones dummy"),
            size: 64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let dummy_bones = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bones dummy"),
            layout: &bones_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: dummy_bones_buf.as_entire_binding(),
            }],
        });

        let globals_bytes = std::mem::size_of::<Globals>() as u64;
        let globals_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: globals_bytes,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals_buffer.as_entire_binding(),
            }],
        });
        let shadow_globals_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("shadow globals"),
            contents: bytemuck::bytes_of(&Globals {
                view_proj: IDENTITY,
                light_dir: [LIGHT_DIR[0], LIGHT_DIR[1], LIGHT_DIR[2], 0.0],
                ..bytemuck::Zeroable::zeroed()
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let shadow_globals_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: shadow_globals_buffer.as_entire_binding(),
            }],
        });

        let initial_cap = 256usize;
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("instances"),
            size: (initial_cap * std::mem::size_of::<InstanceRecord>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // --- Foveated composite resources ---
        let clamp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("clamp linear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        // The disabled lightmap page every unlightmapped draw binds: 1x1 black colour,
        // direction and (fully lit) shadow-mask textures behind a uniform whose enabled
        // flags are off.
        let dummy_lightmap_views = [
            flat_view(&device, &queue, [0, 0, 0, 255]),
            flat_view(&device, &queue, [128, 128, 128, 255]),
            flat_view(&device, &queue, [255, 255, 255, 255]),
        ];
        let dummy_lightmap = make_lightmap_group(
            &device,
            &lightmap_layout,
            &clamp_sampler,
            &dummy_lightmap_views[0],
            &dummy_lightmap_views[1],
            &dummy_lightmap_views[2],
            LightmapUniform::disabled(),
        );

        // The disabled reflection probe every probe-less draw binds: a 1x1 black cubemap
        // behind a uniform whose enabled flag is off.
        let dummy_probe_view = flat_cube_view(&device, &queue, [0, 0, 0, 255]);
        let dummy_probe = make_probe_group(
            &device,
            &probe_layout,
            &clamp_sampler,
            &dummy_probe_view,
            ProbeUniform::disabled(),
        );

        let dummy_shadow_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow dummy"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: MAX_SHADOW_CASCADES as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let dummy_shadow_view = dummy_shadow_texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let dummy_shadow = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow dummy"),
            layout: &shadow_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&dummy_shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&shadow_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&dummy_shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&dummy_shadow_view),
                },
            ],
        });

        #[cfg(feature = "vr")]
        let depth_tex_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        #[cfg(feature = "vr")]
        let foveate_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("foveate composite"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
                texture_entry(1),
                depth_tex_entry(2),
                texture_entry(3),
                depth_tex_entry(4),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        #[cfg(feature = "vr")]
        let foveate_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("foveate composite"),
                bind_group_layouts: &[Some(&foveate_layout)],
                immediate_size: 0,
            });
        #[cfg(feature = "vr")]
        let foveate_params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("foveate params"),
            size: std::mem::size_of::<FoveateParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // --- Full-resolution 2D UI overlay resources ---
        let ui_2d_uniform_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ui 2d uniform"),
                entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX)],
            });
        let ui_2d_tex_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui 2d texture"),
            entries: &[
                texture_entry(0),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let ui_2d_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ui 2d"),
                bind_group_layouts: &[Some(&ui_2d_uniform_layout), Some(&ui_2d_tex_layout)],
                immediate_size: 0,
            });
        let ui_2d_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui 2d uniform"),
            size: std::mem::size_of::<Ui2dUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let ui_2d_uniform_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui 2d uniform"),
            layout: &ui_2d_uniform_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: ui_2d_uniform_buffer.as_entire_binding(),
            }],
        });
        let ui_v_cap = 256usize;
        let ui_2d_vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui 2d vertices"),
            size: (ui_v_cap * std::mem::size_of::<Ui2dVertexGpu>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let ui_i_cap = 512usize;
        let ui_2d_index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui 2d indices"),
            size: (ui_i_cap * 4) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let ui_white_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ui white"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &ui_white_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255u8, 255, 255, 255],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let ui_white_view = ui_white_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let ui_white_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui white"),
            layout: &ui_2d_tex_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&ui_white_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&clamp_sampler),
                },
            ],
        });

        // --- World-component ribbon resources ---
        #[cfg(feature = "world")]
        let (
            ribbon_pipeline_layout,
            ribbon_uniform_buffer,
            ribbon_uniform_group,
            ribbon_vertex_buffer,
            ribbon_index_buffer,
        ) = {
            let uniform_layout =
                device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("ribbon uniform"),
                    entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX)],
                });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ribbon"),
                bind_group_layouts: &[Some(&uniform_layout), Some(&ui_2d_tex_layout)],
                immediate_size: 0,
            });
            let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ribbon uniform"),
                size: 64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let uniform_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ribbon uniform"),
                layout: &uniform_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                }],
            });
            let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ribbon vertices"),
                size: (256 * std::mem::size_of::<RibbonVertexGpu>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ribbon indices"),
                size: 512 * 4,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            (
                layout,
                uniform_buffer,
                uniform_group,
                vertex_buffer,
                index_buffer,
            )
        };

        // --- ParticleSystem resources ---
        #[cfg(feature = "world")]
        let (
            particle_pipeline_layout,
            particle_uniform_buffer,
            particle_uniform_group,
            particle_instance_buffer,
            particle_quad_vertex,
            particle_quad_index,
        ) = {
            let uniform_layout =
                device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("particle uniform"),
                    entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX)],
                });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("particle"),
                bind_group_layouts: &[Some(&uniform_layout), Some(&ui_2d_tex_layout)],
                immediate_size: 0,
            });
            // view_proj (64) + cam_right/cam_up/cam_forward/eye (4 x 16).
            let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("particle uniform"),
                size: 128,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let uniform_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("particle uniform"),
                layout: &uniform_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                }],
            });
            let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("particle instances"),
                size: (1024 * std::mem::size_of::<ParticleInstanceGpu>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let quad = [
                ParticleVertexGpu {
                    position: [-0.5, 0.5, 0.0],
                    uv: [0.0, 1.0],
                },
                ParticleVertexGpu {
                    position: [0.5, 0.5, 0.0],
                    uv: [1.0, 1.0],
                },
                ParticleVertexGpu {
                    position: [-0.5, -0.5, 0.0],
                    uv: [0.0, 0.0],
                },
                ParticleVertexGpu {
                    position: [0.5, -0.5, 0.0],
                    uv: [1.0, 0.0],
                },
            ];
            let quad_vertex = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("particle quad vertices"),
                contents: bytemuck::cast_slice(&quad),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let quad_index = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("particle quad indices"),
                contents: bytemuck::cast_slice(&[0u32, 2, 1, 1, 2, 3]),
                usage: wgpu::BufferUsages::INDEX,
            });
            (
                layout,
                uniform_buffer,
                uniform_group,
                instance_buffer,
                quad_vertex,
                quad_index,
            )
        };

        // --- Terrain foliage resources ---
        #[cfg(feature = "world")]
        let (
            foliage_pipeline_layout,
            foliage_uniform_buffer,
            foliage_uniform_group,
            foliage_instance_buffer,
            foliage_quad_vertex,
            foliage_quad_index,
        ) = {
            let uniform_layout =
                device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("foliage uniform"),
                    entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT)],
                });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("foliage"),
                bind_group_layouts: &[Some(&uniform_layout), Some(&ui_2d_tex_layout)],
                immediate_size: 0,
            });
            let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("foliage uniform"),
                size: std::mem::size_of::<FoliageUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let uniform_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("foliage uniform"),
                layout: &uniform_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                }],
            });
            let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("foliage instances"),
                size: (1024 * std::mem::size_of::<FoliageInstanceGpu>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            // Two unit quads anchored at the base (y 0..1); the second is
            // marked with position.z = 1 and turned 90 degrees in the
            // shader for crossed-quad grass. Billboard modes draw only
            // the first quad's indices.
            let mut quad = Vec::with_capacity(8);
            for marker in [0.0f32, 1.0] {
                for (x, y, u, v) in [
                    (-0.5, 0.0, 0.0, 0.0),
                    (0.5, 0.0, 1.0, 0.0),
                    (-0.5, 1.0, 0.0, 1.0),
                    (0.5, 1.0, 1.0, 1.0),
                ] {
                    quad.push(FoliageVertexGpu {
                        position: [x, y, marker],
                        uv: [u, v],
                    });
                }
            }
            let quad_vertex = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("foliage quad vertices"),
                contents: bytemuck::cast_slice(&quad),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let quad_index = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("foliage quad indices"),
                contents: bytemuck::cast_slice(&[0u32, 1, 2, 1, 3, 2, 4, 5, 6, 5, 7, 6]),
                usage: wgpu::BufferUsages::INDEX,
            });
            (
                layout,
                uniform_buffer,
                uniform_group,
                instance_buffer,
                quad_vertex,
                quad_index,
            )
        };

        // Terrain splat layout: uniform, sampler, the alpha map, then four
        // layers each of diffuse/normal/mask. The pipeline layout drops the
        // mesh shaders' bones group, shifting shadows/lightmap/probe down
        // one group.
        #[cfg(feature = "world")]
        let terrain_layout = {
            let mut entries = vec![
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ];
            for binding in 2..15 {
                entries.push(texture_entry(binding));
            }
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("terrain splat"),
                entries: &entries,
            })
        };
        #[cfg(feature = "world")]
        let terrain_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("terrain"),
                bind_group_layouts: &[
                    Some(&globals_layout),
                    Some(&terrain_layout),
                    Some(&shadow_layout),
                    Some(&lightmap_layout),
                    Some(&probe_layout),
                ],
                immediate_size: 0,
            });
        #[cfg(feature = "world")]
        let terrain_pbr_module = compile_shader("terrain", shaders::TERRAIN)?;
        #[cfg(feature = "world")]
        let terrain_lite_module = compile_shader("terrain lite", shaders::TERRAIN_LITE)?;

        // --- Post-processing resources (`world` feature only) ---
        #[cfg(feature = "world")]
        let post_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post process"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
                texture_entry(1),
                texture_entry(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        #[cfg(feature = "world")]
        let post_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("post process"),
            bind_group_layouts: &[Some(&post_layout)],
            immediate_size: 0,
        });
        #[cfg(feature = "world")]
        let post_params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("post params"),
            size: std::mem::size_of::<PostParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        #[cfg(feature = "world")]
        let post_dummy_view = flat_view(&device, &queue, [0, 0, 0, 255]);

        // --- Planar mirror resources (`world` feature only) ---
        #[cfg(feature = "world")]
        let mirror_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mirror"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                texture_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        #[cfg(feature = "world")]
        let mirror_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("mirror"),
                bind_group_layouts: &[Some(&mirror_layout)],
                immediate_size: 0,
            });
        #[cfg(feature = "world")]
        let mirror_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mirror uniform"),
            size: std::mem::size_of::<MirrorUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        #[cfg(feature = "world")]
        let mirror_vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mirror quad vertices"),
            size: 4 * 12,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        #[cfg(feature = "world")]
        let mirror_index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mirror quad indices"),
            contents: bytemuck::cast_slice(&[0u32, 1, 2, 0, 2, 3]),
            usage: wgpu::BufferUsages::INDEX,
        });
        #[cfg(feature = "world")]
        let mirror_dummy_view = flat_view(&device, &queue, [0, 0, 0, 255]);
        #[cfg(feature = "world")]
        let mirror_dummy_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mirror fallback"),
            layout: &mirror_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: mirror_uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&mirror_dummy_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&clamp_sampler),
                },
            ],
        });

        // --- Skybox resources (`world` feature only) ---
        #[cfg(feature = "world")]
        let skybox_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("skybox"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::Cube,
                        multisampled: false,
                    },
                    count: None,
                },
                texture_entry(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        #[cfg(feature = "world")]
        let skybox_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("skybox"),
                bind_group_layouts: &[Some(&skybox_layout)],
                immediate_size: 0,
            });
        #[cfg(feature = "world")]
        let skybox_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("skybox uniform"),
            size: std::mem::size_of::<SkyboxUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            device,
            queue,
            draw_layout,
            bones_layout,
            shadow_layout,
            _lightmap_layout: lightmap_layout,
            dummy_lightmap,
            _dummy_lightmap_views: dummy_lightmap_views,
            _probe_layout: probe_layout,
            dummy_probe,
            _dummy_probe_view: dummy_probe_view,
            dummy_shadow,
            _dummy_shadow_view: dummy_shadow_view,
            pipeline_layout,
            pbr_module,
            lite_module,
            static_buffers,
            skinned_buffers,
            pipelines: RefCell::new(HashMap::new()),
            shadow_static,
            shadow_skinned,
            sampler,
            shadow_sampler,
            dummy_bones,
            globals_buffer,
            globals_group,
            shadow_globals_buffer,
            shadow_globals_group,
            instance_buffer: RefCell::new(instance_buffer),
            instance_capacity: Cell::new(initial_cap),
            instance_scratch: RefCell::new(Vec::with_capacity(initial_cap)),
            palette: RefCell::new(Vec::new()),
            palette_flat: RefCell::new(Vec::new()),
            skinning_mode: Cell::new(SkinningMode::default()),
            precision: Cell::new(unity_render_core::Precision::default()),
            skinning_applied: Cell::new(None),
            skin_scratch: RefCell::new(Vec::new()),
            morph_scratch: RefCell::new(Vec::new()),
            shader_mode: Cell::new(QualityTier::default().default_shader_mode()),
            quality: Cell::new(QualityTier::default()),
            shader_override: Cell::new(None),
            lod_settings: Cell::new(LodSettings::default()),
            #[cfg(feature = "vr")]
            foveation: Cell::new(FoveationConfig::disabled()),
            ugui_enabled: Cell::new(true),
            last_stats: Cell::new(FrameStats::default()),
            real_shaders_enabled: Cell::new(true),
            frame_time: Cell::new(0.0),
            frame_delta: Cell::new(1.0 / 60.0),
            clamp_sampler,
            #[cfg(feature = "vr")]
            foveate_layout,
            #[cfg(feature = "vr")]
            foveate_pipeline_layout,
            #[cfg(feature = "vr")]
            foveate_module,
            #[cfg(feature = "vr")]
            foveate_pipelines: RefCell::new(HashMap::new()),
            #[cfg(feature = "vr")]
            foveate_params_buffer,
            #[cfg(feature = "vr")]
            foveate_targets: RefCell::new(None),
            ui_2d_tex_layout,
            ui_2d_pipeline_layout,
            ui_2d_module,
            ui_2d_pipelines: RefCell::new(HashMap::new()),
            ui_2d_uniform_buffer,
            ui_2d_uniform_group,
            ui_2d_vertex_buffer: RefCell::new(ui_2d_vertex_buffer),
            ui_2d_vertex_capacity: Cell::new(ui_v_cap),
            ui_2d_index_buffer: RefCell::new(ui_2d_index_buffer),
            ui_2d_index_capacity: Cell::new(ui_i_cap),
            ui_2d_vertex_scratch: RefCell::new(Vec::with_capacity(ui_v_cap)),
            _ui_white_view: ui_white_view,
            ui_white_group,
            ui_textures: RefCell::new(Vec::new()),
            #[cfg(feature = "world")]
            ribbon_module,
            #[cfg(feature = "world")]
            ribbon_pipeline_layout,
            #[cfg(feature = "world")]
            ribbon_pipelines: RefCell::new(HashMap::new()),
            #[cfg(feature = "world")]
            terrain_layout,
            #[cfg(feature = "world")]
            terrain_pipeline_layout,
            #[cfg(feature = "world")]
            terrain_pbr_module,
            #[cfg(feature = "world")]
            terrain_lite_module,
            #[cfg(feature = "world")]
            terrain_pipelines: RefCell::new(HashMap::new()),
            #[cfg(feature = "world")]
            ribbon_uniform_buffer,
            #[cfg(feature = "world")]
            ribbon_uniform_group,
            #[cfg(feature = "world")]
            ribbon_vertex_buffer: RefCell::new(ribbon_vertex_buffer),
            #[cfg(feature = "world")]
            ribbon_vertex_capacity: Cell::new(256),
            #[cfg(feature = "world")]
            ribbon_index_buffer: RefCell::new(ribbon_index_buffer),
            #[cfg(feature = "world")]
            ribbon_index_capacity: Cell::new(512),
            #[cfg(feature = "world")]
            particle_module,
            #[cfg(feature = "world")]
            particle_pipeline_layout,
            #[cfg(feature = "world")]
            particle_pipelines: RefCell::new(HashMap::new()),
            #[cfg(feature = "world")]
            particle_uniform_buffer,
            #[cfg(feature = "world")]
            particle_uniform_group,
            #[cfg(feature = "world")]
            particle_instance_buffer: RefCell::new(particle_instance_buffer),
            #[cfg(feature = "world")]
            particle_instance_capacity: Cell::new(1024),
            #[cfg(feature = "world")]
            particle_quad_vertex,
            #[cfg(feature = "world")]
            particle_quad_index,
            #[cfg(feature = "world")]
            foliage_module,
            #[cfg(feature = "world")]
            foliage_pipeline_layout,
            #[cfg(feature = "world")]
            foliage_pipelines: RefCell::new(HashMap::new()),
            #[cfg(feature = "world")]
            foliage_uniform_buffer,
            #[cfg(feature = "world")]
            foliage_uniform_group,
            #[cfg(feature = "world")]
            foliage_instance_buffer: RefCell::new(foliage_instance_buffer),
            #[cfg(feature = "world")]
            foliage_instance_capacity: Cell::new(1024),
            #[cfg(feature = "world")]
            foliage_quad_vertex,
            #[cfg(feature = "world")]
            foliage_quad_index,
            #[cfg(feature = "world")]
            post_layout,
            #[cfg(feature = "world")]
            post_pipeline_layout,
            #[cfg(feature = "world")]
            post_module,
            #[cfg(feature = "world")]
            post_pipelines: RefCell::new(HashMap::new()),
            #[cfg(feature = "world")]
            post_params_buffer,
            #[cfg(feature = "world")]
            post_targets: RefCell::new(None),
            #[cfg(feature = "world")]
            _post_dummy_view: post_dummy_view,
            #[cfg(feature = "world")]
            mirrors_enabled: Cell::new(true),
            #[cfg(feature = "world")]
            mirror_module,
            #[cfg(feature = "world")]
            mirror_layout,
            #[cfg(feature = "world")]
            mirror_pipeline_layout,
            #[cfg(feature = "world")]
            mirror_pipelines: RefCell::new(HashMap::new()),
            #[cfg(feature = "world")]
            mirror_uniform_buffer,
            #[cfg(feature = "world")]
            mirror_vertex_buffer,
            #[cfg(feature = "world")]
            mirror_index_buffer,
            #[cfg(feature = "world")]
            mirror_targets: RefCell::new(Vec::new()),
            #[cfg(feature = "world")]
            mirror_dummy_group,
            #[cfg(feature = "world")]
            _mirror_dummy_view: mirror_dummy_view,
            #[cfg(feature = "world")]
            skybox_module,
            #[cfg(feature = "world")]
            skybox_layout,
            #[cfg(feature = "world")]
            skybox_pipeline_layout,
            #[cfg(feature = "world")]
            skybox_pipelines: RefCell::new(HashMap::new()),
            #[cfg(feature = "world")]
            skybox_uniform_buffer,
        })
    }

    /// The device, for a caller that draws into its own targets.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The queue.
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Upload a [`RenderScene`] to GPU buffers, deduplicating static geometry & materials into
    /// instanced batches and generating LOD1/LOD2 index ranges for large static meshes.
    pub fn upload(&self, scene: &RenderScene) -> Result<GpuScene> {
        let has_screen_ugui = scene.ugui.has_screen_space_canvases();
        #[cfg(feature = "world")]
        let has_components =
            scene.world.has_components() || scene.world.has_mirrors() || scene.world.has_skybox();
        #[cfg(not(feature = "world"))]
        let has_components = false;
        if scene.meshes.is_empty() && !has_screen_ugui && !has_components {
            bail!("the scene has no meshes to draw");
        }
        let textures = scene
            .textures
            .iter()
            .map(|t| self.upload_texture(t))
            .collect::<Vec<_>>();
        let texture_sizes: Vec<(u32, u32)> =
            scene.textures.iter().map(|t| (t.width, t.height)).collect();
        let white_srgb = self.flat_texture([255, 255, 255, 255], true);
        let white_linear = self.flat_texture([255, 255, 255, 255], false);
        let flat_normal = self.flat_texture([128, 128, 255, 255], false);

        // One GPU bind group per scene material, plus a trailing default fallback.
        let mut materials = Vec::with_capacity(scene.materials.len() + 1);
        let mut material_families = Vec::with_capacity(scene.materials.len() + 1);
        let mut material_names = Vec::with_capacity(scene.materials.len() + 1);
        for mat in &scene.materials {
            materials.push(self.material_group(
                mat,
                &textures,
                &texture_sizes,
                &white_srgb,
                &white_linear,
                &flat_normal,
            ));
            material_families.push(mat.family);
            material_names.push(mat.name.clone());
        }
        let default_mat_idx = materials.len();
        materials.push(self.material_group(
            &Material::default(),
            &textures,
            &texture_sizes,
            &white_srgb,
            &white_linear,
            &flat_normal,
        ));
        material_names.push("(default)".to_owned());
        // The fallback group shades an unlabelled material, so it counts as an unknown family and the
        // tiers keep it on the lite reproduction shader.
        material_families.push(ShaderFamily::Other);

        let mut geometries: Vec<GpuGeometry> = Vec::new();
        let mut geo_by_id: HashMap<(u64, RenderLayer), usize> = HashMap::new();
        let mut static_batches: Vec<GpuStaticBatch> = Vec::new();
        // A batch shares one lightmap bind group and one reflection-probe bind group, so
        // the atlas page and the probe are part of the batch key; the per-instance
        // scale/offset and light-probe SH still vary freely inside the batch.
        // (geometry, layer, materials, lightmap page, reflection probe)
        type BatchKey = (usize, RenderLayer, Vec<usize>, Option<usize>, Option<usize>);
        let mut batch_by_key: HashMap<BatchKey, usize> = HashMap::new();
        let mut skinned_meshes: Vec<GpuSkinnedMesh> = Vec::new();
        let mut has_ui_layer = false;

        for mesh in &scene.meshes {
            // An inactive mesh (Unity's `activeInHierarchy` after the
            // Animator's initial state) is not drawn and not uploaded.
            if !mesh.active || mesh.vertex_count == 0 || mesh.indices.is_empty() {
                continue;
            }
            if mesh.layer == RenderLayer::Ui {
                has_ui_layer = true;
            }
            // A mesh with blend shapes is dynamic too, even when it has no
            // bones (a facial-only SkinnedMeshRenderer): it takes the
            // skinned path with a synthesized unit skin below, so runtime
            // weight changes re-evaluate instead of baking into a static
            // instanced buffer.
            let is_skinned =
                (mesh.skin.is_some() && !mesh.bones.is_empty()) || !mesh.blend_shapes.is_empty();
            let local_bounds = mesh.local_bounds();

            if !is_skinned {
                let geom_key = (mesh.content_geometry_id(), mesh.layer);
                let geo_idx = if let Some(&idx) = geo_by_id.get(&geom_key) {
                    idx
                } else {
                    let geo = self.upload_static_geometry(mesh, local_bounds);
                    let idx = geometries.len();
                    geometries.push(geo);
                    geo_by_id.insert(geom_key, idx);
                    idx
                };

                // Material indices for each non-empty submesh of this instance.
                let mat_list: Vec<usize> = mesh
                    .submeshes
                    .iter()
                    .filter(|s| s.index_count > 0)
                    .map(|s| {
                        if s.material < scene.materials.len() {
                            s.material
                        } else {
                            default_mat_idx
                        }
                    })
                    .collect();
                if mat_list.is_empty() {
                    continue;
                }
                // A shader-skinning real program declares blend inputs even
                // for a static mesh: give the geometry unit weights (the
                // draw feeds it an identity palette, so it stays put).
                if geometries[geo_idx].skin_dummy.is_none()
                    && mat_list.iter().any(|&mat| {
                        materials[mat].real.as_ref().is_some_and(|real| {
                            matches!(
                                real.skin_compat(),
                                crate::real_shaders::SkinningCompat::ShaderSkins(_)
                            )
                        })
                    })
                {
                    geometries[geo_idx].skin_dummy =
                        Some(self.skin_dummy_buffers(mesh.vertex_count));
                }

                // `lightmap_assignment` is `None` for a mesh without UV2 however it was
                // assigned, which is the ordinary-lighting fallback.
                let assignment = mesh.lightmap_assignment();
                let world_bounds = geometries[geo_idx]
                    .local_bounds
                    .transformed(&mesh.transform);
                // Probe evaluation is per object, at its world centre: which reflection
                // probe it samples, and the light-probe SH a dynamic (unlightmapped)
                // object carries. UI meshes sample neither.
                let (reflection_probe, sh) = if mesh.layer == RenderLayer::World {
                    probe_for_mesh(scene, world_bounds.center, assignment.is_some())
                } else {
                    (None, NO_SH)
                };
                let batch_key = (
                    geo_idx,
                    mesh.layer,
                    mat_list.clone(),
                    assignment.map(|a| a.index),
                    reflection_probe,
                );
                let batch_idx = if let Some(&idx) = batch_by_key.get(&batch_key) {
                    idx
                } else {
                    let geo = &geometries[geo_idx];
                    let mut submeshes = Vec::with_capacity(mat_list.len());
                    for (sub_i, &mat_idx) in mat_list.iter().enumerate() {
                        if sub_i >= geo.submesh_lods.len() {
                            break;
                        }
                        submeshes.push(GpuBatchSubmesh {
                            submesh_index: sub_i,
                            material: mat_idx,
                            transparent: materials[mat_idx].transparent,
                        });
                    }
                    submeshes.sort_by_key(|s| s.transparent);
                    let has_opaque = submeshes.iter().any(|s| !s.transparent);
                    let has_transparent = submeshes.iter().any(|s| s.transparent);
                    let idx = static_batches.len();
                    static_batches.push(GpuStaticBatch {
                        geo_idx,
                        layer: mesh.layer,
                        submeshes,
                        has_opaque,
                        has_transparent,
                        instances: Vec::new(),
                        lightmap: assignment.map(|a| a.index),
                        reflection_probe,
                    });
                    batch_by_key.insert(batch_key, idx);
                    idx
                };

                static_batches[batch_idx].instances.push(StaticInstance {
                    model: mesh.transform.0,
                    world_bounds,
                    lightmap_st: assignment
                        .map(|a| a.scale_offset)
                        .unwrap_or([1.0, 1.0, 0.0, 0.0]),
                    sh,
                    lod: mesh.lod,
                });
            } else {
                let vertex = self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("skinned vertices"),
                        contents: bytemuck::cast_slice(&mesh.vertex_data),
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    });
                let index = self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("skinned indices"),
                        contents: bytemuck::cast_slice(&mesh.indices),
                        usage: wgpu::BufferUsages::INDEX,
                    });
                // The source skin, or a unit skin (every vertex fully on
                // bone 0) for a blend-shape-only mesh.
                let fallback_skin;
                let skin_data = match &mesh.skin {
                    Some(skin) if !mesh.bones.is_empty() => skin,
                    _ => {
                        let vertices = mesh.vertex_count as usize;
                        fallback_skin = SkinWeights {
                            indices: vec![0; vertices * 4],
                            weights: (0..vertices).flat_map(|_| [1.0, 0.0, 0.0, 0.0]).collect(),
                        };
                        &fallback_skin
                    }
                };
                let bone_indices =
                    self.device
                        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("bone indices"),
                            contents: bytemuck::cast_slice(&skin_data.indices),
                            usage: wgpu::BufferUsages::VERTEX,
                        });
                let bone_weights =
                    self.device
                        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("bone weights"),
                            contents: bytemuck::cast_slice(&skin_data.weights),
                            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        });

                let uv2 = self.upload_uv2(mesh);
                let assignment = mesh.lightmap_assignment();
                let count = mesh.bones.len().max(1);
                let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("bones"),
                    size: (count * 64) as u64,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let group = self.bone_group(&buffer);

                let mut submeshes = Vec::with_capacity(mesh.submeshes.len());
                for sub in &mesh.submeshes {
                    if sub.index_count == 0 {
                        continue;
                    }
                    let mat_idx = if sub.material < scene.materials.len() {
                        sub.material
                    } else {
                        default_mat_idx
                    };
                    submeshes.push(GpuSkinnedSubmesh {
                        index_start: sub.index_start,
                        index_count: sub.index_count,
                        material: mat_idx,
                        transparent: materials[mat_idx].transparent,
                    });
                }
                submeshes.sort_by_key(|s| s.transparent);
                if submeshes.is_empty() {
                    continue;
                }

                // Expand skinned bounding sphere conservatively so animated limbs are never culled.
                let world_bounds = local_bounds.transformed(&mesh.transform).expanded(2.0);
                // A skinned mesh is a dynamic object: it takes light-probe SH at its root
                // centre (unless lightmapped) and the reflection probe containing it.
                let (reflection_probe, sh) = if mesh.layer == RenderLayer::World {
                    probe_for_mesh(scene, world_bounds.center, assignment.is_some())
                } else {
                    (None, NO_SH)
                };
                // Real-path streams, by the skinning shape of the
                // materials this mesh uses: a pre-skinned program reads a
                // CPU-skinned stream (filled per frame), a shader-skinning
                // program the bind pose plus source weights/indices.
                let mut real_skinned_vertex = None;
                let mut real_bind_vertex = None;
                let mut real_skin_weights = None;
                let mut real_indices_f32 = None;
                for sub in &submeshes {
                    let Some(real) = &materials[sub.material].real else {
                        continue;
                    };
                    match real.skin_compat() {
                        crate::real_shaders::SkinningCompat::PreSkinned => {
                            if real_skinned_vertex.is_none() {
                                real_skinned_vertex =
                                    Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                                        label: Some("real-shader skinned vertices"),
                                        size: (mesh.vertex_data.len() * 4) as u64,
                                        usage: wgpu::BufferUsages::VERTEX
                                            | wgpu::BufferUsages::COPY_DST,
                                        mapped_at_creation: false,
                                    }));
                            }
                        }
                        crate::real_shaders::SkinningCompat::ShaderSkins(_) => {
                            if real_bind_vertex.is_none() {
                                real_bind_vertex = Some(self.device.create_buffer_init(
                                    &wgpu::util::BufferInitDescriptor {
                                        label: Some("real-shader bind-pose vertices"),
                                        contents: bytemuck::cast_slice(&mesh.vertex_data),
                                        // COPY_DST: a blend-shape weight change
                                        // re-uploads the morphed bind stream.
                                        usage: wgpu::BufferUsages::VERTEX
                                            | wgpu::BufferUsages::COPY_DST,
                                    },
                                ));
                                real_skin_weights = Some(self.device.create_buffer_init(
                                    &wgpu::util::BufferInitDescriptor {
                                        label: Some("real-shader blend weights"),
                                        contents: bytemuck::cast_slice(&skin_data.weights),
                                        usage: wgpu::BufferUsages::VERTEX,
                                    },
                                ));
                            }
                            if real.indices_float() && real_indices_f32.is_none() {
                                let indices: Vec<f32> =
                                    skin_data.indices.iter().map(|&i| i as f32).collect();
                                real_indices_f32 = Some(self.device.create_buffer_init(
                                    &wgpu::util::BufferInitDescriptor {
                                        label: Some("real-shader blend indices (float)"),
                                        contents: bytemuck::cast_slice(&indices),
                                        usage: wgpu::BufferUsages::VERTEX,
                                    },
                                ));
                            }
                        }
                        crate::real_shaders::SkinningCompat::Unsupported(_) => {}
                    }
                }
                skinned_meshes.push(GpuSkinnedMesh {
                    vertex,
                    uv2,
                    real_skinned_vertex,
                    real_bind_vertex,
                    real_skin_weights,
                    real_indices_f32,
                    palette: RefCell::new(Vec::new()),
                    real_vertex_time: Cell::new(-1.0),
                    lightmap: assignment.map(|a| a.index),
                    lightmap_st: assignment
                        .map(|a| a.scale_offset)
                        .unwrap_or([1.0, 1.0, 0.0, 0.0]),
                    reflection_probe,
                    sh,
                    vertex_data: mesh.vertex_data.clone(),
                    skin_indices: skin_data.indices.clone(),
                    skin_weights: skin_data.weights.clone(),
                    index,
                    bone_attrs: (bone_indices, bone_weights),
                    layer: mesh.layer,
                    submeshes,
                    bones: GpuBones { buffer, group },
                    blend_shapes: mesh.blend_shapes.clone(),
                    blend_shape_weights: RefCell::new(mesh.blend_shape_weights.clone()),
                    blend_dirty: Cell::new(mesh.blend_shapes_active()),
                    bones_data: if mesh.bones.is_empty() {
                        vec![Bone {
                            parent: u32::MAX,
                            name: "(blend shape root)".to_owned(),
                            path: String::new(),
                            bind_local: IDENTITY,
                        }]
                    } else {
                        mesh.bones.clone()
                    },
                    bind_poses: if mesh.bind_poses.is_empty() {
                        vec![IDENTITY]
                    } else {
                        mesh.bind_poses.clone()
                    },
                    animations: mesh.animations.clone(),
                    model: mesh.transform.0,
                    world_bounds,
                    local_bounds,
                    time: Cell::new(-1.0),
                    lod: mesh.lod,
                });
            }
        }

        if static_batches.is_empty()
            && skinned_meshes.is_empty()
            && !has_screen_ugui
            && !has_components
        {
            bail!("the scene has no drawable geometry");
        }

        // A skinned mesh with more bones than a shader-skinning program's
        // palette holds falls back to reproduction for that mesh; say so in
        // the material's route label, with the numbers.
        for (mat_idx, material) in materials.iter_mut().enumerate() {
            let Some(crate::real_shaders::SkinningCompat::ShaderSkins(palette)) =
                material.real.as_ref().map(|real| real.skin_compat())
            else {
                continue;
            };
            let capacity = palette
                .array_len
                .map_or(crate::real_draw::RUNTIME_PALETTE_BONES, |len| len as usize);
            let max_bones = skinned_meshes
                .iter()
                .filter(|mesh| mesh.submeshes.iter().any(|sub| sub.material == mat_idx))
                .map(|mesh| mesh.bones_data.len())
                .max()
                .unwrap_or(0);
            if max_bones > capacity {
                material.route.reason.push_str(&format!(
                    "; skinned meshes over the palette capacity fall back to                      reproduction (max {max_bones} bones > {capacity})"
                ));
            }
        }

        // The key directional light and its shadow cascades. The cascade textures are
        // allocated for the quality tier in effect at upload (Low allocates a token layer
        // and renders no shadow map); raising the tier afterwards samples at most the
        // allocated cascades until the scene is re-uploaded.
        let key_light = key_light_for(scene);
        let (shadow_resolution, shadow_cascades) =
            shadow_allocation(&key_light, self.quality.get());
        let shadow_texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow cascades"),
            size: wgpu::Extent3d {
                width: shadow_resolution,
                height: shadow_resolution,
                depth_or_array_layers: shadow_cascades.max(1) as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        // The sampling view sees every cascade layer; the shadow pass renders into one
        // single-layer view per cascade.
        let shadow_view = shadow_texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let shadow_layer_views: Vec<wgpu::TextureView> = (0..shadow_cascades.max(1))
            .map(|layer| {
                shadow_texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer as u32,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        // Spot and point shadow maps, allocated like the cascades for the
        // tier in effect at upload: one layer per spot slot, six cube faces
        // per point slot, a token layer when the tier or the scene has no
        // positional caster. Slots are assigned to lights per frame.
        let (
            (spot_shadow_resolution, spot_shadow_slots),
            (point_shadow_resolution, point_shadow_slots),
        ) = positional_shadow_allocation(scene, self.quality.get());
        let make_shadow_array = |label: &str, resolution: u32, layers: usize| {
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: resolution,
                    height: resolution,
                    depth_or_array_layers: layers.max(1) as u32,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            });
            let layer_views: Vec<wgpu::TextureView> = (0..layers.max(1))
                .map(|layer| {
                    texture.create_view(&wgpu::TextureViewDescriptor {
                        dimension: Some(wgpu::TextureViewDimension::D2),
                        base_array_layer: layer as u32,
                        array_layer_count: Some(1),
                        ..Default::default()
                    })
                })
                .collect();
            (texture, view, layer_views)
        };
        let (spot_shadow_texture, spot_shadow_view, spot_shadow_layer_views) =
            make_shadow_array("spot shadows", spot_shadow_resolution, spot_shadow_slots);
        let (point_shadow_texture, point_shadow_view, point_shadow_layer_views) = make_shadow_array(
            "point shadows",
            point_shadow_resolution,
            point_shadow_slots * 6,
        );
        let shadow_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow cascades"),
            layout: &self.shadow_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.shadow_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&spot_shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&point_shadow_view),
                },
            ],
        });

        let ui_scene_groups = textures
            .iter()
            .map(|view| self.ui_texture_group(view))
            .collect();

        // One bind group per baked lightmap page, in page order. A page whose colour texture
        // did not decode gets the disabled group, so only its meshes fall back. Without the
        // `world` feature there are no pages and every draw binds the dummy.
        #[cfg(feature = "world")]
        let lightmap_groups: Vec<wgpu::BindGroup> = scene
            .world
            .lightmaps
            .iter()
            .map(|page| {
                let Some(color) = page.color_texture.and_then(|i| textures.get(i)) else {
                    return make_lightmap_group(
                        &self.device,
                        &self._lightmap_layout,
                        &self.clamp_sampler,
                        &white_linear,
                        &white_linear,
                        &white_linear,
                        LightmapUniform::disabled(),
                    );
                };
                let direction = page.direction_texture.and_then(|i| textures.get(i));
                // The baked shadow mask only means something for a mixed key light: its
                // occlusion replaces the realtime cascade for lightmapped receivers. A
                // mask left by some other (baked or non-key) light is not sampled.
                let shadow_mask = if key_light.shadow.mixed {
                    page.shadow_mask_texture.and_then(|i| textures.get(i))
                } else {
                    None
                };
                make_lightmap_group(
                    &self.device,
                    &self._lightmap_layout,
                    &self.clamp_sampler,
                    color,
                    direction.unwrap_or(&white_linear),
                    shadow_mask.unwrap_or(&white_linear),
                    LightmapUniform {
                        params: [
                            1.0,
                            if scene.world.lightmap_mode.is_directional() && direction.is_some() {
                                1.0
                            } else {
                                0.0
                            },
                            1.0,
                            if shadow_mask.is_some() { 1.0 } else { 0.0 },
                        ],
                    },
                )
            })
            .collect();
        #[cfg(not(feature = "world"))]
        let lightmap_groups: Vec<wgpu::BindGroup> = Vec::new();

        // One bind group per reflection probe, in probe order, over the cubemaps decoded
        // at load. A probe whose cubemap did not decode gets the disabled group, so only
        // its objects fall back to the analytic environment term. Without the `world`
        // feature there are no probes and every draw binds the dummy.
        #[cfg(feature = "world")]
        let (probe_groups, probe_cube_views): (
            Vec<wgpu::BindGroup>,
            Vec<Option<wgpu::TextureView>>,
        ) = {
            let cube_views: Vec<Option<wgpu::TextureView>> = scene
                .world
                .cubemaps
                .iter()
                .map(|cube| cube.is_usable().then(|| self.upload_cube_texture(cube)))
                .collect();
            let groups = scene
                .world
                .reflection_probes
                .iter()
                .map(|probe| {
                    let view = probe
                        .cubemap
                        .and_then(|i| cube_views.get(i).cloned().flatten());
                    match view {
                        Some(view) => {
                            let size = probe
                                .cubemap
                                .and_then(|i| scene.world.cubemaps.get(i))
                                .map(|c| c.size)
                                .unwrap_or(1);
                            make_probe_group(
                                &self.device,
                                &self._probe_layout,
                                &self.clamp_sampler,
                                &view,
                                ProbeUniform {
                                    params: [
                                        1.0,
                                        probe.intensity,
                                        if probe.box_projection { 1.0 } else { 0.0 },
                                        (cube_mip_count(size) - 1) as f32,
                                    ],
                                    probe_pos: [
                                        probe.position[0],
                                        probe.position[1],
                                        probe.position[2],
                                        0.0,
                                    ],
                                    box_min: {
                                        let m = probe.box_min();
                                        [m[0], m[1], m[2], 0.0]
                                    },
                                    box_max: {
                                        let m = probe.box_max();
                                        [m[0], m[1], m[2], 0.0]
                                    },
                                },
                            )
                        }
                        None => make_probe_group(
                            &self.device,
                            &self._probe_layout,
                            &self.clamp_sampler,
                            &self._dummy_probe_view,
                            ProbeUniform::disabled(),
                        ),
                    }
                })
                .collect();
            (groups, cube_views)
        };
        #[cfg(not(feature = "world"))]
        let (probe_groups, probe_cube_views): (
            Vec<wgpu::BindGroup>,
            Vec<Option<wgpu::TextureView>>,
        ) = (Vec::new(), Vec::new());

        // The skybox background, when the scene carries one: its bind
        // group over the shared uniform buffer and the texture its mode
        // samples (the probe cubemap upload is reused for a cubemap sky;
        // six faces assemble into a cube here, resampled to one size).
        #[cfg(feature = "world")]
        let skybox: Option<GpuSkybox> = scene.world.skybox.as_ref().and_then(|sky| {
            use unity_render_core::world::SkyboxKind;
            if !sky.is_usable(&scene.world.cubemaps) {
                return None;
            }
            let (mode, cube_view, tex_view) = match &sky.kind {
                SkyboxKind::Cubemap { cubemap } => {
                    let view = probe_cube_views.get(*cubemap).cloned().flatten()?;
                    (0.0, Some(view), None)
                }
                SkyboxKind::SixSided { faces } => {
                    let cube = assemble_skybox_cube(scene, faces, sky.tint);
                    (0.0, Some(self.upload_cube_texture(&cube)), None)
                }
                SkyboxKind::Panoramic { texture } => (1.0, None, textures.get(*texture).cloned()),
                SkyboxKind::Procedural => (2.0, None, None),
                SkyboxKind::Gradient => (3.0, None, None),
            };
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("skybox"),
                layout: &self.skybox_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.skybox_uniform_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(
                            cube_view.as_ref().unwrap_or(&self._dummy_probe_view),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(
                            tex_view.as_ref().unwrap_or(&self._ui_white_view),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            Some(GpuSkybox {
                group,
                _cube_view: cube_view,
                mode,
                sky: sky.clone(),
            })
        });

        // Scene lighting snapshot for the shader's extra-light loop and fog mix.
        #[cfg(feature = "world")]
        let (
            world_lights_pos,
            world_lights_color,
            world_lights_cone,
            world_lights_forward,
            world_lights_shadow,
            world_lights_shadow2,
            world_fog,
        ) = pack_world_snapshot(scene);

        // Each material's main texture, for ribbon draws that take their
        // texture from the material (lines/trails); the trailing default
        // material has none. Sprites name their texture directly.
        let mut material_textures: Vec<Option<usize>> =
            scene.materials.iter().map(|m| m.main_texture).collect();
        material_textures.push(None);

        // Terrains: heightmap chunks (sampled at the upload tier's
        // resolution cap, like the shadow cascades), splat-pass bind
        // groups, and tree prototypes with their instances. Without the
        // `world` feature the scene carries none.
        #[cfg(feature = "world")]
        let terrains: Vec<GpuTerrain> = {
            let red_linear = self.flat_texture([255, 0, 0, 0], false);
            let mut uploaded = Vec::new();
            for terrain in &scene.world.terrains {
                let mesh = unity_scene::terrain::build_terrain(
                    terrain,
                    self.quality.get().terrain_max_resolution(),
                );
                let mut chunks = Vec::with_capacity(mesh.chunks.len());
                for chunk in &mesh.chunks {
                    let vertex =
                        self.device
                            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                label: Some("terrain vertices"),
                                contents: bytemuck::cast_slice(&chunk.vertex_data),
                                usage: wgpu::BufferUsages::VERTEX,
                            });
                    let uv2 = self
                        .device
                        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("terrain uv2"),
                            contents: bytemuck::cast_slice(&chunk.uv2),
                            usage: wgpu::BufferUsages::VERTEX,
                        });
                    let mut combined: Vec<u32> = Vec::new();
                    let mut lod_ranges = Vec::with_capacity(chunk.index_lods.len());
                    for lod in &chunk.index_lods {
                        let start = combined.len() as u32;
                        combined.extend_from_slice(lod);
                        lod_ranges.push(start..combined.len() as u32);
                    }
                    let index = self
                        .device
                        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("terrain indices"),
                            contents: bytemuck::cast_slice(&combined),
                            usage: wgpu::BufferUsages::INDEX,
                        });
                    chunks.push(GpuTerrainChunk {
                        vertex,
                        uv2,
                        index,
                        lod_ranges,
                        center: chunk.center,
                        radius: chunk.radius,
                    });
                }

                // One splat pass per four layers. The tile repeat is the
                // terrain size over the layer's tile size, the offset in
                // repeats, matching Unity's terrain shader transform.
                let size = terrain.heightmap.size();
                let mut passes = Vec::new();
                for pass in 0..terrain.splat_passes() {
                    let mut uniform = TerrainUniform {
                        tile: [[1.0, 1.0, 0.0, 0.0]; 4],
                        surface: [[0.0, 0.0, 1.0, 0.0]; 4],
                        specular: [[0.04, 0.04, 0.04, 0.0]; 4],
                        params: [0.0, if pass == 0 { 1.0 } else { 0.0 }, 0.0, 0.0],
                    };
                    let mut diffuse: Vec<wgpu::TextureView> = Vec::new();
                    let mut normal: Vec<wgpu::TextureView> = Vec::new();
                    let mut mask: Vec<wgpu::TextureView> = Vec::new();
                    for slot in 0..4 {
                        let layer = terrain.layers.get(pass * 4 + slot);
                        if let Some(layer) = layer {
                            uniform.params[0] += 1.0;
                            let tile_x = layer.tile_size[0].abs().max(1e-4);
                            let tile_z = layer.tile_size[1].abs().max(1e-4);
                            uniform.tile[slot] = [
                                size[0] / tile_x,
                                size[2] / tile_z,
                                layer.tile_offset[0] / tile_x,
                                layer.tile_offset[1] / tile_z,
                            ];
                            uniform.surface[slot] = [
                                layer.metallic.clamp(0.0, 1.0),
                                layer.smoothness.clamp(0.0, 1.0),
                                layer.normal_scale,
                                if layer.normal.is_some() { 1.0 } else { 0.0 },
                            ];
                            uniform.specular[slot] = [
                                layer.specular[0],
                                layer.specular[1],
                                layer.specular[2],
                                if layer.mask.is_some() { 1.0 } else { 0.0 },
                            ];
                        }
                        let pick = |index: Option<usize>,
                                    fallback: &wgpu::TextureView|
                         -> wgpu::TextureView {
                            index
                                .and_then(|i| textures.get(i))
                                .cloned()
                                .unwrap_or_else(|| fallback.clone())
                        };
                        diffuse.push(pick(layer.and_then(|l| l.diffuse), &white_srgb));
                        normal.push(pick(layer.and_then(|l| l.normal), &flat_normal));
                        mask.push(pick(layer.and_then(|l| l.mask), &white_linear));
                    }
                    // The alpha map of this pass; a missing one falls back
                    // to full weight on the pass's first layer.
                    let splat = terrain
                        .alpha_maps
                        .get(pass)
                        .and_then(|&i| textures.get(i))
                        .cloned()
                        .unwrap_or_else(|| red_linear.clone());
                    let buffer =
                        self.device
                            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                label: Some("terrain splat"),
                                contents: bytemuck::bytes_of(&uniform),
                                usage: wgpu::BufferUsages::UNIFORM,
                            });
                    let mut entries: Vec<wgpu::BindGroupEntry> = vec![
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&splat),
                        },
                    ];
                    for (slot, view) in diffuse.iter().enumerate() {
                        entries.push(wgpu::BindGroupEntry {
                            binding: 3 + slot as u32,
                            resource: wgpu::BindingResource::TextureView(view),
                        });
                    }
                    for (slot, view) in normal.iter().enumerate() {
                        entries.push(wgpu::BindGroupEntry {
                            binding: 7 + slot as u32,
                            resource: wgpu::BindingResource::TextureView(view),
                        });
                    }
                    for (slot, view) in mask.iter().enumerate() {
                        entries.push(wgpu::BindGroupEntry {
                            binding: 11 + slot as u32,
                            resource: wgpu::BindingResource::TextureView(view),
                        });
                    }
                    passes.push(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("terrain splat"),
                        layout: &self.terrain_layout,
                        entries: &entries,
                    }));
                }

                // Tree prototypes: geometry per part, plus per-instance
                // local matrices and world bounds for culling.
                let mut tree_prototypes: Vec<Vec<GpuTerrainTreePart>> = Vec::new();
                let mut tree_prototype_info: Vec<GpuTreePrototypeInfo> = Vec::new();
                let mut prototype_bounds: Vec<([f32; 3], f32)> = Vec::new();
                for prototype in &terrain.tree_prototypes {
                    let mut parts = Vec::new();
                    let mut bounds_min = [f32::MAX; 3];
                    let mut bounds_max = [f32::MIN; 3];
                    for part in &prototype.parts {
                        if part.vertex_count == 0 || part.indices.is_empty() {
                            continue;
                        }
                        for vertex in part.vertex_data.as_chunks::<11>().0 {
                            let p = part
                                .transform
                                .transform_point([vertex[0], vertex[1], vertex[2]]);
                            for k in 0..3 {
                                bounds_min[k] = bounds_min[k].min(p[k]);
                                bounds_max[k] = bounds_max[k].max(p[k]);
                            }
                        }
                        let vertex =
                            self.device
                                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                    label: Some("tree vertices"),
                                    contents: bytemuck::cast_slice(&part.vertex_data),
                                    usage: wgpu::BufferUsages::VERTEX,
                                });
                        let uv2_data: Vec<[f32; 2]> =
                            if part.uv2.len() == part.vertex_count as usize {
                                part.uv2.clone()
                            } else {
                                vec![[0.0; 2]; part.vertex_count.max(1) as usize]
                            };
                        let uv2 =
                            self.device
                                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                    label: Some("tree uv2"),
                                    contents: bytemuck::cast_slice(&uv2_data),
                                    usage: wgpu::BufferUsages::VERTEX,
                                });
                        let index =
                            self.device
                                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                    label: Some("tree indices"),
                                    contents: bytemuck::cast_slice(&part.indices),
                                    usage: wgpu::BufferUsages::INDEX,
                                });
                        let submeshes = part
                            .submeshes
                            .iter()
                            .filter(|s| s.index_count > 0)
                            .map(|s| {
                                let material = if s.material < materials.len() {
                                    s.material
                                } else {
                                    default_mat_idx
                                };
                                GpuSkinnedSubmesh {
                                    index_start: s.index_start,
                                    index_count: s.index_count,
                                    material,
                                    transparent: materials[material].transparent,
                                }
                            })
                            .collect();
                        parts.push(GpuTerrainTreePart {
                            vertex,
                            uv2,
                            index,
                            submeshes,
                            transform: part.transform,
                        });
                    }
                    let (center, radius) = if bounds_min[0] <= bounds_max[0] {
                        let center = [
                            (bounds_min[0] + bounds_max[0]) * 0.5,
                            (bounds_min[1] + bounds_max[1]) * 0.5,
                            (bounds_min[2] + bounds_max[2]) * 0.5,
                        ];
                        let radius = math::length([
                            (bounds_max[0] - bounds_min[0]) * 0.5,
                            (bounds_max[1] - bounds_min[1]) * 0.5,
                            (bounds_max[2] - bounds_min[2]) * 0.5,
                        ]);
                        (center, radius)
                    } else {
                        ([0.0; 3], 0.0)
                    };
                    prototype_bounds.push((center, radius));
                    // Billboard impostor: the authored texture when the
                    // prefab carried one, else a bake of the mesh parts
                    // (only when this terrain ever billboards), else the
                    // procedural silhouette at draw time.
                    let has_bounds = bounds_min[0] <= bounds_max[0];
                    let baked = if prototype.billboard_texture.is_none()
                        && terrain.tree_billboard_distance > 0.0
                        && has_bounds
                        && !parts.is_empty()
                    {
                        self.bake_tree_billboard(
                            &parts,
                            bounds_min,
                            bounds_max,
                            &materials,
                            &key_light,
                            world_block_from_packed(
                                &world_lights_pos,
                                &world_lights_color,
                                &world_lights_cone,
                                &world_lights_forward,
                                &world_lights_shadow,
                                &world_lights_shadow2,
                                &world_fog,
                                self.quality.get().max_lights(),
                            ),
                        )
                    } else {
                        None
                    };
                    let (billboard_group, billboard_view) = match baked {
                        Some((view, group)) => (Some(group), Some(view)),
                        None => (None, None),
                    };
                    tree_prototype_info.push(GpuTreePrototypeInfo {
                        bounds_min: if has_bounds { bounds_min } else { [0.0; 3] },
                        bounds_max: if has_bounds { bounds_max } else { [0.0; 3] },
                        billboard_texture: prototype.billboard_texture,
                        billboard_group,
                        _billboard_view: billboard_view,
                        billboard_color: prototype.billboard_color,
                        billboard_cutoff: prototype.billboard_cutoff,
                    });
                    tree_prototypes.push(parts);
                }
                let axis_scale = [
                    math::length([
                        terrain.transform.0[0],
                        terrain.transform.0[1],
                        terrain.transform.0[2],
                    ]),
                    math::length([
                        terrain.transform.0[4],
                        terrain.transform.0[5],
                        terrain.transform.0[6],
                    ]),
                    math::length([
                        terrain.transform.0[8],
                        terrain.transform.0[9],
                        terrain.transform.0[10],
                    ]),
                ];
                let terrain_axis_scale = axis_scale.into_iter().fold(1e-6f32, f32::max);
                let mut tree_local = Vec::with_capacity(terrain.trees.len());
                let mut tree_bounds = Vec::with_capacity(terrain.trees.len());
                for tree in &terrain.trees {
                    let local = unity_scene::terrain::tree_instance_matrix(terrain, tree);
                    let (proto_center, proto_radius) = prototype_bounds
                        .get(tree.prototype)
                        .copied()
                        .unwrap_or(([0.0; 3], 0.0));
                    let center = terrain
                        .transform
                        .transform_point(local.transform_point(proto_center));
                    let scale = tree
                        .width_scale
                        .abs()
                        .max(tree.height_scale.abs())
                        .max(1e-6);
                    tree_bounds.push((center, proto_radius * scale * terrain_axis_scale));
                    tree_local.push(local);
                }

                // Detail prototypes: texture/render mode plus the mesh
                // parts reduced to position/UV geometry. A part draws
                // with its first submesh material's texture/tint/cutoff
                // (foliage parts are one material in practice; extra
                // submeshes would need their own draws for no visual
                // gain at grass scale).
                let mut detail_prototypes: Vec<GpuDetailPrototype> = Vec::new();
                for prototype in &terrain.detail_prototypes {
                    let mut parts = Vec::new();
                    for part in &prototype.parts {
                        if part.vertex_count == 0 || part.indices.is_empty() {
                            continue;
                        }
                        let vertices: Vec<FoliageVertexGpu> = part
                            .vertex_data
                            .as_chunks::<11>()
                            .0
                            .iter()
                            .map(|v| FoliageVertexGpu {
                                position: [v[0], v[1], v[2]],
                                uv: [v[9], v[10]],
                            })
                            .collect();
                        if vertices.is_empty() {
                            continue;
                        }
                        let material = part
                            .submeshes
                            .first()
                            .and_then(|sub| scene.materials.get(sub.material));
                        let (texture, color, cutoff) = match material {
                            Some(material) => (
                                material.main_texture,
                                material.color,
                                if material.surface == Surface::Opaque {
                                    0.0
                                } else {
                                    material.cutoff.clamp(0.01, 0.99)
                                },
                            ),
                            None => (None, [1.0; 4], 0.0),
                        };
                        let vertex =
                            self.device
                                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                    label: Some("detail mesh vertices"),
                                    contents: bytemuck::cast_slice(&vertices),
                                    usage: wgpu::BufferUsages::VERTEX,
                                });
                        let index =
                            self.device
                                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                    label: Some("detail mesh indices"),
                                    contents: bytemuck::cast_slice(&part.indices),
                                    usage: wgpu::BufferUsages::INDEX,
                                });
                        parts.push(GpuDetailPart {
                            vertex,
                            index,
                            index_count: part.indices.len() as u32,
                            texture,
                            color,
                            cutoff,
                            transform: part.transform,
                        });
                    }
                    detail_prototypes.push(GpuDetailPrototype {
                        texture: prototype.texture,
                        render_mode: prototype.render_mode,
                        is_mesh: prototype.is_mesh() && !parts.is_empty(),
                        parts,
                    });
                }
                // Evaluated detail instances, capped at upload so a
                // pathological paint job cannot allocate without bound;
                // the tier caps apply per frame on top. Sorted by the
                // stable density threshold: a tier's density fraction
                // is a prefix of this list.
                let mut detail_instances: Vec<GpuDetailInstance> =
                    unity_scene::terrain::build_detail_instances(terrain, 131_072)
                        .into_iter()
                        .map(|local| {
                            let base = terrain.transform.transform_point(local.position);
                            let height_world = local.height * axis_scale[1].max(1e-6);
                            let center = [base[0], base[1] + height_world * 0.5, base[2]];
                            let radius = (local.width.max(local.height) * 0.5 * terrain_axis_scale)
                                .max(0.05);
                            GpuDetailInstance {
                                local,
                                base,
                                center,
                                radius,
                            }
                        })
                        .collect();
                detail_instances.sort_by(|a, b| {
                    a.local
                        .random01
                        .partial_cmp(&b.local.random01)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });

                let (tmin, tmax) = terrain.world_bounds();
                let center = [
                    (tmin[0] + tmax[0]) * 0.5,
                    (tmin[1] + tmax[1]) * 0.5,
                    (tmin[2] + tmax[2]) * 0.5,
                ];
                let (reflection_probe, sh) =
                    probe_for_mesh(scene, center, terrain.lightmap.is_some());
                uploaded.push(GpuTerrain {
                    transform: terrain.transform,
                    chunks,
                    passes,
                    lightmap: terrain.lightmap.map(|a| a.index),
                    lightmap_st: terrain
                        .lightmap
                        .map(|a| a.scale_offset)
                        .unwrap_or([1.0, 1.0, 0.0, 0.0]),
                    reflection_probe,
                    sh,
                    casts_shadow: terrain.casts_shadow,
                    draw_heightmap: terrain.draw_heightmap,
                    draw_trees: terrain.draw_trees,
                    tree_distance: terrain.tree_distance,
                    tree_billboard_distance: terrain.tree_billboard_distance,
                    tree_cross_fade_length: terrain.tree_cross_fade_length,
                    tree_prototypes,
                    tree_prototype_info,
                    trees: terrain.trees.clone(),
                    tree_local,
                    tree_bounds,
                    detail_prototype_count: terrain.detail_prototypes.len(),
                    detail_prototypes,
                    detail_instances,
                    detail_distance: terrain.detail_distance,
                    axis_scale,
                });
            }
            uploaded
        };

        // Particle meshes (mesh render mode), one geometry per system that
        // carries one; billboard systems leave their slot empty.
        #[cfg(feature = "world")]
        let particle_meshes: Vec<Option<(wgpu::Buffer, wgpu::Buffer, u32)>> = scene
            .world
            .particles
            .iter()
            .map(|system| {
                let mesh = system.mesh.as_ref().filter(|m| m.is_usable())?;
                let vertices: Vec<ParticleVertexGpu> = mesh
                    .positions
                    .iter()
                    .enumerate()
                    .map(|(i, position)| ParticleVertexGpu {
                        position: *position,
                        uv: mesh.uvs.get(i).copied().unwrap_or([0.0, 0.0]),
                    })
                    .collect();
                let vertex = self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("particle mesh vertices"),
                        contents: bytemuck::cast_slice(&vertices),
                        usage: wgpu::BufferUsages::VERTEX,
                    });
                let index = self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("particle mesh indices"),
                        contents: bytemuck::cast_slice(&mesh.indices),
                        usage: wgpu::BufferUsages::INDEX,
                    });
                Some((vertex, index, mesh.indices.len() as u32))
            })
            .collect();

        Ok(GpuScene {
            geometries,
            static_batches,
            skinned_meshes,
            materials,
            has_ui_layer,
            ui_scene_groups,
            ugui: has_screen_ugui.then(|| scene.ugui.clone()),
            ugui_runtime: RefCell::new(GpuUguiRuntime::default()),
            ugui_canvas_count: scene.ugui.canvases.len(),
            _textures: textures,
            _fallbacks: [white_srgb, white_linear, flat_normal],
            _shadow_view: shadow_view,
            shadow_layer_views,
            _spot_shadow_view: spot_shadow_view,
            spot_shadow_layer_views,
            _point_shadow_view: point_shadow_view,
            point_shadow_layer_views,
            shadow_group,
            shadow_resolution,
            shadow_cascades,
            spot_shadow_resolution,
            spot_shadow_slots,
            point_shadow_resolution,
            point_shadow_slots,
            key_light,
            bounds: scene.bounds(),
            #[cfg(feature = "world")]
            world_lights_pos,
            #[cfg(feature = "world")]
            world_lights_color,
            #[cfg(feature = "world")]
            world_lights_cone,
            #[cfg(feature = "world")]
            world_lights_forward,
            #[cfg(feature = "world")]
            world_lights_shadow,
            #[cfg(feature = "world")]
            world_lights_shadow2,
            #[cfg(feature = "world")]
            world_fog,
            material_families,
            material_names,
            ambient: {
                #[cfg(feature = "world")]
                {
                    let ambient = &scene.world.ambient;
                    let scale = |c: [f32; 4]| {
                        [
                            c[0] * ambient.intensity,
                            c[1] * ambient.intensity,
                            c[2] * ambient.intensity,
                            c[3],
                        ]
                    };
                    [
                        scale(ambient.sky_color),
                        scale(ambient.equator_color),
                        scale(ambient.ground_color),
                    ]
                }
                #[cfg(not(feature = "world"))]
                {
                    [
                        [0.2, 0.2, 0.25, 1.0],
                        [0.2, 0.2, 0.2, 1.0],
                        [0.15, 0.15, 0.15, 1.0],
                    ]
                }
            },
            #[cfg(feature = "world")]
            material_textures,
            #[cfg(feature = "world")]
            lod_groups: scene.world.lod_groups.clone(),
            #[cfg(feature = "world")]
            terrains,
            #[cfg(feature = "world")]
            lines: scene.world.lines.clone(),
            #[cfg(feature = "world")]
            trails: scene.world.trails.clone(),
            #[cfg(feature = "world")]
            trail_histories: RefCell::new(vec![Vec::new(); scene.world.trails.len()]),
            #[cfg(feature = "world")]
            sprites: scene.world.sprites.clone(),
            #[cfg(feature = "world")]
            particles: scene.world.particles.clone(),
            #[cfg(feature = "world")]
            particle_meshes,
            #[cfg(feature = "world")]
            particle_clock: Cell::new(0.0),
            #[cfg(feature = "world")]
            particle_time_override: Cell::new(None),
            #[cfg(feature = "world")]
            post_process: scene.world.post_process,
            #[cfg(feature = "world")]
            mirrors: RefCell::new(scene.world.mirrors.clone()),
            #[cfg(feature = "world")]
            skybox,
            lightmap_groups,
            probe_groups,
            _probe_cube_views: probe_cube_views.into_iter().flatten().collect(),
            _shadow_texture: shadow_texture,
            _spot_shadow_texture: spot_shadow_texture,
            _point_shadow_texture: point_shadow_texture,
        })
    }

    /// Build a static mesh's GPU vertex buffer and combined multi-LOD index buffer.
    fn upload_static_geometry(
        &self,
        mesh: &unity_render_core::RenderMesh,
        local_bounds: BoundingSphere,
    ) -> GpuGeometry {
        let vertex = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("static vertices"),
                contents: bytemuck::cast_slice(&mesh.vertex_data),
                usage: wgpu::BufferUsages::VERTEX,
            });
        let uv2 = self.upload_uv2(mesh);

        // Pack LOD0 + optional LOD1/LOD2 into one index buffer per shared geometry.
        let mut combined_indices: Vec<u32> = Vec::with_capacity(mesh.indices.len() * 2);
        let mut submesh_lods: Vec<Vec<Range<u32>>> = Vec::new();
        let mut max_lods = 1usize;

        for sub in &mesh.submeshes {
            if sub.index_count == 0 {
                continue;
            }
            let src_start = sub.index_start as usize;
            let src_end = (src_start + sub.index_count as usize).min(mesh.indices.len());
            let lod0 = &mesh.indices[src_start..src_end];
            let mut ranges = Vec::with_capacity(3);

            let start0 = combined_indices.len() as u32;
            combined_indices.extend_from_slice(lod0);
            ranges.push(start0..combined_indices.len() as u32);

            // Never simplify 3D UI geometry (`RenderLayer::Ui`) so text and panel edges stay crisp.
            if mesh.layer == RenderLayer::World && lod0.len() >= LOD_MIN_TRIANGLES * 3 {
                // Pick the finest grid that reduces triangle count by at least 25%.
                let mut lod1: Option<(Vec<u32>, u32)> = None;
                for &cells in &[24u32, 14, 8] {
                    let cand = simplify_indices(&mesh.vertex_data, lod0, cells);
                    if cand.len() >= 12 && cand.len() * 4 < lod0.len() * 3 {
                        lod1 = Some((cand, cells));
                        break;
                    }
                }
                if let Some((lod1_idx, lod1_cells)) = lod1 {
                    let start1 = combined_indices.len() as u32;
                    combined_indices.extend_from_slice(&lod1_idx);
                    ranges.push(start1..combined_indices.len() as u32);

                    for &cells in &[10u32, 6, 4] {
                        if cells >= lod1_cells {
                            continue;
                        }
                        let cand = simplify_indices(&mesh.vertex_data, lod0, cells);
                        if cand.len() >= 12 && cand.len() * 4 < lod1_idx.len() * 3 {
                            let start2 = combined_indices.len() as u32;
                            combined_indices.extend_from_slice(&cand);
                            ranges.push(start2..combined_indices.len() as u32);
                            break;
                        }
                    }
                }
            }
            max_lods = max_lods.max(ranges.len());
            submesh_lods.push(ranges);
        }

        let index = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("static indices"),
                contents: bytemuck::cast_slice(&combined_indices),
                usage: wgpu::BufferUsages::INDEX,
            });

        GpuGeometry {
            vertex,
            uv2,
            skin_dummy: None,
            index,
            submesh_lods,
            max_lods,
            local_bounds,
            geometry_id: mesh.content_geometry_id(),
        }
    }

    /// Ensure the dynamic GPU instance buffer holds at least `count` matrices and upload `data`.
    fn upload_instances(&self, data: &[InstanceRecord]) {
        if data.is_empty() {
            return;
        }
        if data.len() > self.instance_capacity.get() {
            let new_cap = data.len().next_power_of_two().max(256);
            let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("instances"),
                size: (new_cap * std::mem::size_of::<InstanceRecord>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            *self.instance_buffer.borrow_mut() = buf;
            self.instance_capacity.set(new_cap);
        }
        let buf = self.instance_buffer.borrow();
        self.queue.write_buffer(&buf, 0, bytemuck::cast_slice(data));
    }

    /// Upload a mesh's second UV set, or zeros when it has none: the vertex layout always
    /// carries the attribute, and an unlightmapped mesh's zeros are never sampled because its
    /// draw binds the disabled lightmap group.
    /// Unit blend indices/weights for `vertex_count` static vertices: index
    /// 0 at weight 1, which with an identity palette leaves a
    /// shader-skinning program's static draw unmoved.
    fn skin_dummy_buffers(&self, vertex_count: u32) -> (wgpu::Buffer, wgpu::Buffer) {
        let count = vertex_count.max(1) as usize;
        let indices = vec![0u32; count * 4];
        let weights: Vec<f32> = (0..count).flat_map(|_| [1.0, 0.0, 0.0, 0.0]).collect();
        let make = |label: &'static str, contents: &[u8]| {
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage: wgpu::BufferUsages::VERTEX,
                })
        };
        (
            make(
                "real-shader dummy blend indices",
                bytemuck::cast_slice(&indices),
            ),
            make(
                "real-shader dummy blend weights",
                bytemuck::cast_slice(&weights),
            ),
        )
    }

    fn upload_uv2(&self, mesh: &unity_render_core::RenderMesh) -> wgpu::Buffer {
        let zeros;
        let data: &[[f32; 2]] = if mesh.has_uv2() {
            &mesh.uv2
        } else {
            zeros = vec![[0.0; 2]; mesh.vertex_count.max(1) as usize];
            &zeros
        };
        self.device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("uv2"),
                contents: bytemuck::cast_slice(data),
                usage: wgpu::BufferUsages::VERTEX,
            })
    }

    /// The lightmap bind group one draw binds: the scene page when the tier samples lightmaps
    /// and the draw was assigned a usable page, the disabled dummy otherwise.
    fn lightmap_group<'a>(
        &'a self,
        scene: &'a GpuScene,
        page: Option<usize>,
        is_ui: bool,
        tier: QualityTier,
    ) -> &'a wgpu::BindGroup {
        if lightmap_sampling_enabled(is_ui, tier) {
            if let Some(group) = page.and_then(|i| scene.lightmap_groups.get(i)) {
                return group;
            }
        }
        &self.dummy_lightmap
    }

    /// The reflection-probe bind group one draw binds: the object's probe when the tier
    /// samples probes, the disabled dummy otherwise.
    fn probe_group<'a>(
        &'a self,
        scene: &'a GpuScene,
        probe: Option<usize>,
        is_ui: bool,
        tier: QualityTier,
    ) -> &'a wgpu::BindGroup {
        if probe_sampling_enabled(is_ui, tier) {
            if let Some(group) = probe.and_then(|i| scene.probe_groups.get(i)) {
                return group;
            }
        }
        &self.dummy_probe
    }

    /// Recompute the bone palettes for `time`: the once-per-frame half of a frame. The
    /// shadow cascades are fitted to each view's frustum, so they are rendered inside the
    /// world draw pass that knows the view, not here.
    pub fn prepare(&self, scene: &GpuScene, time: f32) {
        let previous = self.frame_time.replace(time);
        let delta = time - previous;
        if delta > 0.0 && delta < 1.0 {
            self.frame_delta.set(delta);
        }
        self.update_bones(scene, time);
        // The particle clock follows the frame time unless the caller
        // pinned it with `GpuScene::set_particle_time`.
        #[cfg(feature = "world")]
        scene.particle_clock.set(time);
        #[cfg(not(feature = "world"))]
        let _ = scene;
    }

    /// Draw one view of [`RenderLayer::World`] into `color` and `depth` (clearing both).
    ///
    /// When [`FoveationConfig`] is enabled on the renderer, the world is drawn into a downscaled
    /// peripheral target plus an optional native-resolution inner fovea target, then composited
    /// into `color` and `depth` (writing exact world depth via `frag_depth`).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_world_into(
        &self,
        scene: &GpuScene,
        view: &View,
        color: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        depth: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Result<()> {
        if width == 0 || height == 0 {
            bail!("the frame size is empty");
        }
        // Planar mirrors reflect first, into their own targets in this
        // frame's format (linear HDR when post-processing will composite
        // over the result, so the reflection is tonemapped once, with
        // the frame). Their surface quads draw after the world pass,
        // depth-tested against it; the 3D UI layer and screen-space UI
        // still draw over them, and post-processing never runs inside a
        // reflection.
        #[cfg(feature = "world")]
        let mirror_frame = self.render_mirrors(scene, view, format, width, height);
        #[allow(unused_mut)]
        let mut stats = {
            #[cfg(feature = "vr")]
            if self.foveation.get().is_active() {
                self.draw_world_foveated(scene, view, color, format, depth, width, height)
            } else {
                self.draw_layer_pass(
                    scene,
                    view,
                    RenderLayer::World,
                    color,
                    format,
                    depth,
                    true,
                    false,
                    width,
                    height,
                )
            }
            #[cfg(not(feature = "vr"))]
            self.draw_layer_pass(
                scene,
                view,
                RenderLayer::World,
                color,
                format,
                depth,
                true,
                false,
                width,
                height,
            )
        };
        #[cfg(feature = "world")]
        if let Some(frame) = &mirror_frame {
            stats.mirror_reflections = frame.reflections;
            stats.draw_calls += frame.draw_calls;
            stats.triangles += frame.triangles;
            self.draw_mirror_quads(scene, view, color, format, depth, frame, None, &mut stats);
        }
        self.last_stats.set(stats);
        Ok(())
    }

    /// The foveated world pass (VR view): downscaled periphery plus an optional
    /// native-resolution inner fovea, composited into `color` and `depth`.
    #[cfg(feature = "vr")]
    #[allow(clippy::too_many_arguments)]
    fn draw_world_foveated(
        &self,
        scene: &GpuScene,
        view: &View,
        color: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        depth: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> FrameStats {
        let fov = self.foveation.get();
        let outer_scale = fov.outer_scale.clamp(0.2, 1.0);
        let outer_w = ((width as f32 * outer_scale).round() as u32).max(1);
        let outer_h = ((height as f32 * outer_scale).round() as u32).max(1);

        let aspect = width as f32 / height.max(1) as f32;
        let cx = fov.center[0].clamp(0.0, 1.0);
        let cy = fov.center[1].clamp(0.0, 1.0);
        let radius = fov.inner_radius.clamp(0.0, 1.5);
        let du = radius / (2.0 * aspect.max(1e-4));
        let dv = radius / 2.0;

        let px0 = ((cx - du) * width as f32).floor().clamp(0.0, width as f32) as u32;
        let px1 = ((cx + du) * width as f32).ceil().clamp(0.0, width as f32) as u32;
        let py0 = ((cy - dv) * height as f32)
            .floor()
            .clamp(0.0, height as f32) as u32;
        let py1 = ((cy + dv) * height as f32).ceil().clamp(0.0, height as f32) as u32;
        let raw_inner_w = px1.saturating_sub(px0);
        let raw_inner_h = py1.saturating_sub(py0);
        let use_inner = radius > 0.01 && raw_inner_w > 0 && raw_inner_h > 0;
        let inner_size = if use_inner {
            (raw_inner_w, raw_inner_h)
        } else {
            (1, 1)
        };

        self.ensure_foveate_targets(format, (outer_w, outer_h), inner_size);

        // Pass 1: peripheral (outer) world pass at reduced resolution.
        let mut stats = {
            let targets = self.foveate_targets.borrow();
            let t = targets.as_ref().unwrap();
            self.draw_layer_pass(
                scene,
                view,
                RenderLayer::World,
                &t.outer_color_view,
                format,
                &t.outer_depth_view,
                true,
                false,
                outer_w,
                outer_h,
            )
        };

        // Pass 2 (optional): native-resolution inner fovea world pass with cropped frustum.
        let fovea_rect = if use_inner {
            let u0 = px0 as f32 / width as f32;
            let u1 = px1 as f32 / width as f32;
            let v0 = py0 as f32 / height as f32;
            let v1 = py1 as f32 / height as f32;
            let cropped = crop_view_for_uv_rect(view, u0, v0, u1, v1);
            let inner_stats = {
                let targets = self.foveate_targets.borrow();
                let t = targets.as_ref().unwrap();
                self.draw_layer_pass(
                    scene,
                    &cropped,
                    RenderLayer::World,
                    &t.inner_color_view,
                    format,
                    &t.inner_depth_view,
                    true,
                    false,
                    inner_size.0,
                    inner_size.1,
                )
            };
            stats.draw_calls += inner_stats.draw_calls;
            stats.triangles += inner_stats.triangles;
            [u0, v0, 1.0 / (u1 - u0).max(1e-6), 1.0 / (v1 - v0).max(1e-6)]
        } else {
            [0.0, 0.0, 1.0, 1.0]
        };

        // Pass 3: composite outer + inner colour AND depth into the native targets.
        let params = FoveateParams {
            center_radius_feather: [cx, cy, radius, fov.feather.max(0.0)],
            fovea_rect,
            flags: [aspect, if use_inner { 1.0 } else { 0.0 }, 0.0, 0.0],
        };
        self.queue
            .write_buffer(&self.foveate_params_buffer, 0, bytemuck::bytes_of(&params));

        let targets = self.foveate_targets.borrow();
        let t = targets.as_ref().unwrap();
        let composite_pipe = self.foveate_pipeline(format);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("foveate composite"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("foveate composite"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.05,
                            g: 0.05,
                            b: 0.06,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&composite_pipe);
            pass.set_bind_group(0, &t.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit(Some(encoder.finish()));
        stats
    }

    /// Draw all 3D world-space UI meshes ([`RenderLayer::Ui`]) at full native resolution on top of
    /// an already-rendered world (`LoadOp::Load` on both `color` and `depth`), preserving depth
    /// occlusion against world geometry (hands, avatars, walls) while never applying foveation or
    /// LOD degradation.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_ui_3d_into(
        &self,
        scene: &GpuScene,
        view: &View,
        color: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        depth: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Result<()> {
        if width == 0 || height == 0 {
            bail!("the frame size is empty");
        }
        if !scene.has_ui_layer {
            return Ok(());
        }
        let ui_stats = self.draw_layer_pass(
            scene,
            view,
            RenderLayer::Ui,
            color,
            format,
            depth,
            false,
            false,
            width,
            height,
        );
        let mut combined = self.last_stats.get();
        combined.total_instances += ui_stats.total_instances;
        combined.drawn_instances += ui_stats.drawn_instances;
        combined.frustum_culled += ui_stats.frustum_culled;
        combined.draw_calls += ui_stats.draw_calls;
        combined.triangles += ui_stats.triangles;
        combined.ui_3d_instances += ui_stats.drawn_instances;
        self.last_stats.set(combined);
        Ok(())
    }

    /// Draw a 2D screen-space [`UiDrawList`] at full native resolution (never foveated, no depth
    /// test).
    ///
    /// - Pass `clear: None` to alpha-blend on top of the rendered 3D frame (desktop HUD / screen
    ///   overlay).
    /// - Pass `clear: Some([0.0, 0.0, 0.0, 0.0])` to render into a standalone transparent texture
    ///   (ideal for a VR OpenXR `XrCompositionLayerQuad` compositor layer).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_ui_2d_into(
        &self,
        scene: Option<&GpuScene>,
        ui: &UiDrawList,
        color: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        clear: Option<[f32; 4]>,
    ) -> Result<()> {
        if width == 0 || height == 0 {
            bail!("the frame size is empty");
        }
        if ui.is_empty() && clear.is_none() {
            return Ok(());
        }

        let uniform = Ui2dUniform {
            inv_viewport: [2.0 / width as f32, 2.0 / height as f32, 0.0, 0.0],
        };
        self.queue
            .write_buffer(&self.ui_2d_uniform_buffer, 0, bytemuck::bytes_of(&uniform));

        if !ui.is_empty() {
            self.upload_ui_2d_buffers(ui);
        }

        let vbuf = self.ui_2d_vertex_buffer.borrow();
        let ibuf = self.ui_2d_index_buffer.borrow();
        let ui_textures = self.ui_textures.borrow();
        let pipe = self.ui_2d_pipeline(format);

        let load_op = match clear {
            Some([r, g, b, a]) => wgpu::LoadOp::Clear(wgpu::Color {
                r: f64::from(r),
                g: f64::from(g),
                b: f64::from(b),
                a: f64::from(a),
            }),
            None => wgpu::LoadOp::Load,
        };

        let mut ui_draws = 0u32;
        let mut ui_tris = 0u32;

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ui 2d"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ui 2d"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: load_op,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if !ui.is_empty() {
                pass.set_pipeline(&pipe);
                pass.set_bind_group(0, &self.ui_2d_uniform_group, &[]);
                pass.set_vertex_buffer(0, vbuf.slice(..));
                pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);

                for cmd in &ui.commands {
                    if cmd.index_count == 0 {
                        continue;
                    }
                    let [sx, sy, sw, sh] = match cmd.clip_rect {
                        Some([x, y, w, h]) => {
                            let x0 = x.min(width);
                            let y0 = y.min(height);
                            let x1 = x.saturating_add(w).min(width);
                            let y1 = y.saturating_add(h).min(height);
                            [x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)]
                        }
                        None => [0, 0, width, height],
                    };
                    if sw == 0 || sh == 0 {
                        continue;
                    }
                    pass.set_scissor_rect(sx, sy, sw, sh);
                    let tex_group = match cmd.texture {
                        UiTexture::White => &self.ui_white_group,
                        UiTexture::Custom(id) => ui_textures
                            .get(id as usize)
                            .map(|t| &t.group)
                            .unwrap_or(&self.ui_white_group),
                        UiTexture::Scene(idx) => scene
                            .and_then(|s| s.ui_scene_groups.get(idx))
                            .unwrap_or(&self.ui_white_group),
                    };
                    pass.set_bind_group(1, tex_group, &[]);
                    pass.draw_indexed(cmd.index_start..cmd.index_start + cmd.index_count, 0, 0..1);
                    ui_draws += 1;
                    ui_tris += cmd.index_count / 3;
                }
            }
        }
        self.queue.submit(Some(encoder.finish()));

        if ui_draws > 0 {
            let mut stats = self.last_stats.get();
            stats.ui_2d_draw_calls += ui_draws;
            stats.draw_calls += ui_draws;
            stats.triangles += ui_tris;
            self.last_stats.set(stats);
        }
        Ok(())
    }

    /// Lay out and draw all ScreenSpace uGUI canvases in `scene` at full native resolution (never
    /// foveated), updating the scene's cached [`GlyphAtlas`] texture in-place as new glyphs are
    /// rasterized.
    ///
    /// - Pass `clear: None` to alpha-blend on top of the 3D frame.
    /// - Pass `clear: Some([0.0, 0.0, 0.0, 0.0])` to populate a standalone transparent target
    ///   (e.g. a VR OpenXR `XrCompositionLayerQuad`).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_ugui_into(
        &self,
        scene: &GpuScene,
        state: &UguiInteractionState,
        color: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        clear: Option<[f32; 4]>,
    ) -> Result<()> {
        if width == 0 || height == 0 {
            bail!("the frame size is empty");
        }
        let Some(ugui) = scene.ugui.as_ref() else {
            if clear.is_some() {
                return self.draw_ui_2d_into(
                    Some(scene),
                    &UiDrawList::new(),
                    color,
                    format,
                    width,
                    height,
                    clear,
                );
            }
            return Ok(());
        };

        let mut rt = scene.ugui_runtime.borrow_mut();
        let handle = match rt.atlas_handle {
            Some(h) => h,
            None => {
                let h = self.upload_ui_texture_bytes(
                    rt.atlas.width(),
                    rt.atlas.height(),
                    false,
                    rt.atlas.pixels(),
                );
                rt.atlas_handle = Some(h);
                rt.atlas_version = rt.atlas.version();
                h
            }
        };
        let GpuUguiRuntime {
            atlas,
            draw_list,
            last_layout,
            atlas_version,
            ..
        } = &mut *rt;
        draw_list.clear();
        *last_layout = unity_scene::ugui::build_screen_ui(
            ugui, width, height, state, atlas, handle, draw_list,
        );
        if atlas.version() != *atlas_version {
            self.update_ui_texture_bytes(
                handle,
                atlas.width(),
                atlas.height(),
                false,
                atlas.pixels(),
            );
            *atlas_version = atlas.version();
        }
        self.draw_ui_2d_into(Some(scene), draw_list, color, format, width, height, clear)
    }

    /// Draw one view (world pass with optional foveation + full-resolution 3D UI layer + full-res
    /// ScreenSpace uGUI canvases if enabled) into a colour target the caller owns.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_into(
        &self,
        scene: &GpuScene,
        view: &View,
        color: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        depth: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Result<()> {
        self.draw_world_and_ui_3d(scene, view, color, format, depth, width, height)?;
        if self.ugui_enabled.get() && scene.has_screen_ugui() {
            self.draw_ugui_into(
                scene,
                &UguiInteractionState::default(),
                color,
                format,
                width,
                height,
                None,
            )?;
        }
        Ok(())
    }

    /// Draw ScreenSpace uGUI canvases followed by an optional higher-priority custom 2D UI
    /// overlay (`custom_ui`) into `color`.
    ///
    /// Pass `clear: Some([0.0, 0.0, 0.0, 0.0])` to produce a single transparent VR
    /// `XrCompositionLayerQuad` texture that composites both Unity uGUI and custom host UI with
    /// custom UI always on top.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_ui_combined_2d_into(
        &self,
        scene: &GpuScene,
        ugui_state: &UguiInteractionState,
        custom_ui: Option<&UiDrawList>,
        color: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        clear: Option<[f32; 4]>,
    ) -> Result<()> {
        let mut next_clear = clear;
        if self.ugui_enabled.get() && scene.has_screen_ugui() {
            self.draw_ugui_into(scene, ugui_state, color, format, width, height, next_clear)?;
            next_clear = None;
        }
        if let Some(ui) = custom_ui {
            if !ui.is_empty() || next_clear.is_some() {
                self.draw_ui_2d_into(Some(scene), ui, color, format, width, height, next_clear)?;
                next_clear = None;
            }
        }
        if let Some(clear_color) = next_clear {
            // Neither uGUI nor custom UI had commands, but caller asked for a cleared target.
            let empty = UiDrawList::new();
            self.draw_ui_2d_into(
                Some(scene),
                &empty,
                color,
                format,
                width,
                height,
                Some(clear_color),
            )?;
        }
        Ok(())
    }

    /// Draw one view with an explicit [`UguiInteractionState`] and optional extra 2D overlay:
    /// 1. World pass (foveated if enabled)
    /// 2. 3D world-space UI (`RenderLayer::Ui`, full native res, depth-occluded)
    /// 3. ScreenSpace uGUI canvases (full native res, never foveated)
    /// 4. Optional `extra_ui` 2D overlay (full native res, highest priority / on top of uGUI)
    #[allow(clippy::too_many_arguments)]
    pub fn draw_into_with_ugui(
        &self,
        scene: &GpuScene,
        view: &View,
        ugui_state: &UguiInteractionState,
        extra_ui: Option<&UiDrawList>,
        color: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        depth: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Result<()> {
        self.draw_world_and_ui_3d(scene, view, color, format, depth, width, height)?;
        if self.ugui_enabled.get() && scene.has_screen_ugui() {
            self.draw_ugui_into(scene, ugui_state, color, format, width, height, None)?;
        }
        if let Some(ui) = extra_ui {
            if !ui.is_empty() {
                self.draw_ui_2d_into(Some(scene), ui, color, format, width, height, None)?;
            }
        }
        Ok(())
    }

    /// Draw one view (foveated world + full-res depth-occluded 3D UI + ScreenSpace uGUI + full-res
    /// 2D UI overlay).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_into_with_ui(
        &self,
        scene: &GpuScene,
        view: &View,
        ui: &UiDrawList,
        color: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        depth: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Result<()> {
        self.draw_into(scene, view, color, format, depth, width, height)?;
        if !ui.is_empty() {
            self.draw_ui_2d_into(Some(scene), ui, color, format, width, height, None)?;
        }
        Ok(())
    }

    /// Internal: render all meshes matching `layer` in one render pass.
    #[allow(clippy::too_many_arguments)]
    fn draw_layer_pass(
        &self,
        scene: &GpuScene,
        view: &View,
        layer: RenderLayer,
        color: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        depth: &wgpu::TextureView,
        clear: bool,
        mirrored: bool,
        width: u32,
        height: u32,
    ) -> FrameStats {
        let is_ui = layer == RenderLayer::Ui;
        let tier = self.quality.get();
        // Fit the key light's shadow cascades to this view and render them before the
        // colour pass samples them. At Low (or with a key light that casts nothing) no
        // shadow pass runs at all; a mixed key light still enables the shader branch so
        // lightmapped receivers can read the baked shadow mask.
        let cascades = if is_ui {
            CascadeSet::empty()
        } else {
            cascade_set(
                view,
                &scene.key_light,
                scene.bounds,
                scene.shadow_cascades,
                scene.shadow_resolution,
                tier,
            )
        };
        // Assign this frame's spot/point shadow slots by priority and render
        // every shadow map (cascades plus positional views) before the colour
        // pass samples them. The UI layer casts and receives none of them,
        // matching the directional cascades; a mirror reflection pass runs
        // this same world pass, so reflections carry the same shadows.
        let positional = if is_ui {
            PositionalShadowPlan::empty()
        } else {
            positional_shadow_plan(scene, view.eye, tier)
        };
        if cascades.count > 0 || positional.pass_count() > 0 {
            self.draw_shadows(scene, &cascades, &positional, view);
        }
        let key = scene.key_light;
        let mut world = world_globals_for(scene, tier.max_lights());
        for (i, &slot) in positional.assignments.iter().enumerate() {
            world.lights_shadow[i][0] = slot as f32;
        }
        world.count_and_flags[1] = 1.0 / scene.spot_shadow_resolution.max(1) as f32;
        world.count_and_flags[2] = 1.0 / scene.point_shadow_resolution.max(1) as f32;
        world.count_and_flags[3] = if positional.pass_count() > 0 {
            1.0
        } else {
            0.0
        };
        self.queue.write_buffer(
            &self.globals_buffer,
            0,
            bytemuck::bytes_of(&Globals {
                view_proj: view.view_projection,
                cascade_view_proj: cascades.matrices,
                cam_pos: [view.eye[0], view.eye[1], view.eye[2], 1.0],
                light_dir: [key.dir[0], key.dir[1], key.dir[2], 0.0],
                params: [0.32, if key.enabled { 1.0 } else { 0.0 }, 0.12, 0.0],
                shadow: [
                    1.0 / scene.shadow_resolution.max(1) as f32,
                    // Unity's bias (default 0.05) scaled into depth-buffer units.
                    (key.shadow.bias * 0.024).clamp(0.0, 0.01),
                    shadow_enabled_flag(is_ui, tier, &key),
                    key.shadow.strength.clamp(0.0, 1.0),
                ],
                shadow_params: [
                    cascades.count as f32,
                    key.shadow.normal_bias.max(0.0),
                    if key.shadow.soft { 1.0 } else { 0.0 },
                    // PCF tap spacing in texels: the authored shadow angle
                    // (`m_ShadowAngle`, degrees) widens the baseline one-texel
                    // spacing by a fifth of a texel per degree, capped at four.
                    (1.0 + key.shadow.angle.max(0.0) * 0.2).clamp(1.0, 4.0),
                ],
                key_color: [key.color[0], key.color[1], key.color[2], 0.0],
                cascade_splits: cascades.splits,
                cascade_texel: cascades.texel_world,
                spot_shadow_view_proj: positional.spot_matrices,
                world,
            }),
        );

        let frustum = Frustum::from_view_projection(&view.view_projection);
        let proj_y = vertical_projection_scale(&view.view_projection);
        let lod_settings = self.lod_settings.get();

        let mut stats = FrameStats {
            positional_shadow_passes: positional.pass_count(),
            ..FrameStats::default()
        };
        let mut batch_plans: Vec<[(u32, u32); 3]> = Vec::with_capacity(scene.static_batches.len());
        let mut skinned_plans: Vec<(usize, u32)> = Vec::with_capacity(scene.skinned_meshes.len());
        #[cfg(feature = "world")]
        let terrain_plans: Vec<TerrainPlan>;

        {
            let mut scratch = self.instance_scratch.borrow_mut();
            scratch.clear();
            let mut buckets: [Vec<InstanceRecord>; 3] = [Vec::new(), Vec::new(), Vec::new()];

            for batch in &scene.static_batches {
                if batch.layer != layer {
                    batch_plans.push([(0, 0); 3]);
                    continue;
                }
                let geo = &scene.geometries[batch.geo_idx];
                for b in &mut buckets {
                    b.clear();
                }
                for inst in &batch.instances {
                    stats.total_instances += 1;
                    if lod_settings.frustum_culling && !frustum.intersects_sphere(inst.world_bounds)
                    {
                        stats.frustum_culled += 1;
                        continue;
                    }
                    // An authored LODGroup member draws at its authored level
                    // (bucket 0: the mesh itself is the level geometry) with
                    // the group's cross-fade weight, instead of the automatic
                    // distance-LOD simplification; a non-member keeps the
                    // automatic selection. UI meshes are never simplified.
                    let (lod, fade) = if is_ui {
                        (0, 1.0)
                    } else if let Some(assignment) = inst.lod {
                        match lod_weight(scene, assignment, view, proj_y, &lod_settings) {
                            Some(weight) if weight > 0.0 => (0, weight),
                            _ => {
                                stats.distance_culled += 1;
                                continue;
                            }
                        }
                    } else {
                        let Some(chosen) = select_lod(
                            inst.world_bounds,
                            view,
                            proj_y,
                            &lod_settings,
                            geo.max_lods,
                        ) else {
                            stats.distance_culled += 1;
                            continue;
                        };
                        (chosen.min(2), 1.0)
                    };
                    // At Low the SH record is zeroed: the lite shader's probe branch stays
                    // off and the analytic ambient term applies, as with lightmaps.
                    let sh = if probe_sampling_enabled(is_ui, tier) {
                        inst.sh
                    } else {
                        NO_SH
                    };
                    buckets[lod].push(instance_record(inst.model, inst.lightmap_st, sh, fade));
                    stats.drawn_instances += 1;
                    stats.lod_counts[lod] += 1;
                }
                let mut plan = [(0u32, 0u32); 3];
                for lod in 0..3 {
                    let count = buckets[lod].len() as u32;
                    if count > 0 {
                        let first = scratch.len() as u32;
                        scratch.extend_from_slice(&buckets[lod]);
                        plan[lod] = (first, count);
                    }
                }
                batch_plans.push(plan);
            }

            for (mesh_idx, mesh) in scene.skinned_meshes.iter().enumerate() {
                if mesh.layer != layer {
                    continue;
                }
                stats.total_instances += 1;
                if lod_settings.frustum_culling && !frustum.intersects_sphere(mesh.world_bounds) {
                    stats.frustum_culled += 1;
                    continue;
                }
                // Authored LODGroup members follow the group selection, as
                // static instances do.
                let fade = if is_ui {
                    1.0
                } else if let Some(assignment) = mesh.lod {
                    match lod_weight(scene, assignment, view, proj_y, &lod_settings) {
                        Some(weight) if weight > 0.0 => weight,
                        _ => {
                            stats.distance_culled += 1;
                            continue;
                        }
                    }
                } else {
                    1.0
                };
                let first = scratch.len() as u32;
                let sh = if probe_sampling_enabled(is_ui, tier) {
                    mesh.sh
                } else {
                    NO_SH
                };
                scratch.push(instance_record(mesh.model, mesh.lightmap_st, sh, fade));
                skinned_plans.push((mesh_idx, first));
                stats.drawn_instances += 1;
            }

            // Terrain plan: visible chunks at their distance LOD, and tree
            // instances grouped by prototype part. Trees draw as full
            // meshes until the tier-scaled billboard distance, cross-fade
            // through the authored band (mesh and billboard together),
            // then draw as billboards in the foliage pass.
            #[cfg(feature = "world")]
            {
                terrain_plans = if is_ui {
                    scene
                        .terrains
                        .iter()
                        .map(|_| TerrainPlan::default())
                        .collect()
                } else {
                    let tier = self.quality.get();
                    scene
                        .terrains
                        .iter()
                        .map(|terrain| {
                            let mut plan = TerrainPlan::default();
                            if terrain.draw_heightmap {
                                let sh = if terrain.lightmap.is_some() && tier.lightmaps() {
                                    NO_SH
                                } else {
                                    terrain.sh
                                };
                                for (chunk_index, chunk) in terrain.chunks.iter().enumerate() {
                                    let sphere = BoundingSphere {
                                        center: chunk.center,
                                        radius: chunk.radius,
                                    };
                                    if !frustum.intersects_sphere(sphere) {
                                        continue;
                                    }
                                    let lod = unity_scene::terrain::chunk_lod(
                                        chunk.center,
                                        chunk.radius,
                                        chunk.lod_ranges.len(),
                                        view.eye,
                                        proj_y,
                                    );
                                    let first = scratch.len() as u32;
                                    scratch.push(instance_record(
                                        terrain.transform.0,
                                        terrain.lightmap_st,
                                        sh,
                                        1.0,
                                    ));
                                    stats.drawn_instances += 1;
                                    plan.chunks.push((chunk_index, lod, first));
                                }
                            }
                            if terrain.draw_trees && !terrain.trees.is_empty() {
                                for (proto_index, parts) in
                                    terrain.tree_prototypes.iter().enumerate()
                                {
                                    if parts.is_empty() {
                                        continue;
                                    }
                                    let visible: Vec<usize> = terrain
                                        .trees
                                        .iter()
                                        .enumerate()
                                        .filter(|(_, tree)| tree.prototype == proto_index)
                                        .filter(|(index, _)| {
                                            let (center, radius) = terrain.tree_bounds[*index];
                                            let distance = math::length([
                                                center[0] - view.eye[0],
                                                center[1] - view.eye[1],
                                                center[2] - view.eye[2],
                                            ]);
                                            let within = terrain.tree_distance <= 0.0
                                                || distance <= terrain.tree_distance + radius;
                                            // The mesh stops once the
                                            // billboard fade completes.
                                            let mesh =
                                                tree_billboard_alpha(terrain, distance, tier)
                                                    .is_none_or(|alpha| alpha < 1.0);
                                            within
                                                && mesh
                                                && frustum.intersects_sphere(BoundingSphere {
                                                    center,
                                                    radius,
                                                })
                                        })
                                        .map(|(index, _)| index)
                                        .collect();
                                    if visible.is_empty() {
                                        continue;
                                    }
                                    stats.tree_instances += visible.len() as u32;
                                    for (part_index, part) in parts.iter().enumerate() {
                                        let first = scratch.len() as u32;
                                        for &index in &visible {
                                            let model = terrain
                                                .transform
                                                .mul(&terrain.tree_local[index])
                                                .mul(&part.transform);
                                            scratch.push(instance_record(
                                                model.0,
                                                [1.0, 1.0, 0.0, 0.0],
                                                terrain.sh,
                                                1.0,
                                            ));
                                        }
                                        stats.drawn_instances += visible.len() as u32;
                                        plan.trees.push((
                                            proto_index,
                                            part_index,
                                            first,
                                            visible.len() as u32,
                                        ));
                                    }
                                }
                            }
                            plan
                        })
                        .collect()
                };
            }
            self.upload_instances(&scratch);
        }

        let instance_buf = self.instance_buffer.borrow();
        // Real-shader draws for this pass (empty when the path is inactive);
        // materials it covers skip the instanced reproduction draw below.
        let real_frame = self.prepare_real_draws(
            scene,
            view,
            layer,
            format,
            mirrored,
            width,
            height,
            &batch_plans,
            &skinned_plans,
        );
        let shader_mode = self.pass_shader_mode(scene, &batch_plans, &skinned_plans, tier);
        // World-component geometry for this frame (lines, trails, sprites),
        // evaluated and uploaded into the dynamic ribbon buffers.
        #[cfg(feature = "world")]
        let ribbon_draws = if is_ui {
            Vec::new()
        } else {
            self.build_ribbon_draws(scene, view)
        };
        #[cfg(feature = "world")]
        let ribbon_vertex_buf = self.ribbon_vertex_buffer.borrow();
        #[cfg(feature = "world")]
        let ribbon_index_buf = self.ribbon_index_buffer.borrow();
        // Particle systems for this frame: simulated at the particle clock
        // and uploaded as instances (one instanced draw per system).
        #[cfg(feature = "world")]
        let particle_draws = if is_ui {
            Vec::new()
        } else {
            self.build_particle_draws(scene, view)
        };
        #[cfg(feature = "world")]
        let particle_instance_buf = self.particle_instance_buffer.borrow();
        // Terrain foliage for this frame: detail grass (and far tree
        // billboards) filtered by the tier and uploaded as instances.
        // Mirror reflections call this same pass with the reflected
        // view, so foliage reflects too.
        #[cfg(feature = "world")]
        let foliage_draws = if is_ui {
            Vec::new()
        } else {
            self.build_foliage_draws(scene, view, &frustum)
        };
        #[cfg(feature = "world")]
        let foliage_instance_buf = self.foliage_instance_buffer.borrow();

        let color_load = if clear {
            // With fog on, geometry fades to the fog colour; clearing to
            // it (instead of the viewer's dark) keeps the background
            // continuous where no skybox covers it — mirror reflections
            // included. A skybox pass below covers the clear entirely.
            #[cfg(feature = "world")]
            let fog = world_globals_for(scene, 1);
            #[cfg(feature = "world")]
            let clear_color = if !is_ui && fog.fog_color[3] > 0.5 {
                wgpu::Color {
                    r: fog.fog_color[0] as f64,
                    g: fog.fog_color[1] as f64,
                    b: fog.fog_color[2] as f64,
                    a: 1.0,
                }
            } else {
                wgpu::Color {
                    r: 0.05,
                    g: 0.05,
                    b: 0.06,
                    a: 1.0,
                }
            };
            #[cfg(not(feature = "world"))]
            let clear_color = wgpu::Color {
                r: 0.05,
                g: 0.05,
                b: 0.06,
                a: 1.0,
            };
            wgpu::LoadOp::Clear(clear_color)
        } else {
            wgpu::LoadOp::Load
        };

        // The skybox background for this pass: written now, drawn first
        // inside the pass. Only a clearing world pass draws it (the UI
        // layer loads over the world; a mirror reflection clears, so the
        // sky reflects too).
        #[cfg(feature = "world")]
        let draw_skybox = clear && !is_ui && scene.skybox.is_some();
        #[cfg(feature = "world")]
        if draw_skybox {
            let gpu_sky = scene.skybox.as_ref().unwrap();
            let sky = &gpu_sky.sky;
            let fog = world_globals_for(scene, 1);
            let sun_dir = math::normalize([-key.dir[0], -key.dir[1], -key.dir[2]]);
            self.queue.write_buffer(
                &self.skybox_uniform_buffer,
                0,
                bytemuck::bytes_of(&SkyboxUniform {
                    inv_view_proj: Mat4(view.view_projection).inverse().0,
                    eye_mode: [view.eye[0], view.eye[1], view.eye[2], gpu_sky.mode],
                    tint: sky.tint,
                    sky_color: sky.sky_color,
                    horizon_color: sky.horizon_color,
                    ground_color: sky.ground_color,
                    params: [
                        sky.exposure,
                        sky.rotation,
                        sky.atmosphere_thickness,
                        sky.sun_size,
                    ],
                    sun_dir: [sun_dir[0], sun_dir[1], sun_dir[2], sky.sun_size_convergence],
                    sun_color: [
                        key.color[0],
                        key.color[1],
                        key.color[2],
                        if fog.fog_color[3] > 0.5 { 1.0 } else { 0.0 },
                    ],
                    fog_color: fog.fog_color,
                }),
            );
        }
        let depth_load = if clear {
            wgpu::LoadOp::Clear(1.0)
        } else {
            wgpu::LoadOp::Load
        };

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some(if is_ui { "ui 3d" } else { "world" }),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(if is_ui { "ui 3d" } else { "world" }),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: color_load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: depth_load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.globals_group, &[]);
            pass.set_bind_group(3, &scene.shadow_group, &[]);

            let pipelines = self.pipelines(format, shader_mode, mirrored);
            #[cfg(feature = "world")]
            let ribbon_opaque = self.ribbon_pipeline(format, false);
            #[cfg(feature = "world")]
            let ribbon_blend = self.ribbon_pipeline(format, true);
            #[cfg(feature = "world")]
            let terrain_first = self.terrain_pipeline(format, shader_mode, false, mirrored);
            #[cfg(feature = "world")]
            let terrain_additive = self.terrain_pipeline(format, shader_mode, true, mirrored);
            #[cfg(feature = "world")]
            let particle_alpha = self.particle_pipeline(format, 0);
            #[cfg(feature = "world")]
            let particle_additive = self.particle_pipeline(format, 1);
            #[cfg(feature = "world")]
            let particle_opaque = self.particle_pipeline(format, 2);
            #[cfg(feature = "world")]
            let foliage_opaque = self.foliage_pipeline(format, false);
            #[cfg(feature = "world")]
            let foliage_blend = self.foliage_pipeline(format, true);
            // 0) The skybox background: far depth, no depth write, so
            // every geometry draw below overwrites it and only the
            // uncovered background remains.
            #[cfg(feature = "world")]
            if draw_skybox {
                let pipeline = self.skybox_pipeline(format);
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &scene.skybox.as_ref().unwrap().group, &[]);
                pass.draw(0..3, 0..1);
                stats.skybox_draws += 1;
                stats.draw_calls += 1;
                stats.triangles += 1;
                // Restore the mesh layout's globals group.
                pass.set_bind_group(0, &self.globals_group, &[]);
            }
            for blend in [false, true] {
                // Foliage/ribbon/particle draws in the previous phase replace
                // bind group 0 with their own uniform group; restore the mesh
                // layout's globals (and shadow group) before mesh draws.
                pass.set_bind_group(0, &self.globals_group, &[]);
                pass.set_bind_group(3, &scene.shadow_group, &[]);
                // 1) Static instanced batches
                let static_pipe = if blend {
                    &pipelines.static_blend
                } else {
                    &pipelines.static_opaque
                };
                let mut static_bound = false;
                for (batch_idx, batch) in scene.static_batches.iter().enumerate() {
                    if batch.layer != layer {
                        continue;
                    }
                    if (blend && !batch.has_transparent) || (!blend && !batch.has_opaque) {
                        continue;
                    }
                    let plan = batch_plans[batch_idx];
                    if plan[0].1 == 0 && plan[1].1 == 0 && plan[2].1 == 0 {
                        continue;
                    }
                    if !static_bound {
                        pass.set_pipeline(static_pipe);
                        pass.set_vertex_buffer(2, instance_buf.slice(..));
                        pass.set_bind_group(2, &self.dummy_bones, &[]);
                        static_bound = true;
                    }
                    let geo = &scene.geometries[batch.geo_idx];
                    pass.set_vertex_buffer(0, geo.vertex.slice(..));
                    pass.set_vertex_buffer(1, geo.uv2.slice(..));
                    pass.set_index_buffer(geo.index.slice(..), wgpu::IndexFormat::Uint32);
                    pass.set_bind_group(
                        4,
                        self.lightmap_group(scene, batch.lightmap, is_ui, tier),
                        &[],
                    );
                    pass.set_bind_group(
                        5,
                        self.probe_group(scene, batch.reflection_probe, is_ui, tier),
                        &[],
                    );

                    for sub in &batch.submeshes {
                        if sub.transparent != blend {
                            continue;
                        }
                        if real_frame.covers(sub.material) {
                            continue;
                        }
                        pass.set_bind_group(1, &scene.materials[sub.material].group, &[]);
                        let lod_ranges = &geo.submesh_lods[sub.submesh_index];
                        for (lod, &(first_inst, count)) in plan.iter().enumerate() {
                            if count == 0 {
                                continue;
                            }
                            let idx_range = &lod_ranges[lod.min(lod_ranges.len() - 1)];
                            pass.draw_indexed(idx_range.clone(), 0, first_inst..first_inst + count);
                            stats.draw_calls += 1;
                            stats.triangles +=
                                ((idx_range.end - idx_range.start) / 3).saturating_mul(count);
                        }
                    }
                }

                // 2) Skinned meshes
                let skinned_pipe = if blend {
                    &pipelines.skinned_blend
                } else {
                    &pipelines.skinned_opaque
                };
                let mut skinned_bound = false;
                for &(mesh_idx, first_inst) in &skinned_plans {
                    let mesh = &scene.skinned_meshes[mesh_idx];
                    if !mesh.submeshes.iter().any(|s| s.transparent == blend) {
                        continue;
                    }
                    if !skinned_bound {
                        pass.set_pipeline(skinned_pipe);
                        pass.set_vertex_buffer(4, instance_buf.slice(..));
                        skinned_bound = true;
                    }
                    pass.set_vertex_buffer(0, mesh.vertex.slice(..));
                    pass.set_vertex_buffer(1, mesh.bone_attrs.0.slice(..));
                    pass.set_vertex_buffer(2, mesh.bone_attrs.1.slice(..));
                    pass.set_vertex_buffer(3, mesh.uv2.slice(..));
                    pass.set_index_buffer(mesh.index.slice(..), wgpu::IndexFormat::Uint32);
                    pass.set_bind_group(2, &mesh.bones.group, &[]);
                    pass.set_bind_group(
                        4,
                        self.lightmap_group(scene, mesh.lightmap, is_ui, tier),
                        &[],
                    );
                    pass.set_bind_group(
                        5,
                        self.probe_group(scene, mesh.reflection_probe, is_ui, tier),
                        &[],
                    );
                    for sub in &mesh.submeshes {
                        if sub.transparent != blend {
                            continue;
                        }
                        if real_frame.covers_skinned(mesh_idx, sub.material) {
                            continue;
                        }
                        pass.set_bind_group(1, &scene.materials[sub.material].group, &[]);
                        pass.draw_indexed(
                            sub.index_start..sub.index_start + sub.index_count,
                            0,
                            first_inst..first_inst + 1,
                        );
                        stats.draw_calls += 1;
                        stats.triangles += sub.index_count / 3;
                    }
                }

                // 2b) Real-shader draws: converted Unity programs for the
                // static instances and skinned submeshes whose material
                // resolved one.
                self.draw_real(
                    &mut pass,
                    scene,
                    &real_frame,
                    blend,
                    format,
                    mirrored,
                    &mut stats,
                );

                // 3) Terrains: the heightmap surface in splat passes (first
                // opaque, later ones additive over the same depth), then
                // tree instances through the static instancing path. The
                // surface binds its own group layout (globals, splat,
                // shadows, lightmap, probe), so the mesh shadow group is
                // restored afterwards for the tree draws.
                #[cfg(feature = "world")]
                if !is_ui {
                    if !blend {
                        let mut surface_bound = false;
                        for (terrain, plan) in scene.terrains.iter().zip(&terrain_plans) {
                            if plan.chunks.is_empty() || terrain.passes.is_empty() {
                                continue;
                            }
                            if !surface_bound {
                                pass.set_vertex_buffer(2, instance_buf.slice(..));
                                surface_bound = true;
                            }
                            pass.set_bind_group(2, &scene.shadow_group, &[]);
                            pass.set_bind_group(
                                3,
                                self.lightmap_group(scene, terrain.lightmap, is_ui, tier),
                                &[],
                            );
                            pass.set_bind_group(
                                4,
                                self.probe_group(scene, terrain.reflection_probe, is_ui, tier),
                                &[],
                            );
                            for (pass_index, group) in terrain.passes.iter().enumerate() {
                                pass.set_pipeline(if pass_index == 0 {
                                    &terrain_first
                                } else {
                                    &terrain_additive
                                });
                                pass.set_bind_group(1, group, &[]);
                                for &(chunk_index, lod, first_inst) in &plan.chunks {
                                    let chunk = &terrain.chunks[chunk_index];
                                    pass.set_vertex_buffer(0, chunk.vertex.slice(..));
                                    pass.set_vertex_buffer(1, chunk.uv2.slice(..));
                                    pass.set_index_buffer(
                                        chunk.index.slice(..),
                                        wgpu::IndexFormat::Uint32,
                                    );
                                    let range = chunk.lod_ranges
                                        [lod.min(chunk.lod_ranges.len() - 1)]
                                    .clone();
                                    pass.draw_indexed(range.clone(), 0, first_inst..first_inst + 1);
                                    stats.draw_calls += 1;
                                    stats.terrain_draws += 1;
                                    stats.triangles += (range.end - range.start) / 3;
                                }
                            }
                        }
                        if surface_bound {
                            // Back to the mesh layout's shadow group.
                            pass.set_bind_group(3, &scene.shadow_group, &[]);
                        }
                    }
                    // Trees, opaque submeshes with the opaque phase and
                    // transparent ones (foliage cards) with the blend phase.
                    let mut trees_bound = false;
                    for (terrain, plan) in scene.terrains.iter().zip(&terrain_plans) {
                        for &(proto_index, part_index, first_inst, count) in &plan.trees {
                            let part = &terrain.tree_prototypes[proto_index][part_index];
                            if !part.submeshes.iter().any(|s| s.transparent == blend) {
                                continue;
                            }
                            if !trees_bound {
                                pass.set_pipeline(static_pipe);
                                pass.set_vertex_buffer(2, instance_buf.slice(..));
                                pass.set_bind_group(2, &self.dummy_bones, &[]);
                                trees_bound = true;
                            }
                            pass.set_vertex_buffer(0, part.vertex.slice(..));
                            pass.set_vertex_buffer(1, part.uv2.slice(..));
                            pass.set_index_buffer(part.index.slice(..), wgpu::IndexFormat::Uint32);
                            pass.set_bind_group(
                                4,
                                self.lightmap_group(scene, None, is_ui, tier),
                                &[],
                            );
                            pass.set_bind_group(
                                5,
                                self.probe_group(scene, terrain.reflection_probe, is_ui, tier),
                                &[],
                            );
                            for sub in &part.submeshes {
                                if sub.transparent != blend {
                                    continue;
                                }
                                pass.set_bind_group(1, &scene.materials[sub.material].group, &[]);
                                pass.draw_indexed(
                                    sub.index_start..sub.index_start + sub.index_count,
                                    0,
                                    first_inst..first_inst + count,
                                );
                                stats.draw_calls += 1;
                                stats.triangles += (sub.index_count / 3).saturating_mul(count);
                            }
                        }
                    }
                }

                // 3b) Terrain foliage: detail grass and far tree
                // billboards, cutout-opaque with the opaque phase and
                // cross-fading billboards with the blend phase.
                #[cfg(feature = "world")]
                if !is_ui {
                    for draw in foliage_draws.iter().filter(|d| d.transparent == blend) {
                        pass.set_pipeline(if blend {
                            &foliage_blend
                        } else {
                            &foliage_opaque
                        });
                        let (vertex_buf, index_buf) = match draw.geometry {
                            FoliageGeometry::Quad => {
                                (&self.foliage_quad_vertex, &self.foliage_quad_index)
                            }
                            FoliageGeometry::DetailMesh(terrain, prototype, part) => {
                                let part = &scene.terrains[terrain].detail_prototypes[prototype]
                                    .parts[part];
                                (&part.vertex, &part.index)
                            }
                        };
                        pass.set_vertex_buffer(0, vertex_buf.slice(..));
                        pass.set_vertex_buffer(1, foliage_instance_buf.slice(..));
                        pass.set_index_buffer(index_buf.slice(..), wgpu::IndexFormat::Uint32);
                        pass.set_bind_group(0, &self.foliage_uniform_group, &[]);
                        let group = match &draw.texture_group {
                            Some(group) => group,
                            None => draw
                                .texture
                                .and_then(|i| scene.ui_scene_groups.get(i))
                                .unwrap_or(&self.ui_white_group),
                        };
                        pass.set_bind_group(1, group, &[]);
                        pass.draw_indexed(
                            0..draw.index_count,
                            0,
                            draw.instance_start..draw.instance_start + draw.instance_count,
                        );
                        stats.draw_calls += 1;
                        stats.triangles += (draw.index_count / 3) * draw.instance_count;
                        match draw.kind {
                            FoliageKind::Detail => {
                                stats.detail_draws += 1;
                                stats.detail_instances += draw.instance_count;
                            }
                            FoliageKind::TreeBillboard => {
                                stats.tree_billboards += draw.instance_count;
                            }
                        }
                    }
                }

                // 4) World components (line/trail ribbons, sprite quads):
                // unlit vertex-coloured geometry, opaque ones with the opaque
                // phase and transparent ones (the usual case) with the blend
                // phase, in sorting order.
                #[cfg(feature = "world")]
                {
                    let mut ribbon_bound = false;
                    for draw in ribbon_draws.iter().filter(|d| d.transparent == blend) {
                        if !ribbon_bound {
                            pass.set_pipeline(if blend { &ribbon_blend } else { &ribbon_opaque });
                            pass.set_vertex_buffer(0, ribbon_vertex_buf.slice(..));
                            pass.set_index_buffer(
                                ribbon_index_buf.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            pass.set_bind_group(0, &self.ribbon_uniform_group, &[]);
                            ribbon_bound = true;
                        }
                        let group = draw
                            .texture
                            .and_then(|i| scene.ui_scene_groups.get(i))
                            .unwrap_or(&self.ui_white_group);
                        pass.set_bind_group(1, group, &[]);
                        pass.draw_indexed(
                            draw.index_start..draw.index_start + draw.index_count,
                            draw.vertex_offset,
                            0..1,
                        );
                        stats.draw_calls += 1;
                        stats.ribbon_draws += 1;
                        stats.triangles += draw.index_count / 3;
                    }
                }

                // 5) Particle systems: instanced billboards/meshes, opaque
                // ones with the opaque phase and alpha/additive ones with
                // the blend phase, in sorting order.
                #[cfg(feature = "world")]
                {
                    use unity_render_core::world::ParticleBlend;
                    for draw in particle_draws
                        .iter()
                        .filter(|d| d.blend.is_transparent() == blend)
                    {
                        pass.set_pipeline(match draw.blend {
                            ParticleBlend::Alpha => &particle_alpha,
                            ParticleBlend::Additive => &particle_additive,
                            ParticleBlend::Opaque => &particle_opaque,
                        });
                        let (vertex_buf, index_buf, index_count) = match draw
                            .mesh
                            .and_then(|i| scene.particle_meshes.get(i))
                            .and_then(|m| m.as_ref())
                        {
                            Some((vertex, index, count)) => (vertex, index, *count),
                            None => (&self.particle_quad_vertex, &self.particle_quad_index, 6),
                        };
                        pass.set_vertex_buffer(0, vertex_buf.slice(..));
                        pass.set_vertex_buffer(1, particle_instance_buf.slice(..));
                        pass.set_index_buffer(index_buf.slice(..), wgpu::IndexFormat::Uint32);
                        pass.set_bind_group(0, &self.particle_uniform_group, &[]);
                        let group = draw
                            .texture
                            .and_then(|i| scene.ui_scene_groups.get(i))
                            .unwrap_or(&self.ui_white_group);
                        pass.set_bind_group(1, group, &[]);
                        pass.draw_indexed(
                            0..index_count,
                            0,
                            draw.instance_start..draw.instance_start + draw.instance_count,
                        );
                        stats.draw_calls += 1;
                        stats.particle_draws += 1;
                        stats.particles += draw.instance_count;
                        stats.triangles += (index_count / 3) * draw.instance_count;
                    }
                }
            }
        }
        self.queue.submit(Some(encoder.finish()));
        stats
    }

    /// Choose the fragment shader for one pass of [`Self::draw_into`].
    ///
    /// An explicit [`Self::set_shader_mode`] override wins outright. Otherwise the quality tier sets
    /// the baseline — lite at [`QualityTier::Low`] and [`QualityTier::Medium`] whatever the materials
    /// are — and only [`QualityTier::High`] may reach PBR, and then only when every material this pass
    /// draws belongs to a PBR-capable surface family ([`ShaderFamily::Standard`]). Toon, particle, uGUI,
    /// skybox and unlit families stay on the lite reproduction shader at every tier, which is what keeps
    /// a low-spec machine cheap on avatar-heavy scenes where most materials are not surface shaders.
    fn pass_shader_mode(
        &self,
        scene: &GpuScene,
        batch_plans: &[[(u32, u32); 3]],
        skinned_plans: &[(usize, u32)],
        tier: QualityTier,
    ) -> ShaderMode {
        // The scan covers every batch and skinned mesh rather than only the culled ones, so the choice
        // stays stable for a whole frame instead of flipping as instances leave the frustum.
        let families = scene
            .static_batches
            .iter()
            .enumerate()
            .filter(|(batch_idx, _)| {
                let plan = &batch_plans[*batch_idx];
                !(plan[0].1 == 0 && plan[1].1 == 0 && plan[2].1 == 0)
            })
            .flat_map(|(_, batch)| batch.submeshes.iter())
            .filter_map(|sub| scene.material_families.get(sub.material).copied())
            .chain(skinned_plans.iter().flat_map(|&(mesh_idx, _)| {
                scene.skinned_meshes[mesh_idx]
                    .submeshes
                    .iter()
                    .filter_map(|sub| scene.material_families.get(sub.material).copied())
            }));
        #[cfg(feature = "world")]
        let has_geometry = !scene.static_batches.is_empty()
            || !skinned_plans.is_empty()
            || !scene.terrains.is_empty();
        #[cfg(not(feature = "world"))]
        let has_geometry = !scene.static_batches.is_empty() || !skinned_plans.is_empty();
        pass_mode_for(tier, self.shader_override.get(), families, has_geometry)
    }

    /// Draw `views` (one for mono, two for stereo) at time `time`, returning one RGBA8 image per
    /// view, top row first.
    pub fn render_views(
        &self,
        scene: &GpuScene,
        views: &[View],
        time: f32,
        width: u32,
        height: u32,
    ) -> Result<Vec<Vec<u8>>> {
        if views.is_empty() {
            bail!("no views to render");
        }
        if width == 0 || height == 0 {
            bail!("the frame size is empty");
        }
        self.prepare(scene, time);

        let (color, color_view) = self.color_texture(width, height);
        let (_depth, depth_view) = self.depth_texture(width, height);
        let mut images = Vec::with_capacity(views.len());
        for view in views {
            self.draw_into(
                scene,
                view,
                &color_view,
                OFFSCREEN_FORMAT,
                &depth_view,
                width,
                height,
            )?;
            images.push(self.read_back(&color, width, height)?);
        }
        Ok(images)
    }

    /// Draw one view of the scene, from a camera.
    pub fn render(
        &self,
        scene: &GpuScene,
        camera: &Camera,
        time: f32,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>> {
        let view = View::mono(camera, width as f32 / height as f32);
        let mut images = self.render_views(scene, &[view], time, width, height)?;
        Ok(images.remove(0))
    }

    /// Draw one view of the scene (foveated world + full-res 3D UI) plus a 2D [`UiDrawList`]
    /// overlay at full native resolution, returning RGBA8 pixels.
    pub fn render_with_ui(
        &self,
        scene: &GpuScene,
        camera: &Camera,
        time: f32,
        ui: &UiDrawList,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>> {
        if width == 0 || height == 0 {
            bail!("the frame size is empty");
        }
        self.prepare(scene, time);
        let (color, color_view) = self.color_texture(width, height);
        let (_depth, depth_view) = self.depth_texture(width, height);
        let view = View::mono(camera, width as f32 / height as f32);
        self.draw_into_with_ui(
            scene,
            &view,
            ui,
            &color_view,
            OFFSCREEN_FORMAT,
            &depth_view,
            width,
            height,
        )?;
        self.read_back(&color, width, height)
    }

    /// Render a 2D [`UiDrawList`] into a standalone transparent RGBA8 buffer (the same path a VR
    /// host uses to populate an OpenXR `XrCompositionLayerQuad` texture).
    pub fn render_ui_2d(
        &self,
        scene: Option<&GpuScene>,
        ui: &UiDrawList,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>> {
        if width == 0 || height == 0 {
            bail!("the frame size is empty");
        }
        let (color, color_view) = self.color_texture(width, height);
        self.draw_ui_2d_into(
            scene,
            ui,
            &color_view,
            OFFSCREEN_FORMAT,
            width,
            height,
            Some([0.0, 0.0, 0.0, 0.0]),
        )?;
        self.read_back(&color, width, height)
    }

    /// Draw one view of the scene (foveated world + full-res 3D UI + full-res ScreenSpace uGUI
    /// using an explicit [`UguiInteractionState`]), returning RGBA8 pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn render_with_ugui(
        &self,
        scene: &GpuScene,
        camera: &Camera,
        time: f32,
        ugui_state: &UguiInteractionState,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>> {
        if width == 0 || height == 0 {
            bail!("the frame size is empty");
        }
        self.prepare(scene, time);
        let (color, color_view) = self.color_texture(width, height);
        let (_depth, depth_view) = self.depth_texture(width, height);
        let view = View::mono(camera, width as f32 / height as f32);
        self.draw_into_with_ugui(
            scene,
            &view,
            ugui_state,
            None,
            &color_view,
            OFFSCREEN_FORMAT,
            &depth_view,
            width,
            height,
        )?;
        self.read_back(&color, width, height)
    }

    /// Draw one view of the scene (foveated world + full-res 3D UI + full-res ScreenSpace uGUI
    /// + higher-priority full-res custom 2D UI on top), returning RGBA8 pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn render_with_ugui_and_ui(
        &self,
        scene: &GpuScene,
        camera: &Camera,
        time: f32,
        ugui_state: &UguiInteractionState,
        custom_ui: &UiDrawList,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>> {
        if width == 0 || height == 0 {
            bail!("the frame size is empty");
        }
        self.prepare(scene, time);
        let (color, color_view) = self.color_texture(width, height);
        let (_depth, depth_view) = self.depth_texture(width, height);
        let view = View::mono(camera, width as f32 / height as f32);
        self.draw_into_with_ugui(
            scene,
            &view,
            ugui_state,
            Some(custom_ui),
            &color_view,
            OFFSCREEN_FORMAT,
            &depth_view,
            width,
            height,
        )?;
        self.read_back(&color, width, height)
    }

    /// Render the scene's ScreenSpace uGUI canvases into a standalone transparent RGBA8 buffer
    /// (for VR OpenXR `XrCompositionLayerQuad` compositor layers).
    pub fn render_ugui_2d(
        &self,
        scene: &GpuScene,
        state: &UguiInteractionState,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>> {
        if width == 0 || height == 0 {
            bail!("the frame size is empty");
        }
        let (color, color_view) = self.color_texture(width, height);
        self.draw_ugui_into(
            scene,
            state,
            &color_view,
            OFFSCREEN_FORMAT,
            width,
            height,
            Some([0.0, 0.0, 0.0, 0.0]),
        )?;
        self.read_back(&color, width, height)
    }

    /// Render ScreenSpace uGUI canvases with a higher-priority custom 2D UI overlay on top into a
    /// single transparent RGBA8 buffer (for VR OpenXR `XrCompositionLayerQuad` layers).
    pub fn render_ui_combined_2d(
        &self,
        scene: &GpuScene,
        ugui_state: &UguiInteractionState,
        custom_ui: &UiDrawList,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>> {
        if width == 0 || height == 0 {
            bail!("the frame size is empty");
        }
        let (color, color_view) = self.color_texture(width, height);
        self.draw_ui_combined_2d_into(
            scene,
            ugui_state,
            Some(custom_ui),
            &color_view,
            OFFSCREEN_FORMAT,
            width,
            height,
            Some([0.0, 0.0, 0.0, 0.0]),
        )?;
        self.read_back(&color, width, height)
    }

    /// Render a sequence of `(camera, time)` frames reusing a single pair of offscreen textures,
    /// invoking `on_frame(frame_index, rgba8_pixels)` for each frame.
    pub fn render_frames<F>(
        &self,
        scene: &GpuScene,
        frames: &[(Camera, f32)],
        width: u32,
        height: u32,
        mut on_frame: F,
    ) -> Result<()>
    where
        F: FnMut(usize, Vec<u8>) -> Result<()>,
    {
        if frames.is_empty() {
            bail!("no frames to render");
        }
        if width == 0 || height == 0 {
            bail!("the frame size is empty");
        }
        let (color, color_view) = self.color_texture(width, height);
        let (_depth, depth_view) = self.depth_texture(width, height);
        let aspect = width as f32 / height as f32;

        for (i, &(camera, time)) in frames.iter().enumerate() {
            self.prepare(scene, time);
            let view = View::mono(&camera, aspect);
            self.draw_into(
                scene,
                &view,
                &color_view,
                OFFSCREEN_FORMAT,
                &depth_view,
                width,
                height,
            )?;
            let pixels = self.read_back(&color, width, height)?;
            on_frame(i, pixels)?;
        }
        Ok(())
    }

    /// Write an RGBA8 pixel buffer to `path` as a PNG.
    #[cfg(feature = "png")]
    pub fn write_png(path: &Path, width: u32, height: u32, pixels: &[u8]) -> Result<()> {
        let file = std::fs::File::create(path)
            .map_err(|e| anyhow::anyhow!("creating {}: {e}", path.display()))?;
        let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(pixels)?;
        Ok(())
    }

    /// Render one frame and write it to `path` as a PNG.
    #[cfg(feature = "png")]
    pub fn render_to_png(
        &self,
        scene: &GpuScene,
        camera: &Camera,
        time: f32,
        width: u32,
        height: u32,
        path: &Path,
    ) -> Result<()> {
        let pixels = self.render(scene, camera, time, width, height)?;
        Self::write_png(path, width, height, &pixels)
    }

    /// Render multiple `(camera, time)` frames and encode them into a looping animated GIF.
    #[cfg(feature = "gif")]
    pub fn render_to_gif(
        &self,
        scene: &GpuScene,
        frames: &[(Camera, f32)],
        width: u32,
        height: u32,
        fps: f32,
        path: &Path,
    ) -> Result<()> {
        let w = u16::try_from(width).map_err(|_| anyhow::anyhow!("GIF width {width} > 65535"))?;
        let h =
            u16::try_from(height).map_err(|_| anyhow::anyhow!("GIF height {height} > 65535"))?;
        let file = std::fs::File::create(path)
            .map_err(|e| anyhow::anyhow!("creating {}: {e}", path.display()))?;
        let mut encoder = gif::Encoder::new(std::io::BufWriter::new(file), w, h, &[])?;
        encoder.set_repeat(gif::Repeat::Infinite)?;
        let delay = (100.0 / fps.max(1.0)).round().clamp(2.0, 65535.0) as u16;

        self.render_frames(scene, frames, width, height, |_idx, mut pixels| {
            let mut frame = gif::Frame::from_rgba_speed(w, h, &mut pixels, 10);
            frame.delay = delay;
            encoder.write_frame(&frame)?;
            Ok(())
        })
    }

    fn color_texture(&self, width: u32, height: u32) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("frame"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OFFSCREEN_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }

    /// A depth target. The window loop keeps one of these across frames and rebuilds it on resize.
    pub fn depth_texture(&self, width: u32, height: u32) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }

    pub(crate) fn read_back(
        &self,
        color: &wgpu::Texture,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>> {
        self.read_back_bytes(color, width, height, 4)
    }

    /// [`Self::read_back`] for wider texels (e.g. RGBA16F HDR capture,
    /// 8 bytes per pixel). Returns tightly packed rows.
    pub(crate) fn read_back_bytes(
        &self,
        color: &wgpu::Texture,
        width: u32,
        height: u32,
        bytes_per_pixel: u32,
    ) -> Result<Vec<u8>> {
        let row = width * bytes_per_pixel;
        let padded = row.div_ceil(256) * 256;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (padded * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("readback"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: color,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));

        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })?;
        let mapped = slice.get_mapped_range()?;
        let mut pixels = Vec::with_capacity((row * height) as usize);
        for y in 0..height as usize {
            let start = y * padded as usize;
            pixels.extend_from_slice(&mapped[start..start + row as usize]);
        }
        drop(mapped);
        readback.unmap();
        Ok(pixels)
    }

    /// The colour pipelines for `(format, mode)`, built on first use and cached.
    /// `mirrored` selects the front-face-flipped variant the planar
    /// mirror reflection pass needs: the reflection matrix has
    /// determinant -1, so every triangle's winding flips and the usual
    /// back-face culling would cull the whole mirrored scene.
    fn pipelines(
        &self,
        format: wgpu::TextureFormat,
        mode: ShaderMode,
        mirrored: bool,
    ) -> std::cell::Ref<'_, ColorPipelines> {
        let key = (format, mode, mirrored);
        if !self.pipelines.borrow().contains_key(&key) {
            let module = match mode {
                ShaderMode::Pbr => &self.pbr_module,
                ShaderMode::Lite => &self.lite_module,
            };
            let make = |label: &str,
                        vertex: &str,
                        layouts: &[wgpu::VertexBufferLayout<'static>],
                        blend: bool| {
                let buffers: Vec<Option<wgpu::VertexBufferLayout>> =
                    layouts.iter().cloned().map(Some).collect();
                let targets = [Some(wgpu::ColorTargetState {
                    format,
                    blend: if blend {
                        Some(wgpu::BlendState::ALPHA_BLENDING)
                    } else {
                        Some(wgpu::BlendState::REPLACE)
                    },
                    write_mask: wgpu::ColorWrites::ALL,
                })];
                self.device
                    .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                        label: Some(label),
                        layout: Some(&self.pipeline_layout),
                        vertex: wgpu::VertexState {
                            module,
                            entry_point: Some(vertex),
                            compilation_options: Default::default(),
                            buffers: &buffers,
                        },
                        fragment: Some(wgpu::FragmentState {
                            module,
                            entry_point: Some(shaders::FRAGMENT),
                            compilation_options: Default::default(),
                            targets: &targets,
                        }),
                        primitive: wgpu::PrimitiveState {
                            topology: wgpu::PrimitiveTopology::TriangleList,
                            front_face: if mirrored {
                                wgpu::FrontFace::Cw
                            } else {
                                wgpu::FrontFace::Ccw
                            },
                            cull_mode: Some(wgpu::Face::Back),
                            ..Default::default()
                        },
                        depth_stencil: Some(wgpu::DepthStencilState {
                            format: DEPTH_FORMAT,
                            depth_write_enabled: Some(!blend),
                            depth_compare: Some(wgpu::CompareFunction::Less),
                            stencil: wgpu::StencilState::default(),
                            bias: wgpu::DepthBiasState::default(),
                        }),
                        multisample: wgpu::MultisampleState::default(),
                        multiview_mask: None,
                        cache: None,
                    })
            };
            let built = ColorPipelines {
                static_opaque: make(
                    "static opaque",
                    shaders::STATIC_VERTEX,
                    &self.static_buffers,
                    false,
                ),
                static_blend: make(
                    "static blend",
                    shaders::STATIC_VERTEX,
                    &self.static_buffers,
                    true,
                ),
                skinned_opaque: make(
                    "skinned opaque",
                    shaders::SKINNED_VERTEX,
                    &self.skinned_buffers,
                    false,
                ),
                skinned_blend: make(
                    "skinned blend",
                    shaders::SKINNED_VERTEX,
                    &self.skinned_buffers,
                    true,
                ),
            };
            self.pipelines.borrow_mut().insert(key, built);
        }
        std::cell::Ref::map(self.pipelines.borrow(), |map| &map[&key])
    }

    /// Cached fullscreen foveation composite pipeline for `format` (writes both colour and depth).
    #[cfg(feature = "vr")]
    fn foveate_pipeline(
        &self,
        format: wgpu::TextureFormat,
    ) -> std::cell::Ref<'_, wgpu::RenderPipeline> {
        if !self.foveate_pipelines.borrow().contains_key(&format) {
            let targets = [Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })];
            let pipe = self
                .device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("foveate composite"),
                    layout: Some(&self.foveate_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &self.foveate_module,
                        entry_point: Some(shaders::FOVEATE_VERTEX),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &self.foveate_module,
                        entry_point: Some(shaders::FOVEATE_FRAGMENT),
                        compilation_options: Default::default(),
                        targets: &targets,
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::Always),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                });
            self.foveate_pipelines.borrow_mut().insert(format, pipe);
        }
        std::cell::Ref::map(self.foveate_pipelines.borrow(), |map| &map[&format])
    }

    /// Cached 2D screen-space UI overlay pipeline for `format`.
    fn ui_2d_pipeline(
        &self,
        format: wgpu::TextureFormat,
    ) -> std::cell::Ref<'_, wgpu::RenderPipeline> {
        if !self.ui_2d_pipelines.borrow().contains_key(&format) {
            let targets = [Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })];
            let vlayout = [Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Ui2dVertexGpu>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &[
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x2,
                        offset: 0,
                        shader_location: 0,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x2,
                        offset: 8,
                        shader_location: 1,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x4,
                        offset: 16,
                        shader_location: 2,
                    },
                ],
            })];
            let pipe = self
                .device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("ui 2d"),
                    layout: Some(&self.ui_2d_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &self.ui_2d_module,
                        entry_point: Some(shaders::UI_2D_VERTEX),
                        compilation_options: Default::default(),
                        buffers: &vlayout,
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &self.ui_2d_module,
                        entry_point: Some(shaders::UI_2D_FRAGMENT),
                        compilation_options: Default::default(),
                        targets: &targets,
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                });
            self.ui_2d_pipelines.borrow_mut().insert(format, pipe);
        }
        std::cell::Ref::map(self.ui_2d_pipelines.borrow(), |map| &map[&format])
    }

    /// Ensure cached foveated intermediate colour+depth targets match `(format, outer_size, inner_size)`.
    #[cfg(feature = "vr")]
    fn ensure_foveate_targets(
        &self,
        format: wgpu::TextureFormat,
        outer_size: (u32, u32),
        inner_size: (u32, u32),
    ) {
        let mut slot = self.foveate_targets.borrow_mut();
        if let Some(existing) = slot.as_ref() {
            if existing.format == format
                && existing.outer_size == outer_size
                && existing.inner_size == inner_size
            {
                return;
            }
        }
        let make_color = |label: &str, w: u32, h: u32| {
            let tex = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: w.max(1),
                    height: h.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view)
        };
        let make_depth = |label: &str, w: u32, h: u32| {
            let tex = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: w.max(1),
                    height: h.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view)
        };

        let (outer_color, outer_color_view) =
            make_color("foveate outer color", outer_size.0, outer_size.1);
        let (outer_depth, outer_depth_view) =
            make_depth("foveate outer depth", outer_size.0, outer_size.1);
        let (inner_color, inner_color_view) =
            make_color("foveate inner color", inner_size.0, inner_size.1);
        let (inner_depth, inner_depth_view) =
            make_depth("foveate inner depth", inner_size.0, inner_size.1);

        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("foveate composite"),
            layout: &self.foveate_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.foveate_params_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&outer_color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&outer_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&inner_color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&inner_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&self.clamp_sampler),
                },
            ],
        });

        *slot = Some(FoveateTargets {
            format,
            outer_size,
            inner_size,
            _outer_color: outer_color,
            outer_color_view,
            _outer_depth: outer_depth,
            outer_depth_view,
            _inner_color: inner_color,
            inner_color_view,
            _inner_depth: inner_depth,
            inner_depth_view,
            bind_group,
        });
    }

    /// Draw the world pass plus the 3D world-space UI layer, applying the
    /// scene's authored post-processing when it has an effective profile
    /// and the quality tier allows it (Phase 4-1).
    ///
    /// With post-processing, world + 3D UI render into a linear RGBA16F HDR
    /// target (the caller's depth is used as-is, so depth occlusion and the
    /// depth the caller gets back are unchanged; foveation, when active,
    /// composites into the HDR target the same way), then bloom /
    /// exposure / tonemapping / vignette composite into `color`.
    /// Screen-space UI is drawn by the callers *after* this, so it is never
    /// bloomed or tonemapped — Unity's ScreenSpace-Overlay behaviour.
    ///
    /// Without an effective profile (or at [`QualityTier::Low`], where the
    /// reproduction path spends nothing on post-process) this is exactly
    /// the traditional direct-to-target path: no intermediate target, no
    /// extra pass, pixel-identical output.
    #[allow(clippy::too_many_arguments)]
    fn draw_world_and_ui_3d(
        &self,
        scene: &GpuScene,
        view: &View,
        color: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        depth: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Result<()> {
        #[cfg(feature = "world")]
        if let Some(post) = scene
            .post_process
            .filter(|post| post.is_effective() && self.quality.get().post_process())
        {
            return self.draw_world_post(scene, view, color, format, depth, width, height, post);
        }
        self.draw_world_into(scene, view, color, format, depth, width, height)?;
        if scene.has_ui_layer {
            self.draw_ui_3d_into(scene, view, color, format, depth, width, height)?;
        }
        Ok(())
    }

    /// The post-processing path of [`Self::draw_world_and_ui_3d`]: world +
    /// 3D UI into the HDR target, then the bloom chain and composite.
    #[cfg(feature = "world")]
    #[allow(clippy::too_many_arguments)]
    fn draw_world_post(
        &self,
        scene: &GpuScene,
        view: &View,
        color: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        depth: &wgpu::TextureView,
        width: u32,
        height: u32,
        post: unity_render_core::world::PostProcess,
    ) -> Result<()> {
        let tier = self.quality.get();
        let (levels, divisor) = bloom_plan(&post, tier);
        self.ensure_post_targets(width, height, levels, divisor);
        let hdr_view = self
            .post_targets
            .borrow()
            .as_ref()
            .expect("post targets just ensured")
            .hdr_view
            .clone();
        self.draw_world_into(scene, view, &hdr_view, HDR_FORMAT, depth, width, height)?;
        if scene.has_ui_layer {
            self.draw_ui_3d_into(scene, view, &hdr_view, HDR_FORMAT, depth, width, height)?;
        }
        self.run_post_process(&post, color, format, width, height);
        Ok(())
    }

    /// Run the bloom mip chain (when the profile blooms) and the final
    /// composite into `color`, over the HDR target the world pass filled.
    #[cfg(feature = "world")]
    fn run_post_process(
        &self,
        post: &unity_render_core::world::PostProcess,
        color: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) {
        use unity_render_core::world::Tonemapper;
        let bloom = post.bloom.filter(|b| b.is_effective());
        let vignette = post.vignette.filter(|v| v.is_effective());
        let base = PostParams {
            bloom: bloom.map_or([0.0, 1.0, 0.5, 65472.0], |b| {
                [b.intensity, b.threshold, b.soft_knee, b.clamp]
            }),
            bloom_color: bloom.map_or([1.0, 1.0, 1.0, 1.0], |b| b.color),
            grade: [
                post.exposure,
                match post.tonemapper {
                    Tonemapper::None => 0.0,
                    Tonemapper::Neutral => 1.0,
                    Tonemapper::Aces => 2.0,
                },
                post.contrast,
                post.saturation,
            ],
            grade2: [
                post.temperature,
                post.tint,
                post.hue_shift,
                width as f32 / height.max(1) as f32,
            ],
            color_filter: post.color_filter,
            vignette: vignette.map_or([0.0, 0.2, 1.0, 0.0], |v| {
                [
                    v.intensity,
                    v.smoothness,
                    v.roundness,
                    if v.rounded { 1.0 } else { 0.0 },
                ]
            }),
            vignette_color: vignette.map_or([0.0, 0.0, 0.0, 1.0], |v| v.color),
            vignette_center: vignette.map_or([0.5, 0.5, 0.0, 0.0], |v| {
                [
                    v.center[0],
                    v.center[1],
                    if bloom.is_some() { 1.0 } else { 0.0 },
                    0.0,
                ]
            }),
            texel: [
                1.0 / width.max(1) as f32,
                1.0 / height.max(1) as f32,
                0.0,
                0.0,
            ],
        };
        // The has-bloom flag rides in vignette_center.z even with no
        // vignette; set it from the bloom alone.
        let mut base = base;
        base.vignette_center[2] = if bloom.is_some() { 1.0 } else { 0.0 };

        let targets = self.post_targets.borrow();
        let targets = targets.as_ref().expect("post targets ensured by caller");
        let levels = targets.bloom_views.len();
        let mut draws = 0u32;

        // One fullscreen pass: write the params (only the texel size
        // changes between passes), then submit. Submissions and buffer
        // writes queue in order, so each pass sees its own params.
        let mut pass = |label: &str,
                        entry: &'static str,
                        target_format: wgpu::TextureFormat,
                        target: &wgpu::TextureView,
                        group: &wgpu::BindGroup,
                        load: wgpu::LoadOp<wgpu::Color>,
                        texel: [f32; 2]| {
            let mut params = base;
            params.texel = [texel[0], texel[1], 0.0, 0.0];
            self.queue
                .write_buffer(&self.post_params_buffer, 0, bytemuck::bytes_of(&params));
            let pipeline = self.post_pipeline(entry, target_format);
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
            {
                let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(label),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                render_pass.set_pipeline(&pipeline);
                render_pass.set_bind_group(0, group, &[]);
                render_pass.draw(0..3, 0..1);
            }
            self.queue.submit(Some(encoder.finish()));
            draws += 1;
        };

        if levels > 0 {
            let clear = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
            // Prefilter the HDR frame into the first bloom mip.
            pass(
                "bloom prefilter",
                shaders::POST_BLOOM_PREFILTER,
                HDR_FORMAT,
                &targets.bloom_views[0],
                &targets.prefilter_group,
                clear,
                base.texel[..2].try_into().unwrap(),
            );
            // Downsample chain.
            for level in 0..levels - 1 {
                let (sw, sh) = targets.bloom_sizes[level];
                pass(
                    "bloom downsample",
                    shaders::POST_BLOOM_DOWN,
                    HDR_FORMAT,
                    &targets.bloom_views[level + 1],
                    &targets.down_groups[level],
                    clear,
                    [1.0 / sw.max(1) as f32, 1.0 / sh.max(1) as f32],
                );
            }
            // Upsample chain, additively accumulating into each larger mip.
            for level in (0..levels - 1).rev() {
                let (sw, sh) = targets.bloom_sizes[level + 1];
                pass(
                    "bloom upsample",
                    shaders::POST_BLOOM_UP,
                    HDR_FORMAT,
                    &targets.bloom_views[level],
                    &targets.up_groups[level],
                    wgpu::LoadOp::Load,
                    [1.0 / sw.max(1) as f32, 1.0 / sh.max(1) as f32],
                );
            }
        }
        // Final composite: HDR + bloom, grading, tonemapping, vignette.
        pass(
            "post composite",
            shaders::POST_COMPOSITE,
            format,
            color,
            &targets.composite_group,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            base.texel[..2].try_into().unwrap(),
        );

        let mut stats = self.last_stats.get();
        stats.draw_calls += draws;
        stats.post_process_draws = draws;
        self.last_stats.set(stats);
    }

    /// Render every active mirror's reflection texture for this frame
    /// (Phase 4-3), returning the frame record the surface quads draw
    /// from, or `None` when the scene has no enabled usable mirror at
    /// all (the common case: zero cost, pixel-identical frame).
    ///
    /// A mirror reflects when it is enabled, usable, facing the eye,
    /// within its `max_distance`, mirrors are switched on and the tier
    /// allows reflections; the nearest [`QualityTier::max_mirrors`] win.
    /// Each reflection is a full scene draw from the reflected view
    /// (oblique-clipped at the plane, winding flipped) in the frame's
    /// own format — so under post-processing it is linear HDR and the
    /// composite tonemaps it once, with the frame; post-processing
    /// itself never runs inside a reflection. Shadows and fog come
    /// along through the ordinary layer pass: cascades refit to the
    /// reflected view (and the main pass refits them back), and fog
    /// distances measure the true eye → surface → object path because
    /// the reflected eye is the shader's camera.
    ///
    /// Mirror-in-mirror recursion is one level deep: with several
    /// active mirrors, a preliminary round renders each reflection
    /// without mirror surfaces, then a second round re-renders each
    /// with the other mirrors' quads (sampling the preliminary
    /// textures) drawn in. A lone mirror never draws itself.
    #[cfg(feature = "world")]
    fn render_mirrors(
        &self,
        scene: &GpuScene,
        view: &View,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Option<MirrorFrame> {
        use unity_render_core::world::Mirror;
        let mirrors = scene.mirrors.borrow().clone();
        if !mirrors.iter().any(|m| m.enabled && m.is_usable()) {
            return None;
        }
        let tier = self.quality.get();
        let mut frame = MirrorFrame {
            reflected: Vec::new(),
            reflections: 0,
            draw_calls: 0,
            triangles: 0,
        };
        if !self.mirrors_enabled.get() || tier.max_mirrors() == 0 {
            return Some(frame);
        }
        // Candidates: facing the eye, in range, with a reflected view.
        let mut candidates: Vec<(usize, f32, View)> = mirrors
            .iter()
            .enumerate()
            .filter(|(_, m)| m.enabled && m.is_usable())
            .filter_map(|(index, m)| {
                let dist = math::length(math::sub(m.center, view.eye));
                if m.max_distance > 0.0 && dist > m.max_distance {
                    return None;
                }
                m.reflected_view(view).map(|v| (index, dist, v))
            })
            .collect();
        candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
        candidates.truncate(tier.max_mirrors());
        candidates.sort_by_key(|(index, _, _)| *index);
        if candidates.is_empty() {
            return Some(frame);
        }
        frame.reflected = candidates
            .iter()
            .enumerate()
            .map(|(slot, (index, _, _))| (*index, slot))
            .collect();

        let rounds = if candidates.len() > 1 { 2 } else { 1 };
        for round in 0..rounds {
            for (slot, (index, _, reflected)) in candidates.iter().enumerate() {
                let mirror = mirrors[*index];
                let ceiling = tier.mirror_resolution();
                let res_w = if mirror.resolution == 0 {
                    ceiling
                } else {
                    mirror.resolution.min(ceiling)
                }
                .max(16);
                let res_h =
                    ((res_w as f32 * height as f32 / width.max(1) as f32).round() as u32).max(16);
                self.ensure_mirror_target(slot, (res_w, res_h), format);
                let (color_view, depth_view) = {
                    let targets = self.mirror_targets.borrow();
                    (targets[slot].view.clone(), targets[slot].depth_view.clone())
                };
                let mut clear = true;
                if mirror.layer_mask & Mirror::LAYER_WORLD != 0 {
                    let stats = self.draw_layer_pass(
                        scene,
                        reflected,
                        RenderLayer::World,
                        &color_view,
                        format,
                        &depth_view,
                        clear,
                        true,
                        res_w,
                        res_h,
                    );
                    frame.draw_calls += stats.draw_calls;
                    frame.triangles += stats.triangles;
                    clear = false;
                }
                if mirror.layer_mask & Mirror::LAYER_UI != 0 && scene.has_ui_layer {
                    let stats = self.draw_layer_pass(
                        scene,
                        reflected,
                        RenderLayer::Ui,
                        &color_view,
                        format,
                        &depth_view,
                        clear,
                        true,
                        res_w,
                        res_h,
                    );
                    frame.draw_calls += stats.draw_calls;
                    frame.triangles += stats.triangles;
                    clear = false;
                }
                if clear {
                    // The mask asked for nothing this scene has: still
                    // clear, so the surface shows the frame clear colour
                    // rather than last frame's reflection.
                    self.clear_target(&color_view, &depth_view);
                }
                frame.reflections += 1;
                if round == 1 {
                    // One recursion level: the other mirrors' surfaces,
                    // sampling their preliminary-round textures, drawn
                    // into this reflection from its virtual eye.
                    let mut quad_stats = FrameStats::default();
                    self.draw_mirror_quads(
                        scene,
                        reflected,
                        &color_view,
                        format,
                        &depth_view,
                        &frame,
                        Some(*index),
                        &mut quad_stats,
                    );
                    frame.draw_calls += quad_stats.draw_calls;
                    frame.triangles += quad_stats.triangles;
                }
            }
        }
        Some(frame)
    }

    /// Clear a colour+depth target pair to the frame clear colour.
    #[cfg(feature = "world")]
    fn clear_target(&self, color: &wgpu::TextureView, depth: &wgpu::TextureView) {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("mirror clear"),
            });
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("mirror clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.05,
                        g: 0.05,
                        b: 0.06,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        self.queue.submit(Some(encoder.finish()));
    }

    /// Draw every enabled mirror's surface quad into `color`/`depth`
    /// (loading both), sampling the reflection textures `frame`
    /// rendered. Mirrors without a reflection this frame — Low tier,
    /// mirrors off, out of range, beyond the tier's count cap, or seen
    /// from behind — draw the dark fallback surface instead, so the
    /// mirror remains an object in the world. `exclude` skips one
    /// mirror (a reflection never draws its own surface).
    ///
    /// The quads are opaque and depth-writing, drawn after the world
    /// pass: they occlude and are occluded like world geometry, and
    /// the 3D UI / screen-space UI drawn afterwards stays on top.
    /// Transparent world geometry in front of a mirror was blended
    /// before the quad draws, so it does not tint the reflection — the
    /// same ordering limit an opaque mirror mesh in the world pass
    /// would have if it sorted with the opaque phase.
    #[cfg(feature = "world")]
    #[allow(clippy::too_many_arguments)]
    fn draw_mirror_quads(
        &self,
        scene: &GpuScene,
        view: &View,
        color: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        depth: &wgpu::TextureView,
        frame: &MirrorFrame,
        exclude: Option<usize>,
        stats: &mut FrameStats,
    ) {
        let mirrors = scene.mirrors.borrow().clone();
        let world = world_globals_for(scene, self.quality.get().max_lights());
        let pipeline = self.mirror_pipeline(format);
        for (index, mirror) in mirrors.iter().enumerate() {
            if !mirror.enabled || !mirror.is_usable() || exclude == Some(index) {
                continue;
            }
            let slot = frame
                .reflected
                .iter()
                .find(|(i, _)| *i == index)
                .map(|(_, slot)| *slot);
            let has_reflection = slot.is_some() && mirror.signed_distance(view.eye) > 0.0;
            let uniform = MirrorUniform {
                view_proj: view.view_projection,
                eye: [
                    view.eye[0],
                    view.eye[1],
                    view.eye[2],
                    mirror.intensity.max(0.0),
                ],
                tint: [
                    mirror.tint[0],
                    mirror.tint[1],
                    mirror.tint[2],
                    if has_reflection { 1.0 } else { 0.0 },
                ],
                normal: {
                    let n = mirror.unit_normal();
                    [n[0], n[1], n[2], 0.0]
                },
                fog_color: world.fog_color,
                fog_params: world.fog_params,
            };
            self.queue
                .write_buffer(&self.mirror_uniform_buffer, 0, bytemuck::bytes_of(&uniform));
            self.queue.write_buffer(
                &self.mirror_vertex_buffer,
                0,
                bytemuck::cast_slice(&mirror.corners()),
            );
            let group = match slot {
                Some(slot) if has_reflection => self.mirror_targets.borrow()[slot].group.clone(),
                _ => self.mirror_dummy_group.clone(),
            };
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("mirror surface"),
                });
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("mirror surface"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: color,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.set_vertex_buffer(0, self.mirror_vertex_buffer.slice(..));
                pass.set_index_buffer(
                    self.mirror_index_buffer.slice(..),
                    wgpu::IndexFormat::Uint32,
                );
                pass.draw_indexed(0..6, 0, 0..1);
            }
            self.queue.submit(Some(encoder.finish()));
            stats.mirror_quads += 1;
            stats.draw_calls += 1;
            stats.triangles += 2;
        }
    }

    /// The skybox background pipeline for `format`, built on first use:
    /// fullscreen triangle, far-depth LessEqual, no depth write, no
    /// culling (the triangle's winding flips under a mirrored view).
    #[cfg(feature = "world")]
    fn skybox_pipeline(&self, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
        if let Some(pipeline) = self.skybox_pipelines.borrow().get(&format) {
            return pipeline.clone();
        }
        let pipeline = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("skybox"),
                layout: Some(&self.skybox_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &self.skybox_module,
                    entry_point: Some("vs_skybox"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.skybox_module,
                    entry_point: Some("fs_skybox"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });
        self.skybox_pipelines
            .borrow_mut()
            .insert(format, pipeline.clone());
        pipeline
    }

    /// The mirror surface pipeline for `format`, built on first use.
    /// Double-sided (the shader darkens the back face), opaque,
    /// depth-tested and depth-writing like world geometry.
    #[cfg(feature = "world")]
    fn mirror_pipeline(&self, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
        if let Some(pipeline) = self.mirror_pipelines.borrow().get(&format) {
            return pipeline.clone();
        }
        let targets = [Some(wgpu::ColorTargetState {
            format,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let vlayout = [Some(wgpu::VertexBufferLayout {
            array_stride: 12,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            }],
        })];
        let pipeline = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("mirror surface"),
                layout: Some(&self.mirror_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &self.mirror_module,
                    entry_point: Some(shaders::MIRROR_VERTEX),
                    compilation_options: Default::default(),
                    buffers: &vlayout,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.mirror_module,
                    entry_point: Some(shaders::MIRROR_FRAGMENT),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });
        self.mirror_pipelines
            .borrow_mut()
            .insert(format, pipeline.clone());
        pipeline
    }

    /// Ensure cached reflection target `slot` matches `(size, format)`,
    /// rebuilding it (with its bind group) when it does not.
    #[cfg(feature = "world")]
    fn ensure_mirror_target(&self, slot: usize, size: (u32, u32), format: wgpu::TextureFormat) {
        let mut targets = self.mirror_targets.borrow_mut();
        if let Some(existing) = targets.get(slot) {
            if existing.size == size && existing.format == format {
                return;
            }
        }
        let make = |label: &str, format: wgpu::TextureFormat| {
            let tex = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size.0.max(1),
                    height: size.1.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view)
        };
        let (texture, view) = make("mirror reflection", format);
        let (depth, depth_view) = make("mirror reflection depth", DEPTH_FORMAT);
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mirror reflection"),
            layout: &self.mirror_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.mirror_uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.clamp_sampler),
                },
            ],
        });
        let target = MirrorTarget {
            size,
            format,
            _texture: texture,
            view,
            _depth: depth,
            depth_view,
            group,
        };
        if slot < targets.len() {
            targets[slot] = target;
        } else {
            targets.push(target);
        }
    }

    /// Cached post-processing pipeline for one entry point and target
    /// format. The upsample entry blends additively; the rest replace.
    #[cfg(feature = "world")]
    fn post_pipeline(
        &self,
        entry: &'static str,
        format: wgpu::TextureFormat,
    ) -> std::cell::Ref<'_, wgpu::RenderPipeline> {
        let key = (entry, format);
        if !self.post_pipelines.borrow().contains_key(&key) {
            let blend = if entry == shaders::POST_BLOOM_UP {
                wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::One,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent::REPLACE,
                }
            } else {
                wgpu::BlendState::REPLACE
            };
            let targets = [Some(wgpu::ColorTargetState {
                format,
                blend: Some(blend),
                write_mask: wgpu::ColorWrites::ALL,
            })];
            let pipe = self
                .device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("post process"),
                    layout: Some(&self.post_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &self.post_module,
                        entry_point: Some(shaders::POST_VERTEX),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &self.post_module,
                        entry_point: Some(entry),
                        compilation_options: Default::default(),
                        targets: &targets,
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                });
            self.post_pipelines.borrow_mut().insert(key, pipe);
        }
        std::cell::Ref::map(self.post_pipelines.borrow(), |map| &map[&key])
    }

    /// Ensure the cached HDR + bloom-mip targets match `(width, height,
    /// levels, divisor)`, rebuilding (with their bind groups) when the
    /// frame size or the bloom plan changes.
    #[cfg(feature = "world")]
    fn ensure_post_targets(&self, width: u32, height: u32, levels: usize, divisor: u32) {
        let mut slot = self.post_targets.borrow_mut();
        if let Some(existing) = slot.as_ref() {
            if existing.size == (width, height)
                && existing.bloom_views.len() == levels
                && existing.bloom_divisor == divisor
            {
                return;
            }
        }
        let make_hdr = |label: &str, w: u32, h: u32| {
            let tex = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: w.max(1),
                    height: h.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: HDR_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view)
        };
        let make_group = |scene_view: &wgpu::TextureView, bloom_view: &wgpu::TextureView| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("post process"),
                layout: &self.post_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.post_params_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(scene_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(bloom_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&self.clamp_sampler),
                    },
                ],
            })
        };

        let (hdr, hdr_view) = make_hdr("post hdr", width, height);
        let mut bloom_textures = Vec::with_capacity(levels);
        let mut bloom_views = Vec::with_capacity(levels);
        let mut bloom_sizes = Vec::with_capacity(levels);
        let mut size = (
            (width / divisor.max(1)).max(1),
            (height / divisor.max(1)).max(1),
        );
        for _ in 0..levels {
            let (tex, view) = make_hdr("bloom mip", size.0, size.1);
            bloom_textures.push(tex);
            bloom_views.push(view);
            bloom_sizes.push(size);
            size = ((size.0 / 2).max(1), (size.1 / 2).max(1));
        }
        let prefilter_group = make_group(&hdr_view, &self._post_dummy_view);
        let down_groups = (0..levels.saturating_sub(1))
            .map(|level| make_group(&bloom_views[level], &self._post_dummy_view))
            .collect();
        let up_groups = (0..levels.saturating_sub(1))
            .map(|level| make_group(&bloom_views[level + 1], &self._post_dummy_view))
            .collect();
        let composite_group = make_group(
            &hdr_view,
            bloom_views.first().unwrap_or(&self._post_dummy_view),
        );

        *slot = Some(PostTargets {
            size: (width, height),
            bloom_divisor: divisor,
            _hdr: hdr,
            hdr_view,
            _bloom: bloom_textures,
            bloom_views,
            bloom_sizes,
            prefilter_group,
            down_groups,
            up_groups,
            composite_group,
        });
    }

    /// Upload 2D UI vertex and index buffers, growing dynamic buffers as needed.
    fn upload_ui_2d_buffers(&self, ui: &UiDrawList) {
        let mut scratch = self.ui_2d_vertex_scratch.borrow_mut();
        scratch.clear();
        scratch.extend(ui.vertices.iter().map(|v| Ui2dVertexGpu {
            position: v.position,
            uv: v.uv,
            color: v.color,
        }));
        if scratch.len() > self.ui_2d_vertex_capacity.get() {
            let new_cap = scratch.len().next_power_of_two().max(256);
            let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ui 2d vertices"),
                size: (new_cap * std::mem::size_of::<Ui2dVertexGpu>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            *self.ui_2d_vertex_buffer.borrow_mut() = buf;
            self.ui_2d_vertex_capacity.set(new_cap);
        }
        if !scratch.is_empty() {
            let vbuf = self.ui_2d_vertex_buffer.borrow();
            self.queue
                .write_buffer(&vbuf, 0, bytemuck::cast_slice(&scratch));
        }

        if ui.indices.len() > self.ui_2d_index_capacity.get() {
            let new_cap = ui.indices.len().next_power_of_two().max(512);
            let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ui 2d indices"),
                size: (new_cap * 4) as u64,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            *self.ui_2d_index_buffer.borrow_mut() = buf;
            self.ui_2d_index_capacity.set(new_cap);
        }
        if !ui.indices.is_empty() {
            let ibuf = self.ui_2d_index_buffer.borrow();
            self.queue
                .write_buffer(&ibuf, 0, bytemuck::cast_slice(&ui.indices));
        }
    }

    /// Evaluate this frame's world components (lines, trails with their
    /// supplied history, sprites) into the dynamic ribbon buffers and return
    /// their draws, transparent ones in sorting order. Evaluation lives in
    /// `unity-scene`; this only uploads and resolves textures/blend modes.
    #[cfg(feature = "world")]
    fn build_ribbon_draws(&self, scene: &GpuScene, view: &View) -> Vec<RibbonDraw> {
        use unity_scene::components::{line_ribbon, sprite_quad, trail_ribbon, RibbonMesh};

        let mut meshes: Vec<RibbonMesh> = Vec::new();
        for line in &scene.lines {
            meshes.push(line_ribbon(line, view.eye));
        }
        {
            let histories = scene.trail_histories.borrow();
            for (trail, history) in scene.trails.iter().zip(histories.iter()) {
                meshes.push(trail_ribbon(trail, history, view.eye));
            }
        }
        for sprite in &scene.sprites {
            meshes.push(sprite_quad(sprite));
        }
        meshes.retain(|m| !m.is_empty());
        if meshes.is_empty() {
            return Vec::new();
        }
        // Opaque first (drawn in the opaque phase regardless), then
        // transparent in sorting order; the pass filters by blend phase.
        let transparent_of = |mesh: &RibbonMesh| -> bool {
            scene
                .materials
                .get(mesh.material)
                .map(|m| m.transparent)
                // The trailing default material is Unity's sprite/line
                // default: transparent.
                .unwrap_or(true)
        };
        meshes.sort_by_key(|m| (transparent_of(m), m.sorting_order));

        self.queue.write_buffer(
            &self.ribbon_uniform_buffer,
            0,
            bytemuck::cast_slice(&view.view_projection),
        );
        let vertex_count: usize = meshes.iter().map(|m| m.vertices.len()).sum();
        let index_count: usize = meshes.iter().map(|m| m.indices.len()).sum();
        if vertex_count > self.ribbon_vertex_capacity.get() {
            let new_cap = vertex_count.next_power_of_two().max(256);
            *self.ribbon_vertex_buffer.borrow_mut() =
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("ribbon vertices"),
                    size: (new_cap * std::mem::size_of::<RibbonVertexGpu>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
            self.ribbon_vertex_capacity.set(new_cap);
        }
        if index_count > self.ribbon_index_capacity.get() {
            let new_cap = index_count.next_power_of_two().max(512);
            *self.ribbon_index_buffer.borrow_mut() =
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("ribbon indices"),
                    size: (new_cap * 4) as u64,
                    usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
            self.ribbon_index_capacity.set(new_cap);
        }

        let mut vertices: Vec<RibbonVertexGpu> = Vec::with_capacity(vertex_count);
        let mut indices: Vec<u32> = Vec::with_capacity(index_count);
        let mut draws = Vec::with_capacity(meshes.len());
        for mesh in &meshes {
            let vertex_offset = vertices.len() as i32;
            let index_start = indices.len() as u32;
            vertices.extend(mesh.vertices.iter().map(|v| RibbonVertexGpu {
                position: v.position,
                uv: v.uv,
                color: v.color,
            }));
            indices.extend_from_slice(&mesh.indices);
            draws.push(RibbonDraw {
                index_start,
                index_count: mesh.indices.len() as u32,
                vertex_offset,
                texture: mesh.texture.or_else(|| {
                    scene
                        .material_textures
                        .get(mesh.material)
                        .copied()
                        .flatten()
                }),
                transparent: transparent_of(mesh),
            });
        }
        {
            let vbuf = self.ribbon_vertex_buffer.borrow();
            self.queue
                .write_buffer(&vbuf, 0, bytemuck::cast_slice(&vertices));
        }
        {
            let ibuf = self.ribbon_index_buffer.borrow();
            self.queue
                .write_buffer(&ibuf, 0, bytemuck::cast_slice(&indices));
        }
        draws
    }

    /// The ribbon pipeline for `(format, blend)`, built on first use and cached.
    /// Depth-tested against the world; transparent ribbons do not write depth.
    #[cfg(feature = "world")]
    fn ribbon_pipeline(&self, format: wgpu::TextureFormat, blend: bool) -> wgpu::RenderPipeline {
        let key = (format, blend);
        if !self.ribbon_pipelines.borrow().contains_key(&key) {
            let targets = [Some(wgpu::ColorTargetState {
                format,
                blend: Some(if blend {
                    wgpu::BlendState::ALPHA_BLENDING
                } else {
                    wgpu::BlendState::REPLACE
                }),
                write_mask: wgpu::ColorWrites::ALL,
            })];
            let vlayout = [Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<RibbonVertexGpu>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &[
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x3,
                        offset: 0,
                        shader_location: 0,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x2,
                        offset: 12,
                        shader_location: 1,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x4,
                        offset: 20,
                        shader_location: 2,
                    },
                ],
            })];
            let pipeline = self
                .device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(if blend {
                        "ribbon blend"
                    } else {
                        "ribbon opaque"
                    }),
                    layout: Some(&self.ribbon_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &self.ribbon_module,
                        entry_point: Some("vs_ribbon"),
                        compilation_options: Default::default(),
                        buffers: &vlayout,
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &self.ribbon_module,
                        entry_point: Some("fs_ribbon"),
                        compilation_options: Default::default(),
                        targets: &targets,
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        // Ribbons and sprites are visible from both sides.
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(!blend),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                });
            self.ribbon_pipelines.borrow_mut().insert(key, pipeline);
        }
        // Cloned handle: the caller holds the opaque and blend pipelines at
        // once, which two RefCell borrows across a cache insert cannot do.
        self.ribbon_pipelines.borrow()[&key].clone()
    }

    /// Simulate this frame's particle systems at the scene's particle time
    /// and upload their instances, returning one draw per non-empty system
    /// in sorting order. Simulation lives in `unity-scene` and is
    /// deterministic in `(system, time)`; this only uploads and resolves
    /// textures/blend modes. The quality tier caps each system's particle
    /// count (strict at Low).
    #[cfg(feature = "world")]
    fn build_particle_draws(&self, scene: &GpuScene, view: &View) -> Vec<ParticleDraw> {
        use unity_render_core::world::ParticleRenderMode;
        if scene.particles.is_empty() {
            return Vec::new();
        }
        let time = scene.particle_time();
        let cap = self.quality.get().max_particles();

        // Camera basis from the view-projection rows: row 0 is the right
        // axis scaled by proj_x, row 1 the up axis scaled by proj_y, and
        // row 3 the forward axis (perspective w row).
        let vp = &view.view_projection;
        let row = |r: usize| [vp[r], vp[4 + r], vp[8 + r]];
        let norm = |v: [f32; 3]| {
            let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            if len > 1e-9 {
                [v[0] / len, v[1] / len, v[2] / len]
            } else {
                [0.0; 3]
            }
        };
        let right = norm(row(0));
        let up_row = row(1);
        let proj_y = (up_row[0] * up_row[0] + up_row[1] * up_row[1] + up_row[2] * up_row[2]).sqrt();
        let up = norm(up_row);
        let mut forward = norm(row(3));
        if forward == [0.0; 3] {
            // Orthographic projection: forward is right × up, negated.
            forward = norm([
                up[1] * right[2] - up[2] * right[1],
                up[2] * right[0] - up[0] * right[2],
                up[0] * right[1] - up[1] * right[0],
            ]);
        }
        let mut uniform = [0.0f32; 32];
        uniform[..16].copy_from_slice(vp);
        uniform[16..19].copy_from_slice(&right);
        uniform[19] = proj_y;
        uniform[20..23].copy_from_slice(&up);
        uniform[24..27].copy_from_slice(&forward);
        uniform[28..31].copy_from_slice(&view.eye);
        self.queue.write_buffer(
            &self.particle_uniform_buffer,
            0,
            bytemuck::cast_slice(&uniform),
        );

        let mut order: Vec<usize> = (0..scene.particles.len()).collect();
        order.sort_by_key(|&i| {
            let system = &scene.particles[i];
            (system.blend.is_transparent(), system.sorting_order)
        });

        let mut instances: Vec<ParticleInstanceGpu> = Vec::new();
        let mut draws: Vec<ParticleDraw> = Vec::new();
        for index in order {
            let system = &scene.particles[index];
            if !system.play_on_awake || system.render_mode == ParticleRenderMode::None {
                continue;
            }
            let particles = unity_scene::particles::evaluate_particles(system, time, view.eye, cap);
            if particles.is_empty() {
                continue;
            }
            let mode = match system.render_mode {
                ParticleRenderMode::Billboard => 0.0,
                ParticleRenderMode::Stretch => 1.0,
                ParticleRenderMode::HorizontalBillboard => 2.0,
                ParticleRenderMode::VerticalBillboard => 3.0,
                // Mesh mode without a usable mesh falls back to billboards.
                ParticleRenderMode::Mesh
                    if scene
                        .particle_meshes
                        .get(index)
                        .is_some_and(|m| m.is_some()) =>
                {
                    4.0
                }
                _ => 0.0,
            };
            let instance_start = instances.len() as u32;
            instances.extend(particles.iter().map(|particle| ParticleInstanceGpu {
                center: particle.position,
                size: particle.size,
                rotation: particle.rotation,
                color: particle.color,
                velocity: particle.velocity,
                params: [
                    mode,
                    system.velocity_scale,
                    system.length_scale,
                    system.min_particle_size,
                ],
                params2: [
                    system.max_particle_size,
                    system.pivot[0],
                    system.pivot[1],
                    0.0,
                ],
            }));
            draws.push(ParticleDraw {
                instance_start,
                instance_count: particles.len() as u32,
                texture: system.texture.or_else(|| {
                    scene
                        .material_textures
                        .get(system.material)
                        .copied()
                        .flatten()
                }),
                blend: system.blend,
                mesh: (mode == 4.0).then_some(index),
            });
        }
        if instances.is_empty() {
            return Vec::new();
        }
        if instances.len() > self.particle_instance_capacity.get() {
            let new_cap = instances.len().next_power_of_two().max(1024);
            *self.particle_instance_buffer.borrow_mut() =
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("particle instances"),
                    size: (new_cap * std::mem::size_of::<ParticleInstanceGpu>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
            self.particle_instance_capacity.set(new_cap);
        }
        {
            let buffer = self.particle_instance_buffer.borrow();
            self.queue
                .write_buffer(&buffer, 0, bytemuck::cast_slice(&instances));
        }
        draws
    }

    /// The particle pipeline for `(format, blend)`, built on first use and
    /// cached. Blend 0 is alpha, 1 additive, 2 opaque. All depth-test
    /// against the world; only opaque writes depth.
    #[cfg(feature = "world")]
    fn particle_pipeline(&self, format: wgpu::TextureFormat, blend: u8) -> wgpu::RenderPipeline {
        let key = (format, blend);
        if !self.particle_pipelines.borrow().contains_key(&key) {
            let blend_state = match blend {
                // Additive: source alpha over one, as Unity's additive
                // particle shaders blend.
                1 => wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::SrcAlpha,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::One,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                },
                2 => wgpu::BlendState::REPLACE,
                _ => wgpu::BlendState::ALPHA_BLENDING,
            };
            let targets = [Some(wgpu::ColorTargetState {
                format,
                blend: Some(blend_state),
                write_mask: wgpu::ColorWrites::ALL,
            })];
            let attr =
                |format: wgpu::VertexFormat, offset: u64, location: u32| wgpu::VertexAttribute {
                    format,
                    offset,
                    shader_location: location,
                };
            let vertex_attrs = [
                attr(wgpu::VertexFormat::Float32x3, 0, 0),
                attr(wgpu::VertexFormat::Float32x2, 12, 1),
            ];
            let instance_attrs = [
                attr(wgpu::VertexFormat::Float32x3, 0, 2),
                attr(wgpu::VertexFormat::Float32x3, 12, 3),
                attr(wgpu::VertexFormat::Float32x3, 24, 4),
                attr(wgpu::VertexFormat::Float32x4, 36, 5),
                attr(wgpu::VertexFormat::Float32x3, 52, 6),
                attr(wgpu::VertexFormat::Float32x4, 64, 7),
                attr(wgpu::VertexFormat::Float32x4, 80, 8),
            ];
            let vlayout = [
                Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<ParticleVertexGpu>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &vertex_attrs,
                }),
                Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<ParticleInstanceGpu>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &instance_attrs,
                }),
            ];
            let pipeline = self
                .device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(match blend {
                        1 => "particle additive",
                        2 => "particle opaque",
                        _ => "particle alpha",
                    }),
                    layout: Some(&self.particle_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &self.particle_module,
                        entry_point: Some("vs_particle"),
                        compilation_options: Default::default(),
                        buffers: &vlayout,
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &self.particle_module,
                        entry_point: Some("fs_particle"),
                        compilation_options: Default::default(),
                        targets: &targets,
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        // Billboards and particle meshes are visible from
                        // both sides.
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(blend == 2),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                });
            self.particle_pipelines.borrow_mut().insert(key, pipeline);
        }
        self.particle_pipelines.borrow()[&key].clone()
    }

    /// Bake one tree prototype's mesh parts into a billboard impostor
    /// texture: an orthographic front view fitting the prototype bounds,
    /// rendered once at upload through the lite static pipeline with the
    /// scene's key light and fog disabled for the bake. The projection
    /// flips Y so the render target's row order matches the bottom-up
    /// texture convention the foliage quad samples. Returns the view
    /// (kept alive by the caller) and its foliage bind group.
    #[cfg(feature = "world")]
    fn bake_tree_billboard(
        &self,
        parts: &[GpuTerrainTreePart],
        bounds_min: [f32; 3],
        bounds_max: [f32; 3],
        materials: &[GpuMaterial],
        key: &KeyLight,
        mut world: WorldGlobals,
    ) -> Option<(wgpu::TextureView, wgpu::BindGroup)> {
        let width = (bounds_max[0] - bounds_min[0]).max(1e-4);
        let height = (bounds_max[1] - bounds_min[1]).max(1e-4);
        let depth = (bounds_max[2] - bounds_min[2]).max(1e-4);
        let center = [
            (bounds_min[0] + bounds_max[0]) * 0.5,
            (bounds_min[1] + bounds_max[1]) * 0.5,
            (bounds_min[2] + bounds_max[2]) * 0.5,
        ];
        // Fog belongs to the frame the billboard draws in, not the bake.
        world.fog_color = [0.0; 4];
        world.fog_params = [0.0; 4];
        let view_proj = Mat4::orthographic(
            -width * 0.5,
            width * 0.5,
            height * 0.5,
            -height * 0.5,
            -depth * 0.5 - 1.0,
            depth * 0.5 + 1.0,
        );
        self.queue.write_buffer(
            &self.globals_buffer,
            0,
            bytemuck::bytes_of(&Globals {
                view_proj: view_proj.0,
                cam_pos: [0.0, 0.0, depth, 1.0],
                light_dir: [key.dir[0], key.dir[1], key.dir[2], 0.0],
                params: [0.32, if key.enabled { 1.0 } else { 0.0 }, 0.12, 0.0],
                key_color: [key.color[0], key.color[1], key.color[2], 0.0],
                world,
                ..bytemuck::Zeroable::zeroed()
            }),
        );
        let offset = Mat4::from_trs(
            [-center[0], -center[1], -center[2]],
            [0.0, 0.0, 0.0, 1.0],
            [1.0; 3],
        );
        let records: Vec<InstanceRecord> = parts
            .iter()
            .map(|part| {
                instance_record(
                    offset.mul(&part.transform).0,
                    [1.0, 1.0, 0.0, 0.0],
                    NO_SH,
                    1.0,
                )
            })
            .collect();
        self.upload_instances(&records);
        let instance_buf = self.instance_buffer.borrow();

        let size = 256u32;
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tree billboard bake"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OFFSCREEN_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tree billboard bake depth"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_view = depth_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let pipelines = self.pipelines(OFFSCREEN_FORMAT, ShaderMode::Lite, false);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("tree billboard bake"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tree billboard bake"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.globals_group, &[]);
            pass.set_bind_group(2, &self.dummy_bones, &[]);
            pass.set_bind_group(3, &self.dummy_shadow, &[]);
            pass.set_bind_group(4, &self.dummy_lightmap, &[]);
            pass.set_bind_group(5, &self.dummy_probe, &[]);
            pass.set_vertex_buffer(2, instance_buf.slice(..));
            for blend in [false, true] {
                pass.set_pipeline(if blend {
                    &pipelines.static_blend
                } else {
                    &pipelines.static_opaque
                });
                for (part_index, part) in parts.iter().enumerate() {
                    if !part.submeshes.iter().any(|sub| sub.transparent == blend) {
                        continue;
                    }
                    pass.set_vertex_buffer(0, part.vertex.slice(..));
                    pass.set_vertex_buffer(1, part.uv2.slice(..));
                    pass.set_index_buffer(part.index.slice(..), wgpu::IndexFormat::Uint32);
                    for sub in &part.submeshes {
                        if sub.transparent != blend {
                            continue;
                        }
                        let Some(material) = materials.get(sub.material) else {
                            continue;
                        };
                        pass.set_bind_group(1, &material.group, &[]);
                        pass.draw_indexed(
                            sub.index_start..sub.index_start + sub.index_count,
                            0,
                            part_index as u32..part_index as u32 + 1,
                        );
                    }
                }
            }
        }
        self.queue.submit(Some(encoder.finish()));
        let group = self.ui_texture_group(&view);
        Some((view, group))
    }

    /// Build this frame's terrain foliage draws: detail grass filtered
    /// by the quality tier's density fraction, distance scale and count
    /// cap, grouped by prototype (or prototype part for mesh details),
    /// uploaded into the dynamic foliage instance buffer. Evaluation
    /// happened at upload (`unity-scene`); this only filters and packs,
    /// so mirror reflections and the HDR post target get foliage by
    /// calling the same world pass.
    #[cfg(feature = "world")]
    fn build_foliage_draws(
        &self,
        scene: &GpuScene,
        view: &View,
        frustum: &Frustum,
    ) -> Vec<FoliageDraw> {
        if scene.terrains.iter().all(|t| {
            !t.draw_trees
                || (t.detail_instances.is_empty()
                    && (t.tree_billboard_distance <= 0.0 || t.trees.is_empty()))
        }) {
            return Vec::new();
        }
        let tier = self.quality.get();
        // Camera right from the view-projection's first row, as in the
        // particle path; billboards additionally face the eye in the
        // shader, so this is only the degenerate-view fallback.
        let vp = &view.view_projection;
        let right = math::normalize([vp[0], vp[4], vp[8]]);
        let ambient = [
            (scene.ambient[0][0] + scene.ambient[1][0]) * 0.5,
            (scene.ambient[0][1] + scene.ambient[1][1]) * 0.5,
            (scene.ambient[0][2] + scene.ambient[1][2]) * 0.5,
            1.0,
        ];
        let fog = scene.world_fog;
        self.queue.write_buffer(
            &self.foliage_uniform_buffer,
            0,
            bytemuck::bytes_of(&FoliageUniform {
                view_proj: view.view_projection,
                cam_right: [right[0], right[1], right[2], 0.0],
                cam_up: [0.0, 1.0, 0.0, 0.0],
                eye: [view.eye[0], view.eye[1], view.eye[2], 0.0],
                ambient,
                key_dir: [
                    scene.key_light.dir[0],
                    scene.key_light.dir[1],
                    scene.key_light.dir[2],
                    0.0,
                ],
                key_color: [
                    scene.key_light.color[0],
                    scene.key_light.color[1],
                    scene.key_light.color[2],
                    0.0,
                ],
                fog_color: [fog[0], fog[1], fog[2], fog[3]],
                fog_params: [fog[4], fog[5], fog[6], fog[7]],
            }),
        );

        let density = tier.detail_density_scale();
        let mut remaining = tier.max_detail_instances();
        let mut instances: Vec<FoliageInstanceGpu> = Vec::new();
        let mut draws: Vec<FoliageDraw> = Vec::new();
        for (terrain_index, terrain) in scene.terrains.iter().enumerate() {
            if remaining == 0 {
                break;
            }
            if !terrain.draw_trees || terrain.detail_instances.is_empty() {
                continue;
            }
            // Unity's default detail distance is 80 when the terrain
            // authored none; the tier scales whatever distance applies.
            let authored = if terrain.detail_distance > 0.0 {
                terrain.detail_distance
            } else {
                80.0
            };
            let distance = authored * tier.detail_distance_scale();
            // The density fraction is a prefix: instances are sorted by
            // their stable threshold at upload.
            let prefix = terrain
                .detail_instances
                .partition_point(|instance| instance.local.random01 < density);
            let mut groups: Vec<Vec<usize>> = vec![Vec::new(); terrain.detail_prototypes.len()];
            let mut accepted = 0usize;
            for (index, instance) in terrain.detail_instances[..prefix].iter().enumerate() {
                if accepted >= remaining {
                    break;
                }
                if instance.local.prototype >= groups.len() {
                    continue;
                }
                let dist = math::length([
                    instance.center[0] - view.eye[0],
                    instance.center[1] - view.eye[1],
                    instance.center[2] - view.eye[2],
                ]);
                if dist > distance + instance.radius {
                    continue;
                }
                if !frustum.intersects_sphere(BoundingSphere {
                    center: instance.center,
                    radius: instance.radius,
                }) {
                    continue;
                }
                groups[instance.local.prototype].push(index);
                accepted += 1;
            }
            remaining -= accepted;

            let horizontal_scale = terrain.axis_scale[0].max(terrain.axis_scale[2]).max(1e-6);
            let vertical_scale = terrain.axis_scale[1].max(1e-6);
            for (prototype_index, group) in groups.iter().enumerate() {
                if group.is_empty() {
                    continue;
                }
                let prototype = &terrain.detail_prototypes[prototype_index];
                if prototype.is_mesh {
                    for (part_index, part) in prototype.parts.iter().enumerate() {
                        let instance_start = instances.len() as u32;
                        for &index in group {
                            let instance = &terrain.detail_instances[index];
                            let local = &instance.local;
                            let yaw = local.rotation;
                            let placement = Mat4::from_trs(
                                local.position,
                                [0.0, (yaw * 0.5).sin(), 0.0, (yaw * 0.5).cos()],
                                [local.width, local.height, local.width],
                            );
                            let model = terrain.transform.mul(&placement).mul(&part.transform);
                            let mut color = local.color;
                            for k in 0..4 {
                                color[k] *= part.color[k];
                            }
                            instances.push(FoliageInstanceGpu {
                                model: model.0,
                                color,
                                params: [2.0, local.width, local.height, part.cutoff],
                            });
                        }
                        draws.push(FoliageDraw {
                            instance_start,
                            instance_count: group.len() as u32,
                            index_count: part.index_count,
                            texture: part.texture,
                            texture_group: None,
                            geometry: FoliageGeometry::DetailMesh(
                                terrain_index,
                                prototype_index,
                                part_index,
                            ),
                            kind: FoliageKind::Detail,
                            transparent: false,
                        });
                    }
                    continue;
                }
                // Texture detail: render mode 0 billboards, 1 (grass)
                // crosses two quads; a mesh mode with no usable mesh
                // falls back to crossed quads. No texture at all draws
                // the procedural tuft.
                let (mode, index_count, cutoff) = if prototype.texture.is_none() {
                    (3.0, 6, 0.5)
                } else if prototype.render_mode == 0 {
                    (0.0, 6, 0.5)
                } else {
                    (1.0, 12, 0.5)
                };
                let instance_start = instances.len() as u32;
                for &index in group {
                    let instance = &terrain.detail_instances[index];
                    let local = &instance.local;
                    let (model, width, height) = if mode == 1.0 {
                        let yaw = local.rotation;
                        let placement = Mat4::from_trs(
                            local.position,
                            [0.0, (yaw * 0.5).sin(), 0.0, (yaw * 0.5).cos()],
                            [1.0, 1.0, 1.0],
                        );
                        (terrain.transform.mul(&placement), local.width, local.height)
                    } else {
                        (
                            Mat4::from_trs(instance.base, [0.0, 0.0, 0.0, 1.0], [1.0; 3]),
                            local.width * horizontal_scale,
                            local.height * vertical_scale,
                        )
                    };
                    instances.push(FoliageInstanceGpu {
                        model: model.0,
                        color: local.color,
                        params: [mode, width, height, cutoff],
                    });
                }
                draws.push(FoliageDraw {
                    instance_start,
                    instance_count: group.len() as u32,
                    index_count,
                    texture: prototype.texture,
                    texture_group: None,
                    geometry: FoliageGeometry::Quad,
                    kind: FoliageKind::Detail,
                    transparent: false,
                });
            }
        }
        // Far tree billboards: trees past the tier-scaled billboard
        // distance, grouped by prototype and fade state. The mesh plan
        // in `draw_layer_pass` applies the same `tree_billboard_alpha`
        // split, so the two never double-draw a settled tree and both
        // draw through the cross-fade band.
        for terrain in &scene.terrains {
            if !terrain.draw_trees
                || terrain.tree_billboard_distance <= 0.0
                || terrain.trees.is_empty()
            {
                continue;
            }
            let horizontal_scale = terrain.axis_scale[0].max(terrain.axis_scale[2]).max(1e-6);
            let vertical_scale = terrain.axis_scale[1].max(1e-6);
            // (prototype, transparent) -> (tree index, fade alpha)
            let mut groups: Vec<Vec<(usize, f32)>> =
                vec![Vec::new(); terrain.tree_prototype_info.len() * 2];
            for (index, tree) in terrain.trees.iter().enumerate() {
                if tree.prototype >= terrain.tree_prototype_info.len() {
                    continue;
                }
                let (center, radius) = terrain.tree_bounds[index];
                let distance = math::length([
                    center[0] - view.eye[0],
                    center[1] - view.eye[1],
                    center[2] - view.eye[2],
                ]);
                if terrain.tree_distance > 0.0 && distance > terrain.tree_distance + radius {
                    continue;
                }
                let Some(alpha) = tree_billboard_alpha(terrain, distance, tier) else {
                    continue;
                };
                if alpha <= 0.0 {
                    continue;
                }
                if !frustum.intersects_sphere(BoundingSphere { center, radius }) {
                    continue;
                }
                let slot = tree.prototype * 2 + usize::from(alpha < 1.0);
                groups[slot].push((index, alpha));
            }
            for (slot, group) in groups.iter().enumerate() {
                if group.is_empty() {
                    continue;
                }
                let prototype_index = slot / 2;
                let transparent = slot % 2 == 1;
                let info = &terrain.tree_prototype_info[prototype_index];
                let bounds_width = (info.bounds_max[0] - info.bounds_min[0])
                    .max(info.bounds_max[2] - info.bounds_min[2]);
                let bounds_height = info.bounds_max[1] - info.bounds_min[1];
                let has_image = info.billboard_texture.is_some() || info.billboard_group.is_some();
                let (mode, cutoff) = if has_image {
                    (0.0, info.billboard_cutoff.clamp(0.01, 0.99))
                } else {
                    (4.0, 0.5)
                };
                let instance_start = instances.len() as u32;
                for &(index, alpha) in group {
                    let tree = &terrain.trees[index];
                    let local = &terrain.tree_local[index];
                    // The billboard base sits at the prototype bounds'
                    // bottom centre, placed by the tree's own matrix.
                    let base_local = local.transform_point([
                        (info.bounds_min[0] + info.bounds_max[0]) * 0.5,
                        info.bounds_min[1],
                        (info.bounds_min[2] + info.bounds_max[2]) * 0.5,
                    ]);
                    let base = terrain.transform.transform_point(base_local);
                    let width = if bounds_width > 1e-4 {
                        bounds_width * tree.width_scale.abs() * horizontal_scale
                    } else {
                        2.0 * tree.width_scale.abs() * horizontal_scale
                    };
                    let height = if bounds_height > 1e-4 {
                        bounds_height * tree.height_scale.abs() * vertical_scale
                    } else {
                        4.0 * tree.height_scale.abs() * vertical_scale
                    };
                    let mut color = tree.color;
                    for k in 0..4 {
                        color[k] *= info.billboard_color[k];
                    }
                    if !has_image && info.billboard_color == [1.0; 4] {
                        // Procedural silhouette with no material colour
                        // to take: a plain foliage green.
                        color = [color[0] * 0.2, color[1] * 0.45, color[2] * 0.2, color[3]];
                    }
                    color[3] *= alpha;
                    instances.push(FoliageInstanceGpu {
                        model: Mat4::from_trs(base, [0.0, 0.0, 0.0, 1.0], [1.0; 3]).0,
                        color,
                        params: [mode, width, height, cutoff],
                    });
                }
                draws.push(FoliageDraw {
                    instance_start,
                    instance_count: group.len() as u32,
                    index_count: 6,
                    texture: info.billboard_texture,
                    texture_group: info.billboard_group.clone(),
                    geometry: FoliageGeometry::Quad,
                    kind: FoliageKind::TreeBillboard,
                    transparent,
                });
            }
        }
        if instances.is_empty() {
            return Vec::new();
        }
        if instances.len() > self.foliage_instance_capacity.get() {
            let new_cap = instances.len().next_power_of_two().max(1024);
            *self.foliage_instance_buffer.borrow_mut() =
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("foliage instances"),
                    size: (new_cap * std::mem::size_of::<FoliageInstanceGpu>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
            self.foliage_instance_capacity.set(new_cap);
        }
        {
            let buffer = self.foliage_instance_buffer.borrow();
            self.queue
                .write_buffer(&buffer, 0, bytemuck::cast_slice(&instances));
        }
        draws
    }

    /// The foliage pipeline for `(format, transparent)`, built on first
    /// use and cached. The opaque pipeline is alpha-cutout with depth
    /// writes (grass, settled billboards); the transparent one blends
    /// without depth writes for cross-fading tree billboards.
    #[cfg(feature = "world")]
    fn foliage_pipeline(
        &self,
        format: wgpu::TextureFormat,
        transparent: bool,
    ) -> wgpu::RenderPipeline {
        let key = (format, transparent);
        if let Some(pipeline) = self.foliage_pipelines.borrow().get(&key) {
            return pipeline.clone();
        }
        let targets = [Some(wgpu::ColorTargetState {
            format,
            blend: Some(if transparent {
                wgpu::BlendState::ALPHA_BLENDING
            } else {
                wgpu::BlendState::REPLACE
            }),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let attr = |format: wgpu::VertexFormat, offset: u64, location: u32| wgpu::VertexAttribute {
            format,
            offset,
            shader_location: location,
        };
        let vertex_attrs = [
            attr(wgpu::VertexFormat::Float32x3, 0, 0),
            attr(wgpu::VertexFormat::Float32x2, 12, 1),
        ];
        let instance_attrs = [
            attr(wgpu::VertexFormat::Float32x4, 0, 2),
            attr(wgpu::VertexFormat::Float32x4, 16, 3),
            attr(wgpu::VertexFormat::Float32x4, 32, 4),
            attr(wgpu::VertexFormat::Float32x4, 48, 5),
            attr(wgpu::VertexFormat::Float32x4, 64, 6),
            attr(wgpu::VertexFormat::Float32x4, 80, 7),
        ];
        let vlayout = [
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<FoliageVertexGpu>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &vertex_attrs,
            }),
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<FoliageInstanceGpu>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &instance_attrs,
            }),
        ];
        let pipeline = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(if transparent {
                    "foliage blend"
                } else {
                    "foliage opaque"
                }),
                layout: Some(&self.foliage_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &self.foliage_module,
                    entry_point: Some("vs_foliage"),
                    compilation_options: Default::default(),
                    buffers: &vlayout,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.foliage_module,
                    entry_point: Some("fs_foliage"),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    // Foliage cards are visible from both sides.
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(!transparent),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });
        self.foliage_pipelines
            .borrow_mut()
            .insert(key, pipeline.clone());
        pipeline
    }

    /// The terrain surface pipeline for a format, shader mode and splat
    /// pass kind, compiled on first use. The first pass is opaque with
    /// depth writes; later passes add their splat contribution over the
    /// same depth (`LessEqual`, no depth write, additive blending), so the
    /// passes sum to the full blend. Both cull back faces: the heightfield
    /// winding faces up.
    #[cfg(feature = "world")]
    fn terrain_pipeline(
        &self,
        format: wgpu::TextureFormat,
        mode: ShaderMode,
        additive: bool,
        mirrored: bool,
    ) -> wgpu::RenderPipeline {
        if let Some(pipeline) = self
            .terrain_pipelines
            .borrow()
            .get(&(format, mode, additive, mirrored))
        {
            return pipeline.clone();
        }
        let module = match mode {
            ShaderMode::Pbr => &self.terrain_pbr_module,
            ShaderMode::Lite => &self.terrain_lite_module,
        };
        let buffers: Vec<Option<wgpu::VertexBufferLayout>> =
            self.static_buffers.iter().cloned().map(Some).collect();
        let pipeline = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("terrain"),
                layout: Some(&self.terrain_pipeline_layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some(shaders::TERRAIN_VERTEX),
                    buffers: &buffers,
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    // Flipped in the mirror reflection pass, like the
                    // mesh pipelines (see `pipelines`).
                    front_face: if mirrored {
                        wgpu::FrontFace::Cw
                    } else {
                        wgpu::FrontFace::Ccw
                    },
                    cull_mode: Some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(!additive),
                    depth_compare: Some(if additive {
                        wgpu::CompareFunction::LessEqual
                    } else {
                        wgpu::CompareFunction::Less
                    }),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(shaders::TERRAIN_FRAGMENT),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(if additive {
                            wgpu::BlendState {
                                color: wgpu::BlendComponent {
                                    src_factor: wgpu::BlendFactor::One,
                                    dst_factor: wgpu::BlendFactor::One,
                                    operation: wgpu::BlendOperation::Add,
                                },
                                alpha: wgpu::BlendComponent {
                                    src_factor: wgpu::BlendFactor::Zero,
                                    dst_factor: wgpu::BlendFactor::One,
                                    operation: wgpu::BlendOperation::Add,
                                },
                            }
                        } else {
                            wgpu::BlendState::REPLACE
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                multiview_mask: None,
                cache: None,
            });
        self.terrain_pipelines
            .borrow_mut()
            .insert((format, mode, additive, mirrored), pipeline.clone());
        pipeline
    }

    fn ui_texture_group(&self, view: &wgpu::TextureView) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui 2d texture"),
            layout: &self.ui_2d_tex_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.clamp_sampler),
                },
            ],
        })
    }

    /// Recompute the bone palette of every skinned mesh, if the time changed.
    /// Also keeps the real-shader path's streams current: the CPU-skinned
    /// vertex buffer a pre-skinned program reads (in either skinning mode —
    /// that program has no palette of its own, exactly as in Unity, where
    /// the engine skins before the draw) and the palette copy a
    /// shader-skinning program's block is filled from.
    ///
    /// Blend shapes morph the bind-pose stream on the CPU first
    /// (`unity_scene::skin::apply_blend_shapes_into`), and every path skins
    /// the morphed stream: the reproduction GPU vertex shader reads it as
    /// its vertex buffer, the CPU path and the pre-skinned real stream skin
    /// it here, and a shader-skinning real program reads it as its bind
    /// pose. The playing clip's blend-shape curves drive the weights at
    /// `time` (the same single clip that drives the bones); a weight that
    /// actually moves — by curve or by the runtime API — marks the mesh
    /// dirty and forces the morphed stream to be re-evaluated and
    /// re-uploaded, while a curve holding its weight constant costs no
    /// re-upload.
    fn update_bones(&self, scene: &GpuScene, time: f32) {
        let mode = self.skinning_mode.get();
        let mode_changed = self.skinning_applied.get() != Some(mode);
        let real_active = self.real_shaders_active();
        let mut palette = self.palette.borrow_mut();
        let mut flat = self.palette_flat.borrow_mut();
        let mut morph = self.morph_scratch.borrow_mut();
        for mesh in &scene.skinned_meshes {
            // The clip's blend-shape curves at this time, over whatever
            // weights the mesh currently holds.
            let mut blend_weights = mesh.blend_shape_weights.borrow_mut();
            if let Some(clip) = mesh.animations.first() {
                if anim::sample_blend_shapes(clip, time, &mut blend_weights) {
                    mesh.blend_dirty.set(true);
                }
            }
            let morph_dirty = mesh.blend_dirty.get();
            let prev = mesh.time.get();
            let time_changed =
                mode_changed || morph_dirty || prev < 0.0 || (prev - time).abs() > f32::EPSILON;
            // The real path may have been switched on at a time the
            // reproduction streams already reflect; its own stream/palette
            // then still needs this frame's pose. A blend-shape change
            // refreshes the real streams even while the path is off, so
            // switching it on later cannot show a stale morph.
            let real_stale = (real_active || morph_dirty)
                && ((mesh.real_skinned_vertex.is_some()
                    && (morph_dirty
                        || mesh.real_vertex_time.get() < 0.0
                        || (mesh.real_vertex_time.get() - time).abs() > f32::EPSILON))
                    || (mesh.real_bind_vertex.is_some()
                        && mesh.palette.borrow().len() != mesh.bones_data.len()));
            if !time_changed && !real_stale {
                continue;
            }
            let poses: Vec<anim::BonePose> = mesh.animations.first().map_or_else(
                || {
                    mesh.bones_data
                        .iter()
                        .map(|b| anim::BonePose::from_matrix(&Mat4(b.bind_local)))
                        .collect()
                },
                |clip| anim::sample_bones(clip, time, &mesh.bones_data),
            );
            skin::palette_into(&mesh.bones_data, &mesh.bind_poses, &poses, &mut palette);
            if mesh.real_bind_vertex.is_some() {
                mesh.palette.borrow_mut().clone_from(&palette);
            }
            // The morphed bind-pose stream every path skins, computed only
            // when a consumer needs it this frame: a dirty morph (the GPU
            // vertex buffer and the real bind buffer re-upload it), the CPU
            // skinning path, or the pre-skinned real stream.
            let morph_active = !mesh.blend_shapes.is_empty()
                && blend_weights.iter().any(|w| *w != 0.0 && w.is_finite());
            let need_base = morph_dirty
                || mode_changed
                || mode == SkinningMode::Cpu
                || (real_active && mesh.real_skinned_vertex.is_some());
            let base: &[f32] = if (morph_active || morph_dirty) && need_base {
                skin::apply_blend_shapes_into(
                    &mesh.vertex_data,
                    &mesh.blend_shapes,
                    &blend_weights,
                    &mut morph,
                );
                &morph
            } else {
                &mesh.vertex_data
            };
            if morph_dirty {
                if let Some(buffer) = &mesh.real_bind_vertex {
                    self.queue
                        .write_buffer(buffer, 0, bytemuck::cast_slice(base));
                }
            }
            if real_active || morph_dirty {
                if let Some(buffer) = &mesh.real_skinned_vertex {
                    let mut scratch = self.skin_scratch.borrow_mut();
                    skin::skin_cpu_stream_into_with_precision(
                        base,
                        &mesh.skin_indices,
                        &mesh.skin_weights,
                        &palette,
                        self.precision.get(),
                        &mut scratch,
                    );
                    self.queue
                        .write_buffer(buffer, 0, bytemuck::cast_slice(&scratch));
                    drop(scratch);
                    mesh.real_vertex_time.set(time);
                }
            }
            if !time_changed {
                mesh.blend_dirty.set(false);
                continue;
            }
            match mode {
                SkinningMode::Gpu => {
                    if mode_changed || morph_dirty {
                        // Restore the source stream and weights the CPU path
                        // overwrote, morphed by the current blend shapes:
                        // the vertex shader skins this stream.
                        self.queue
                            .write_buffer(&mesh.vertex, 0, bytemuck::cast_slice(base));
                    }
                    if mode_changed {
                        self.queue.write_buffer(
                            &mesh.bone_attrs.1,
                            0,
                            bytemuck::cast_slice(&mesh.skin_weights),
                        );
                    }
                    flat.clear();
                    flat.reserve(palette.len() * 16);
                    for m in palette.iter() {
                        flat.extend_from_slice(m);
                    }
                    if !flat.is_empty() {
                        let bytes = bytemuck::cast_slice(&flat);
                        let size = mesh.bones.buffer.size() as usize;
                        self.queue.write_buffer(
                            &mesh.bones.buffer,
                            0,
                            &bytes[..bytes.len().min(size)],
                        );
                    }
                }
                SkinningMode::Cpu => {
                    // unity-scene evaluates the stream; the shader then sees an identity
                    // palette and one unit weight per vertex, drawing it unchanged.
                    let mut scratch = self.skin_scratch.borrow_mut();
                    skin::skin_cpu_stream_into_with_precision(
                        base,
                        &mesh.skin_indices,
                        &mesh.skin_weights,
                        &palette,
                        self.precision.get(),
                        &mut scratch,
                    );
                    self.queue
                        .write_buffer(&mesh.vertex, 0, bytemuck::cast_slice(&scratch));
                    drop(scratch);
                    if mode_changed {
                        let unit: Vec<f32> = mesh
                            .skin_weights
                            .chunks(4)
                            .flat_map(|_| [1.0, 0.0, 0.0, 0.0])
                            .collect();
                        self.queue
                            .write_buffer(&mesh.bone_attrs.1, 0, bytemuck::cast_slice(&unit));
                        self.queue.write_buffer(
                            &mesh.bones.buffer,
                            0,
                            bytemuck::cast_slice(&IDENTITY),
                        );
                    }
                }
            }
            mesh.time.set(time);
            mesh.blend_dirty.set(false);
        }
        self.skinning_applied.set(Some(mode));
    }

    /// Draw every shadow map of one frame — the key directional light's cascades,
    /// the assigned spot slots and the assigned point slots' six cube faces — one
    /// depth pass per layer, using GPU instancing for static batches. The instance
    /// records are uploaded once and shared by all views; only the light
    /// view-projection and target layer change per pass, so terrain chunks and
    /// tree instances cast into positional maps exactly as into the cascades.
    fn draw_shadows(
        &self,
        scene: &GpuScene,
        cascades: &CascadeSet,
        positional: &PositionalShadowPlan,
        view: &View,
    ) {
        #[cfg(feature = "world")]
        let mut terrain_shadow_plans: Vec<TerrainPlan> = Vec::new();
        let mut batch_ranges: Vec<(u32, u32)> = Vec::with_capacity(scene.static_batches.len());
        let mut skinned_starts: Vec<u32> = Vec::with_capacity(scene.skinned_meshes.len());
        {
            let mut scratch = self.instance_scratch.borrow_mut();
            scratch.clear();
            for batch in &scene.static_batches {
                if batch.layer != RenderLayer::World
                    || !batch.has_opaque
                    || batch.instances.is_empty()
                {
                    batch_ranges.push((0, 0));
                    continue;
                }
                // Only the LODGroup level the camera sees casts a shadow
                // (both levels during a cross-fade; the depth pass has no
                // dither, so a fading level casts in full until it switches).
                let proj_y = vertical_projection_scale(&view.view_projection);
                let lod_settings = self.lod_settings.get();
                let first = scratch.len() as u32;
                let mut count = 0u32;
                for inst in &batch.instances {
                    let visible = match inst.lod {
                        Some(assignment) => {
                            lod_weight(scene, assignment, view, proj_y, &lod_settings)
                                .is_some_and(|w| w > 0.0)
                        }
                        None => true,
                    };
                    if visible {
                        scratch.push(instance_record(inst.model, inst.lightmap_st, NO_SH, 1.0));
                        count += 1;
                    }
                }
                batch_ranges.push((first, count));
            }
            for mesh in &scene.skinned_meshes {
                if mesh.layer != RenderLayer::World {
                    skinned_starts.push(0);
                    continue;
                }
                let first = scratch.len() as u32;
                scratch.push(instance_record(mesh.model, mesh.lightmap_st, NO_SH, 1.0));
                skinned_starts.push(first);
            }

            // Terrain chunks and tree instances cast through the static
            // shadow pipeline (same vertex and instance layout).
            #[cfg(feature = "world")]
            for terrain in &scene.terrains {
                let mut plan = TerrainPlan::default();
                if terrain.draw_heightmap && terrain.casts_shadow {
                    for chunk_index in 0..terrain.chunks.len() {
                        let first = scratch.len() as u32;
                        scratch.push(instance_record(
                            terrain.transform.0,
                            terrain.lightmap_st,
                            NO_SH,
                            1.0,
                        ));
                        plan.chunks.push((chunk_index, 0, first));
                    }
                }
                if terrain.draw_trees && !terrain.trees.is_empty() {
                    for (proto_index, parts) in terrain.tree_prototypes.iter().enumerate() {
                        if parts.is_empty() {
                            continue;
                        }
                        let visible: Vec<usize> = terrain
                            .trees
                            .iter()
                            .enumerate()
                            .filter(|(_, tree)| tree.prototype == proto_index)
                            .filter(|(index, _)| {
                                let (center, radius) = terrain.tree_bounds[*index];
                                terrain.tree_distance <= 0.0
                                    || math::length([
                                        center[0] - view.eye[0],
                                        center[1] - view.eye[1],
                                        center[2] - view.eye[2],
                                    ]) <= terrain.tree_distance + radius
                            })
                            .map(|(index, _)| index)
                            .collect();
                        if visible.is_empty() {
                            continue;
                        }
                        for (part_index, part) in parts.iter().enumerate() {
                            let first = scratch.len() as u32;
                            for &index in &visible {
                                let model = terrain
                                    .transform
                                    .mul(&terrain.tree_local[index])
                                    .mul(&part.transform);
                                scratch.push(instance_record(
                                    model.0,
                                    [1.0, 1.0, 0.0, 0.0],
                                    NO_SH,
                                    1.0,
                                ));
                            }
                            plan.trees
                                .push((proto_index, part_index, first, visible.len() as u32));
                        }
                    }
                }
                terrain_shadow_plans.push(plan);
            }
            self.upload_instances(&scratch);
        }

        let instance_buf = self.instance_buffer.borrow();
        // Every (light view-projection, target layer) pair this frame renders.
        let mut shadow_views: Vec<([f32; 16], &wgpu::TextureView)> = Vec::new();
        for cascade in 0..cascades.count.min(scene.shadow_layer_views.len()) {
            shadow_views.push((
                cascades.matrices[cascade],
                &scene.shadow_layer_views[cascade],
            ));
        }
        for slot in 0..positional
            .spot_count
            .min(scene.spot_shadow_layer_views.len())
        {
            shadow_views.push((
                positional.spot_matrices[slot],
                &scene.spot_shadow_layer_views[slot],
            ));
        }
        for (slot, faces) in positional
            .point_matrices
            .iter()
            .enumerate()
            .take(positional.point_count)
        {
            for (face, matrix) in faces.iter().enumerate() {
                if let Some(layer) = scene.point_shadow_layer_views.get(slot * 6 + face) {
                    shadow_views.push((*matrix, layer));
                }
            }
        }
        for (matrix, layer_view) in shadow_views {
            // Queue order matters: this write lands before the submit below it, and the
            // next view's write after that submit, so each pass sees its own matrix.
            self.queue.write_buffer(
                &self.shadow_globals_buffer,
                0,
                bytemuck::bytes_of(&Globals {
                    view_proj: matrix,
                    cascade_view_proj: cascades.matrices,
                    light_dir: [
                        scene.key_light.dir[0],
                        scene.key_light.dir[1],
                        scene.key_light.dir[2],
                        0.0,
                    ],
                    ..bytemuck::Zeroable::zeroed()
                }),
            );
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("shadow cascade"),
                });
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("shadow cascade"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: layer_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_bind_group(0, &self.shadow_globals_group, &[]);
                // The shadow pass runs the colour vertex shaders, whose layout includes the
                // lightmap group; it binds the disabled dummy and never samples it.
                pass.set_bind_group(3, &self.dummy_shadow, &[]);
                pass.set_bind_group(4, &self.dummy_lightmap, &[]);
                pass.set_bind_group(5, &self.dummy_probe, &[]);

                let mut static_bound = false;
                for (batch_idx, batch) in scene.static_batches.iter().enumerate() {
                    let (first, count) = batch_ranges[batch_idx];
                    if count == 0 {
                        continue;
                    }
                    if !static_bound {
                        pass.set_pipeline(&self.shadow_static);
                        pass.set_vertex_buffer(2, instance_buf.slice(..));
                        pass.set_bind_group(2, &self.dummy_bones, &[]);
                        static_bound = true;
                    }
                    let geo = &scene.geometries[batch.geo_idx];
                    pass.set_vertex_buffer(0, geo.vertex.slice(..));
                    pass.set_vertex_buffer(1, geo.uv2.slice(..));
                    pass.set_index_buffer(geo.index.slice(..), wgpu::IndexFormat::Uint32);
                    for sub in &batch.submeshes {
                        if sub.transparent {
                            continue;
                        }
                        pass.set_bind_group(1, &scene.materials[sub.material].group, &[]);
                        let lod0 = &geo.submesh_lods[sub.submesh_index][0];
                        pass.draw_indexed(lod0.clone(), 0, first..first + count);
                    }
                }

                let mut skinned_bound = false;
                for (mesh_idx, mesh) in scene.skinned_meshes.iter().enumerate() {
                    if mesh.layer != RenderLayer::World
                        || !mesh.submeshes.iter().any(|s| !s.transparent)
                    {
                        continue;
                    }
                    if !skinned_bound {
                        pass.set_pipeline(&self.shadow_skinned);
                        pass.set_vertex_buffer(4, instance_buf.slice(..));
                        skinned_bound = true;
                    }
                    let first = skinned_starts[mesh_idx];
                    pass.set_vertex_buffer(0, mesh.vertex.slice(..));
                    pass.set_vertex_buffer(1, mesh.bone_attrs.0.slice(..));
                    pass.set_vertex_buffer(2, mesh.bone_attrs.1.slice(..));
                    pass.set_vertex_buffer(3, mesh.uv2.slice(..));
                    pass.set_index_buffer(mesh.index.slice(..), wgpu::IndexFormat::Uint32);
                    pass.set_bind_group(2, &mesh.bones.group, &[]);
                    for sub in &mesh.submeshes {
                        if sub.transparent {
                            continue;
                        }
                        pass.set_bind_group(1, &scene.materials[sub.material].group, &[]);
                        pass.draw_indexed(
                            sub.index_start..sub.index_start + sub.index_count,
                            0,
                            first..first + 1,
                        );
                    }
                }

                // Terrain surface chunks (full density) and tree instances.
                #[cfg(feature = "world")]
                {
                    let mut terrain_bound = false;
                    for (terrain, plan) in scene.terrains.iter().zip(&terrain_shadow_plans) {
                        for &(chunk_index, _, first) in &plan.chunks {
                            if !terrain_bound {
                                pass.set_pipeline(&self.shadow_static);
                                pass.set_vertex_buffer(2, instance_buf.slice(..));
                                pass.set_bind_group(2, &self.dummy_bones, &[]);
                                terrain_bound = true;
                            }
                            let chunk = &terrain.chunks[chunk_index];
                            pass.set_vertex_buffer(0, chunk.vertex.slice(..));
                            pass.set_vertex_buffer(1, chunk.uv2.slice(..));
                            pass.set_index_buffer(chunk.index.slice(..), wgpu::IndexFormat::Uint32);
                            pass.set_bind_group(
                                1,
                                &scene.materials[scene.materials.len() - 1].group,
                                &[],
                            );
                            pass.draw_indexed(chunk.lod_ranges[0].clone(), 0, first..first + 1);
                        }
                        for &(proto_index, part_index, first, count) in &plan.trees {
                            let part = &terrain.tree_prototypes[proto_index][part_index];
                            if !part.submeshes.iter().any(|s| !s.transparent) {
                                continue;
                            }
                            if !terrain_bound {
                                pass.set_pipeline(&self.shadow_static);
                                pass.set_vertex_buffer(2, instance_buf.slice(..));
                                pass.set_bind_group(2, &self.dummy_bones, &[]);
                                terrain_bound = true;
                            }
                            pass.set_vertex_buffer(0, part.vertex.slice(..));
                            pass.set_vertex_buffer(1, part.uv2.slice(..));
                            pass.set_index_buffer(part.index.slice(..), wgpu::IndexFormat::Uint32);
                            for sub in &part.submeshes {
                                if sub.transparent {
                                    continue;
                                }
                                pass.set_bind_group(1, &scene.materials[sub.material].group, &[]);
                                pass.draw_indexed(
                                    sub.index_start..sub.index_start + sub.index_count,
                                    0,
                                    first..first + count,
                                );
                            }
                        }
                    }
                }
            }
            self.queue.submit(Some(encoder.finish()));
        }
    }

    fn upload_texture(&self, texture: &unity_render_core::Texture) -> wgpu::TextureView {
        // Precision mip skipping: below Exact, start from a downsampled
        // level so each skipped mip quarters the uploaded memory.
        let skip = self.precision.get().settings().texture_mip_skip;
        let (mut width, mut height) = (texture.width.max(1), texture.height.max(1));
        let mut skipped_data: Vec<u8> = Vec::new();
        if skip > 0 && width.max(height) >= MIP_MIN_SIZE {
            let mut current = texture.data.clone();
            let (mut w, mut h) = (width, height);
            for _ in 0..skip {
                if w <= 1 && h <= 1 {
                    break;
                }
                let mut next = Vec::new();
                downsample_into(&current, w, h, &mut next);
                w = (w / 2).max(1);
                h = (h / 2).max(1);
                current = next;
            }
            width = w;
            height = h;
            skipped_data = current;
        }
        let texture_data: &[u8] = if skipped_data.is_empty() {
            &texture.data
        } else {
            &skipped_data
        };
        let mips = if width.max(height) >= MIP_MIN_SIZE {
            mip_count(width, height)
        } else {
            1
        };
        let gpu = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if texture.srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &gpu,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            texture_data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let mut previous = texture_data.to_vec();
        let mut next: Vec<u8> = Vec::new();
        let (mut w, mut h) = (width, height);
        for level in 1..mips {
            downsample_into(&previous, w, h, &mut next);
            w = (w / 2).max(1);
            h = (h / 2).max(1);
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &gpu,
                    mip_level: level,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &next,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
            std::mem::swap(&mut previous, &mut next);
        }
        gpu.create_view(&wgpu::TextureViewDescriptor::default())
    }

    /// Upload one decoded cubemap as a cube texture with a full mip chain per face, so
    /// the shaders can pick a mip by roughness. Faces upload in Unity's order
    /// (`+X, -X, +Y, -Y, +Z, -Z`), rows as stored, matching the 2D texture path.
    #[cfg(feature = "world")]
    fn upload_cube_texture(
        &self,
        cube: &unity_render_core::world::CubeTexture,
    ) -> wgpu::TextureView {
        let size = cube.size.max(1);
        let mips = cube_mip_count(size);
        let gpu = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("reflection cubemap"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 6,
            },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if cube.srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        for face in 0..6u32 {
            let Some(face_data) = cube.face(face as usize) else {
                continue;
            };
            let mut previous = face_data.to_vec();
            let mut next: Vec<u8> = Vec::new();
            let (mut w, mut h) = (size, size);
            for level in 0..mips {
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &gpu,
                        mip_level: level,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: face,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &previous,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(w * 4),
                        rows_per_image: Some(h),
                    },
                    wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                );
                if level + 1 < mips {
                    downsample_into(&previous, w, h, &mut next);
                    w = (w / 2).max(1);
                    h = (h / 2).max(1);
                    std::mem::swap(&mut previous, &mut next);
                }
            }
        }
        gpu.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::Cube),
            ..Default::default()
        })
    }

    /// A 1x1 fallback texture. Colour fallbacks use sRGB; normal and mask fallbacks use linear.
    pub(crate) fn flat_texture(&self, rgba: [u8; 4], srgb: bool) -> wgpu::TextureView {
        let gpu = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("flat"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &gpu,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        gpu.create_view(&wgpu::TextureViewDescriptor::default())
    }

    fn material_group(
        &self,
        material: &Material,
        textures: &[wgpu::TextureView],
        texture_sizes: &[(u32, u32)],
        white_srgb: &wgpu::TextureView,
        white_linear: &wgpu::TextureView,
        flat_normal: &wgpu::TextureView,
    ) -> GpuMaterial {
        let transparent = material.surface == Surface::Transparent;
        let cutout = material.surface == Surface::Cutout;
        let uniform = MaterialUniform {
            tint: material.color,
            params: [
                if cutout { 1.0 } else { 0.0 },
                material.cutoff,
                material.metallic.clamp(0.0, 1.0),
                material.smoothness.clamp(0.0, 1.0),
            ],
            emission: [
                material.emission_color[0],
                material.emission_color[1],
                material.emission_color[2],
                if transparent { 1.0 } else { 0.0 },
            ],
            flags: [if material.unlit { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
        };
        let buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("material"),
                contents: bytemuck::bytes_of(&uniform),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let pick = |index: Option<usize>, fallback: &wgpu::TextureView| -> wgpu::TextureView {
            match index.and_then(|i| textures.get(i)) {
                Some(view) => view.clone(),
                None => fallback.clone(),
            }
        };
        let base = pick(material.main_texture, white_srgb);
        let normal = pick(material.normal_map, flat_normal);
        let mask = pick(material.mask_map, white_linear);
        let emission = pick(material.emission_map, white_srgb);
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("material"),
            layout: &self.draw_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&base),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&normal),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&mask),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&emission),
                },
            ],
        });
        let (real, route) = self.build_real_material(
            material,
            textures,
            texture_sizes,
            white_srgb,
            white_linear,
            flat_normal,
        );
        GpuMaterial {
            group,
            transparent,
            real,
            route,
        }
    }

    fn bone_group(&self, buffer: &wgpu::Buffer) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bones"),
            layout: &self.bones_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        })
    }
}

fn request_adapter(
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'_>>,
    selector: &crate::GpuDeviceSelector,
) -> Result<wgpu::Adapter> {
    // Enumerate so the selector can name a specific device (dGPU for
    // rendering by default, iGPU only when asked). Surface-compatible
    // adapters only, when a surface is involved.
    let adapters = crate::gpu_devices::enumerate_adapters(instance);
    let usable: Vec<usize> = adapters
        .iter()
        .enumerate()
        .filter(|(_, adapter)| {
            surface
                .map(|surface| adapter.is_surface_supported(surface))
                .unwrap_or(true)
        })
        .map(|(index, _)| index)
        .collect();
    let infos: Vec<_> = usable
        .iter()
        .map(|&index| crate::gpu_devices::adapter_info(index, &adapters[index]))
        .collect();
    let (picked, warning) = crate::gpu_devices::resolve_adapter_index(&infos, selector);
    if let Some(warning) = warning {
        eprintln!("unity-render: warning: {warning}");
    }
    if let Some(index) = picked {
        return Ok(adapters[index].clone());
    }
    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: surface,
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .map_err(|e| anyhow::anyhow!("no usable GPU adapter: {e}"))
}

/// Reusable CPU/GPU runtime state for rendering and hit-testing ScreenSpace uGUI canvases.
struct GpuUguiRuntime {
    atlas: GlyphAtlas,
    atlas_handle: Option<UiTexture>,
    atlas_version: u64,
    draw_list: UiDrawList,
    last_layout: UguiLayout,
}

impl Default for GpuUguiRuntime {
    fn default() -> Self {
        Self {
            atlas: GlyphAtlas::new(),
            atlas_handle: None,
            atlas_version: 0,
            draw_list: UiDrawList::new(),
            last_layout: UguiLayout::default(),
        }
    }
}

/// The six per-light arrays plus the fog record the shader block carries out of one scene.
#[cfg(feature = "world")]
type WorldSnapshot = (
    Vec<[f32; 4]>,
    Vec<[f32; 4]>,
    Vec<[f32; 4]>,
    Vec<[f32; 4]>,
    Vec<[f32; 4]>,
    Vec<[f32; 4]>,
    [f32; 8],
);

/// Pack a scene's lights and fog into the per-light arrays and the eight-float fog record the
/// shader block carries. Pure on purpose: the upload path and the tests share this one function so
/// the packing rules are verified without a GPU adapter. The shadow records carry every
/// spot/point caster's strength, bias, normal bias, radius and near/far planes; the slot
/// component starts at -1 and is assigned per frame by priority. A fully baked light never
/// reaches this packing (see the loop below), so it casts no shadow either.
#[cfg(feature = "world")]
fn pack_world_snapshot(scene: &unity_render_core::model::RenderScene) -> WorldSnapshot {
    let mut pos = Vec::new();
    let mut color = Vec::new();
    let mut cone = Vec::new();
    let mut forward = Vec::new();
    let mut shadow = Vec::new();
    let mut shadow2 = Vec::new();
    let bounds = scene.bounds();
    // The key directional is shaded (and shadowed) through the key-light path, and a
    // fully baked light's direct contribution is already in the lightmaps; neither may
    // enter the extra-light loop or the scene would be lit twice.
    let key = scene.world.key_directional();
    for light in &scene.world.lights {
        if !light.contributes_direct() || key.is_some_and(|k| std::ptr::eq(k, light)) {
            continue;
        }
        if pos.len() >= MAX_LIGHTS {
            eprintln!("unity-render-gpu: dropping lights beyond {MAX_LIGHTS}");
            break;
        }
        let kind_flag = match light.kind {
            unity_render_core::world::LightKind::Spot => 0.0,
            unity_render_core::world::LightKind::Directional => 1.0,
            unity_render_core::world::LightKind::Point => 2.0,
            unity_render_core::world::LightKind::Rectangle => 3.0,
        };
        pos.push([
            light.position[0],
            light.position[1],
            light.position[2],
            kind_flag,
        ]);
        color.push([
            light.color[0] * light.intensity,
            light.color[1] * light.intensity,
            light.color[2] * light.intensity,
            light.range,
        ]);
        cone.push([
            light.spot_angle_deg.to_radians(),
            light.inner_spot_angle_deg.to_radians(),
            0.0,
            0.0,
        ]);
        let f = light.forward();
        forward.push([f[0], f[1], f[2], 0.0]);
        // Only spot and point lights cast through the positional shadow maps;
        // an extra directional or rectangle light records "casts nothing".
        let positional = matches!(
            light.kind,
            unity_render_core::world::LightKind::Spot | unity_render_core::world::LightKind::Point
        );
        let casts = positional && light.casts_shadows();
        // The shadow camera's far plane: the light's range when it has one,
        // else far enough to cover the whole scene from the light.
        let far = if light.range > 0.0 {
            light.range
        } else {
            let (min, max) = bounds;
            let mut far = 1.0f32;
            for x in [min[0], max[0]] {
                for y in [min[1], max[1]] {
                    for z in [min[2], max[2]] {
                        far = far.max(math::length(math::sub([x, y, z], light.position)));
                    }
                }
            }
            far
        }
        .max(0.1);
        let near = light.shadow.near_plane.clamp(0.01, far * 0.5);
        shadow.push([
            -1.0,
            light.shadow.strength.clamp(0.0, 1.0),
            // Unity's bias scaled into depth-buffer units, as for the cascades.
            (light.shadow.bias * 0.024).clamp(0.0, 0.01),
            if !casts {
                -1.0
            } else if light.shadow.shadow_type.is_soft() {
                1.0
            } else {
                0.0
            },
        ]);
        shadow2.push([
            light.shadow.normal_bias.max(0.0),
            light.shadow.radius.max(0.0),
            near,
            far,
        ]);
    }
    let fog = &scene.world.fog;
    let mode = match fog.mode {
        unity_render_core::world::FogMode::None => 0.0,
        unity_render_core::world::FogMode::Linear => 1.0,
        unity_render_core::world::FogMode::Exponential => 2.0,
        unity_render_core::world::FogMode::Exponential2 => 3.0,
    };
    let world_fog = [
        fog.color[0],
        fog.color[1],
        fog.color[2],
        if fog.enabled { 1.0 } else { 0.0 },
        fog.density,
        fog.linear_start,
        fog.linear_end,
        mode,
    ];
    (pos, color, cone, forward, shadow, shadow2, world_fog)
}

/// Builds the shader block from already-packed arrays; shared by upload and the tests.
#[cfg(feature = "world")]
#[allow(clippy::too_many_arguments)]
fn world_block_from_packed(
    pos: &[[f32; 4]],
    color: &[[f32; 4]],
    cone: &[[f32; 4]],
    forward: &[[f32; 4]],
    shadow: &[[f32; 4]],
    shadow2: &[[f32; 4]],
    fog: &[f32; 8],
    max_lights: usize,
) -> WorldGlobals {
    let mut world = WorldGlobals::zeroed();
    // The quality tier caps how many lights one frame may carry, on top of the hard shader limit, so a
    // low-spec machine shades two lights instead of eight without re-uploading anything.
    let count = pos.len().min(MAX_LIGHTS).min(max_lights.max(1));
    world.lights_pos[..count].copy_from_slice(&pos[..count]);
    world.lights_color[..count].copy_from_slice(&color[..count]);
    world.lights_cone[..count].copy_from_slice(&cone[..count]);
    world.lights_forward[..count].copy_from_slice(&forward[..count]);
    world.lights_shadow[..count].copy_from_slice(&shadow[..count]);
    world.lights_shadow2[..count].copy_from_slice(&shadow2[..count]);
    world.count_and_flags[0] = count as f32;
    world.fog_color[..4].copy_from_slice(&fog[..4]);
    world.fog_params.copy_from_slice(&fog[4..8]);
    world
}

/// The `shadow.z` component written into [`Globals`] for one pass.
///
/// Both reproduction shaders early-out on this component (`sample.wgsl` and `sample_lite.wgsl`
/// return an unshadowed factor when it is below 0.5), so a tier without shadows costs nothing beyond
/// one float and needs no shader recompile. The UI layer never samples the shadow map at all.
fn shadow_enabled_flag(is_ui: bool, tier: QualityTier, key: &KeyLight) -> f32 {
    // A mixed key light enables the branch even when it casts no realtime shadow, so
    // lightmapped receivers can still read the baked shadow mask.
    if is_ui || !tier.shadows() || !key.enabled || !(key.shadow.casts || key.shadow.mixed) {
        0.0
    } else {
        1.0
    }
}

/// The key directional light for one scene. Pure, so the selection rules are testable
/// without a GPU adapter.
///
/// - A scene with a contributing directional light uses it (preferring a shadow caster),
///   with its colour, intensity and shadow settings.
/// - A scene whose lights are all baked (or which has lightmaps but no contributing
///   directional) gets no key light: the baked light is already in the lightmaps and the
///   viewer's fallback would double-light it.
/// - A scene with no lights at all (an avatar) gets the viewer's fallback key light.
fn key_light_for(scene: &RenderScene) -> KeyLight {
    #[cfg(feature = "world")]
    {
        if let Some(light) = scene.world.key_directional() {
            return KeyLight {
                dir: light.forward(),
                color: [
                    light.color[0] * light.intensity,
                    light.color[1] * light.intensity,
                    light.color[2] * light.intensity,
                ],
                enabled: true,
                shadow: ShadowSettings {
                    casts: light.casts_shadows(),
                    soft: light.shadow.shadow_type.is_soft(),
                    strength: light.shadow.strength,
                    bias: light.shadow.bias,
                    normal_bias: light.shadow.normal_bias,
                    near_plane: light.shadow.near_plane,
                    requested_resolution: light.shadow.requested_resolution(),
                    radius: light.shadow.radius,
                    angle: light.shadow.angle,
                    mixed: light.bake_mode.is_mixed(),
                },
            };
        }
        if scene.world.has_directional()
            || !scene.world.lights.is_empty()
            || scene.world.has_lightmaps()
        {
            return KeyLight::disabled();
        }
    }
    #[cfg(not(feature = "world"))]
    let _ = scene;
    KeyLight::fallback()
}

/// The shadow texture allocation for one scene at upload: per-cascade resolution and
/// cascade count. The light's requested resolution is honoured under the tier's ceiling;
/// a tier without shadows (or a key light that casts nothing) allocates a token layer and
/// renders no shadow map.
fn shadow_allocation(key: &KeyLight, tier: QualityTier) -> (u32, usize) {
    let cascades = tier.shadow_cascades();
    if !key.shadow.casts || cascades == 0 {
        return (256, 0);
    }
    let ceiling = tier.shadow_resolution();
    let resolution = key
        .shadow
        .requested_resolution
        .unwrap_or(ceiling)
        .min(ceiling)
        .max(64);
    (resolution, cascades.min(MAX_SHADOW_CASCADES))
}

/// The spot/point shadow texture allocation for one scene at upload:
/// `((spot resolution, spot slots), (point resolution, point slots))`. Slots
/// are the tier's cap bounded by how many casters of each kind the scene
/// carries (fully baked lights cast nothing, as everywhere); the resolution
/// is the largest caster request under the tier's ceiling, or the ceiling
/// itself when a caster inherits. A tier without positional shadows (or a
/// scene without casters) allocates a token layer and no slots, like the
/// cascades. Without the `world` feature there are no scene lights at all.
fn positional_shadow_allocation(
    scene: &RenderScene,
    tier: QualityTier,
) -> ((u32, usize), (u32, usize)) {
    #[cfg(feature = "world")]
    {
        use unity_render_core::world::LightKind;
        let allocate = |kind: LightKind, cap: usize, ceiling: u32, max_slots: usize| {
            if cap == 0 || ceiling == 0 {
                return (256, 0);
            }
            let mut casters = 0usize;
            let mut resolution = 0u32;
            for light in &scene.world.lights {
                if light.kind != kind || !light.contributes_direct() || !light.casts_shadows() {
                    continue;
                }
                casters += 1;
                resolution = resolution.max(
                    light
                        .shadow
                        .requested_resolution()
                        .unwrap_or(ceiling)
                        .min(ceiling),
                );
            }
            if casters == 0 {
                return (256, 0);
            }
            (resolution.max(64), casters.min(cap).min(max_slots))
        };
        (
            allocate(
                LightKind::Spot,
                tier.spot_shadow_lights(),
                tier.spot_shadow_resolution(),
                MAX_SPOT_SHADOWS,
            ),
            allocate(
                LightKind::Point,
                tier.point_shadow_lights(),
                tier.point_shadow_resolution(),
                MAX_POINT_SHADOWS,
            ),
        )
    }
    #[cfg(not(feature = "world"))]
    {
        let _ = (scene, tier);
        ((256, 0), (256, 0))
    }
}

/// One frame's positional shadow assignment: which extra lights got a spot
/// or point shadow-map slot, and the light view-projection of every assigned
/// view (one per spot slot, six cube faces per point slot). Pure data,
/// computed from the packed light arrays and the camera so the priority and
/// fitting math is testable without a GPU adapter.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PositionalShadowPlan {
    /// Assigned slot per extra-light index, -1 for none.
    assignments: [i32; MAX_LIGHTS],
    /// Spot light view-projection per slot; entries past `spot_count` unused.
    spot_matrices: [[f32; 16]; MAX_SPOT_SHADOWS],
    spot_count: usize,
    /// Point cube-face view-projections per slot (`+X, -X, +Y, -Y, +Z, -Z`);
    /// entries past `point_count` unused.
    point_matrices: [[[f32; 16]; 6]; MAX_POINT_SHADOWS],
    point_count: usize,
}

impl PositionalShadowPlan {
    fn empty() -> PositionalShadowPlan {
        PositionalShadowPlan {
            assignments: [-1; MAX_LIGHTS],
            spot_matrices: [IDENTITY; MAX_SPOT_SHADOWS],
            spot_count: 0,
            point_matrices: [[IDENTITY; 6]; MAX_POINT_SHADOWS],
            point_count: 0,
        }
    }

    /// Depth passes this plan renders: one per spot slot, six per point slot.
    fn pass_count(&self) -> u32 {
        (self.spot_count + self.point_count * 6) as u32
    }
}

/// The priority of one positional shadow caster for slot assignment: its
/// luminance (colour times intensity, already packed) times shadow strength,
/// discounted by camera distance relative to its range (an unlimited-range
/// light discounts gently with absolute distance). Brighter and nearer
/// casters win slots; the score only orders candidates of one kind.
#[cfg(feature = "world")]
fn positional_shadow_priority(color: [f32; 4], strength: f32, camera_distance: f32) -> f32 {
    let luminance =
        0.2126 * color[0].max(0.0) + 0.7152 * color[1].max(0.0) + 0.0722 * color[2].max(0.0);
    let range = color[3];
    let discount = if range > 0.0 {
        1.0 + (camera_distance / range) * (camera_distance / range)
    } else {
        1.0 + camera_distance * 0.05
    };
    luminance * strength.clamp(0.0, 1.0) / discount
}

/// A spot light's shadow view-projection: a perspective camera at the light
/// looking along its forward axis, with the outer cone angle as the field of
/// view and the packed near/far planes.
#[cfg(feature = "world")]
fn spot_shadow_matrix(
    position: [f32; 3],
    forward: [f32; 3],
    outer_cone_rad: f32,
    near: f32,
    far: f32,
) -> [f32; 16] {
    let forward = math::normalize(forward);
    let forward = if math::length(forward) < 0.5 {
        [0.0, 0.0, 1.0]
    } else {
        forward
    };
    let up_hint = if forward[1].abs() > 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let view = Mat4::look_at(position, math::add(position, forward), up_hint);
    let fov = outer_cone_rad.clamp(0.02, std::f32::consts::PI - 0.02);
    Mat4::perspective(fov, 1.0, near, far).mul(&view).0
}

/// A point light's six cube-face shadow view-projections, in face order
/// `+X, -X, +Y, -Y, +Z, -Z`, each a 90-degree perspective camera at the
/// light. The up hints match the face axes the shaders reconstruct when
/// sampling, so a receiver direction lands on the same texel the shadow
/// pass wrote.
#[cfg(feature = "world")]
fn point_shadow_matrices(position: [f32; 3], near: f32, far: f32) -> [[f32; 16]; 6] {
    let faces: [([f32; 3], [f32; 3]); 6] = [
        ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ([-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ([0.0, 1.0, 0.0], [0.0, 0.0, -1.0]),
        ([0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
    ];
    let proj = Mat4::perspective(std::f32::consts::FRAC_PI_2, 1.0, near, far);
    let mut matrices = [IDENTITY; 6];
    for (face, (dir, up)) in faces.into_iter().enumerate() {
        let view = Mat4::look_at(position, math::add(position, dir), up);
        matrices[face] = proj.mul(&view).0;
    }
    matrices
}

/// Assign this frame's spot/point shadow slots from the packed light arrays:
/// candidates are the extra lights inside the tier's light cap whose shadow
/// record says they cast, ordered per kind by [`positional_shadow_priority`]
/// (ties keep scene order), bounded by the tier's slot cap and the slots
/// allocated at upload. Pure, so the selection rules are testable.
#[cfg(feature = "world")]
fn positional_shadow_plan(
    scene: &GpuScene,
    eye: [f32; 3],
    tier: QualityTier,
) -> PositionalShadowPlan {
    positional_shadow_plan_from(
        &scene.world_lights_pos,
        &scene.world_lights_color,
        &scene.world_lights_cone,
        &scene.world_lights_forward,
        &scene.world_lights_shadow,
        &scene.world_lights_shadow2,
        scene.spot_shadow_slots,
        scene.point_shadow_slots,
        eye,
        tier,
    )
}

/// The pure core of [`positional_shadow_plan`], over the packed light arrays
/// and the allocated slot counts, so assignment is testable without a GPU.
#[cfg(feature = "world")]
#[allow(clippy::too_many_arguments)]
fn positional_shadow_plan_from(
    lights_pos: &[[f32; 4]],
    lights_color: &[[f32; 4]],
    lights_cone: &[[f32; 4]],
    lights_forward: &[[f32; 4]],
    lights_shadow: &[[f32; 4]],
    lights_shadow2: &[[f32; 4]],
    spot_slots: usize,
    point_slots: usize,
    eye: [f32; 3],
    tier: QualityTier,
) -> PositionalShadowPlan {
    let mut plan = PositionalShadowPlan::empty();
    if !tier.shadows() {
        return plan;
    }
    let light_count = lights_pos.len().min(MAX_LIGHTS).min(tier.max_lights());
    // (kind flag, slot cap, allocated slots): spot first, then point.
    for (kind_flag, cap, allocated) in [
        (0.0f32, tier.spot_shadow_lights(), spot_slots),
        (2.0f32, tier.point_shadow_lights(), point_slots),
    ] {
        let slots = cap.min(allocated);
        if slots == 0 {
            continue;
        }
        let mut candidates: Vec<(usize, f32)> = (0..light_count)
            .filter(|&i| lights_pos[i][3] == kind_flag && lights_shadow[i][3] >= 0.0)
            .map(|i| {
                let pos = lights_pos[i];
                let distance = math::length(math::sub([pos[0], pos[1], pos[2]], eye));
                (
                    i,
                    positional_shadow_priority(lights_color[i], lights_shadow[i][1], distance),
                )
            })
            .collect();
        candidates.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });
        for (slot, &(i, _)) in candidates.iter().take(slots).enumerate() {
            plan.assignments[i] = slot as i32;
            let pos = lights_pos[i];
            let position = [pos[0], pos[1], pos[2]];
            let near = lights_shadow2[i][2];
            let far = lights_shadow2[i][3];
            if kind_flag == 0.0 {
                let fwd = lights_forward[i];
                plan.spot_matrices[slot] = spot_shadow_matrix(
                    position,
                    [fwd[0], fwd[1], fwd[2]],
                    lights_cone[i][0],
                    near,
                    far,
                );
                plan.spot_count = plan.spot_count.max(slot + 1);
            } else {
                plan.point_matrices[slot] = point_shadow_matrices(position, near, far);
                plan.point_count = plan.point_count.max(slot + 1);
            }
        }
    }
    plan
}

#[cfg(not(feature = "world"))]
fn positional_shadow_plan(
    _scene: &GpuScene,
    _eye: [f32; 3],
    _tier: QualityTier,
) -> PositionalShadowPlan {
    PositionalShadowPlan::empty()
}

/// Unproject one NDC point through the inverse view-projection, dividing by w.
fn unproject(inv_vp: &Mat4, ndc: [f32; 3]) -> [f32; 3] {
    let m = &inv_vp.0;
    let x = m[0] * ndc[0] + m[4] * ndc[1] + m[8] * ndc[2] + m[12];
    let y = m[1] * ndc[0] + m[5] * ndc[1] + m[9] * ndc[2] + m[13];
    let z = m[2] * ndc[0] + m[6] * ndc[1] + m[10] * ndc[2] + m[14];
    let w = m[3] * ndc[0] + m[7] * ndc[1] + m[11] * ndc[2] + m[15];
    let inv_w = if w.abs() > 1e-12 { 1.0 / w } else { 0.0 };
    [x * inv_w, y * inv_w, z * inv_w]
}

/// Fit the key light's shadow cascades to one view: practical-split (half uniform, half
/// logarithmic) slices of the view frustum between the scene's near and far extents, each
/// fitted with a texel-snapped orthographic box around the slice's bounding sphere. The
/// ortho depth range reaches a scene radius toward the light so casters outside the
/// frustum slice still shadow into it. Pure, so the fitting is testable without a GPU.
fn cascade_set(
    view: &View,
    key: &KeyLight,
    bounds: ([f32; 3], [f32; 3]),
    allocated_cascades: usize,
    resolution: u32,
    tier: QualityTier,
) -> CascadeSet {
    let key = *key;
    let count = tier
        .shadow_cascades()
        .min(allocated_cascades)
        .min(MAX_SHADOW_CASCADES);
    if !key.shadow.casts || count == 0 {
        return CascadeSet::empty();
    }
    let (min, max) = bounds;
    let center = [
        (min[0] + max[0]) * 0.5,
        (min[1] + max[1]) * 0.5,
        (min[2] + max[2]) * 0.5,
    ];
    let scene_radius = (math::length(math::sub(max, min)) * 0.5).max(0.05);
    let dir = math::normalize(key.dir);
    let dir = if math::length(dir) < 0.5 {
        math::normalize(LIGHT_DIR)
    } else {
        dir
    };

    // View frustum corners from the inverse view-projection (NDC z is 0..1 here).
    let inv_vp = Mat4(view.view_projection).inverse();
    let mut near_corners = [[0.0; 3]; 4];
    let mut far_corners = [[0.0; 3]; 4];
    for (i, (x, y)) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .into_iter()
        .enumerate()
    {
        near_corners[i] = unproject(&inv_vp, [x, y, 0.0]);
        far_corners[i] = unproject(&inv_vp, [x, y, 1.0]);
    }
    let average = |corners: &[[f32; 3]; 4]| {
        let mut sum = [0.0; 3];
        for c in corners {
            sum = math::add(sum, *c);
        }
        [sum[0] * 0.25, sum[1] * 0.25, sum[2] * 0.25]
    };
    let near_center = average(&near_corners);
    let far_center = average(&far_corners);
    let forward = math::normalize(math::sub(far_center, near_center));
    let depth_of = |p: [f32; 3]| math::dot(math::sub(p, view.eye), forward);
    let near_depth = depth_of(near_center).max(0.01);
    let far_depth = depth_of(far_center).max(near_depth + 0.01);

    // Only the depth range the scene actually occupies needs cascades; a camera far plane
    // far past the world must not stretch the splits.
    let eye_to_center = depth_of(center);
    let mut shadow_near = near_depth.max(eye_to_center - scene_radius);
    let mut shadow_far = far_depth.min(eye_to_center + scene_radius);
    if shadow_far <= shadow_near + 0.01 {
        shadow_near = near_depth;
        shadow_far = far_depth.min(near_depth + scene_radius * 2.0);
    }

    // Practical split scheme: half uniform, half logarithmic between near and far.
    let mut split_depths = [shadow_far; MAX_SHADOW_CASCADES];
    for i in 1..count {
        let t = i as f32 / count as f32;
        let uniform = shadow_near + (shadow_far - shadow_near) * t;
        let logarithmic = shadow_near * (shadow_far / shadow_near).powf(t);
        split_depths[i - 1] = (uniform + logarithmic) * 0.5;
    }
    split_depths[count - 1] = shadow_far;

    // Light basis, matching Mat4::look_at's axes for an eye looking along `dir`.
    let up_hint = if dir[1].abs() > 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let right = math::normalize(math::cross(up_hint, math::sub([0.0; 3], dir)));
    let up = math::cross(math::sub([0.0; 3], dir), right);

    let resolution = resolution.max(1) as f32;
    let mut set = CascadeSet::empty();
    set.count = count;
    let mut prev_depth = shadow_near;
    for cascade in 0..count {
        let depth = split_depths[cascade];
        let t0 = ((prev_depth - near_depth) / (far_depth - near_depth)).clamp(0.0, 1.0);
        let t1 = ((depth - near_depth) / (far_depth - near_depth)).clamp(0.0, 1.0);
        let mut corners = [[0.0; 3]; 8];
        for i in 0..4 {
            corners[i] = math::lerp3(near_corners[i], far_corners[i], t0);
            corners[i + 4] = math::lerp3(near_corners[i], far_corners[i], t1);
        }
        let mut slice_center = [0.0; 3];
        for c in &corners {
            slice_center = math::add(slice_center, *c);
        }
        slice_center = [
            slice_center[0] / 8.0,
            slice_center[1] / 8.0,
            slice_center[2] / 8.0,
        ];
        let mut radius = 0.05f32;
        for c in &corners {
            radius = radius.max(math::length(math::sub(*c, slice_center)));
        }
        // Snap the box centre to whole shadow texels in light space so the map does not
        // swim as the camera moves, then pad by one texel for the snap shift.
        let texel_world = 2.0 * radius / resolution;
        for axis in [right, up] {
            let along = math::dot(slice_center, axis);
            let snapped = (along / texel_world).round() * texel_world;
            slice_center = math::add(
                slice_center,
                [
                    axis[0] * (snapped - along),
                    axis[1] * (snapped - along),
                    axis[2] * (snapped - along),
                ],
            );
        }
        radius += texel_world;
        let back = radius + scene_radius + key.shadow.near_plane.max(0.0);
        let eye = math::sub(slice_center, [dir[0] * back, dir[1] * back, dir[2] * back]);
        let view_m = Mat4::look_at(eye, slice_center, up_hint);
        let proj = Mat4::orthographic(
            -radius,
            radius,
            -radius,
            radius,
            0.01,
            back + radius + scene_radius,
        );
        set.matrices[cascade] = proj.mul(&view_m).0;
        set.splits[cascade] = depth;
        set.texel_world[cascade] = 2.0 * radius / resolution;
        prev_depth = depth;
    }
    set
}

/// Whether one draw pass samples baked lightmaps at all.
///
/// The reproduction path gates lightmaps by quality tier exactly like shadow sampling
/// ([`QualityTier::lightmaps`]): at Low every draw binds the disabled dummy group and shades
/// from the analytic lights alone, so the lite shader on a low-spec machine pays no lightmap
/// texture fetch. The UI layer never samples a lightmap at any tier.
pub(crate) fn lightmap_sampling_enabled(is_ui: bool, tier: QualityTier) -> bool {
    !is_ui && tier.lightmaps()
}

/// A 1x1 linear texture view of one colour, for fallback bind groups.
/// Assemble a six-sided skybox's face textures into one cubemap: every
/// face resampled (nearest) to the largest face size present, capped at
/// 1024, a missing face filled with the tint. Rows keep the uploaded
/// bottom-up orientation, matching the cubemap path.
#[cfg(feature = "world")]
fn assemble_skybox_cube(
    scene: &RenderScene,
    faces: &[Option<usize>; 6],
    tint: [f32; 4],
) -> unity_render_core::world::CubeTexture {
    let size = faces
        .iter()
        .flatten()
        .filter_map(|i| scene.textures.get(*i))
        .map(|t| t.width.max(t.height))
        .max()
        .unwrap_or(1)
        .clamp(1, 1024);
    let fill = [
        (tint[0].clamp(0.0, 1.0) * 255.0) as u8,
        (tint[1].clamp(0.0, 1.0) * 255.0) as u8,
        (tint[2].clamp(0.0, 1.0) * 255.0) as u8,
        255,
    ];
    let mut data = Vec::with_capacity((size as usize) * (size as usize) * 4 * 6);
    let mut srgb = true;
    for face in faces {
        let texture = face.and_then(|i| scene.textures.get(i));
        match texture {
            Some(texture) if texture.width > 0 && texture.height > 0 => {
                srgb = texture.srgb;
                for y in 0..size {
                    let sy = (y * texture.height / size).min(texture.height - 1);
                    for x in 0..size {
                        let sx = (x * texture.width / size).min(texture.width - 1);
                        let at = ((sy * texture.width + sx) * 4) as usize;
                        match texture.data.get(at..at + 4) {
                            Some(px) => data.extend_from_slice(px),
                            None => data.extend_from_slice(&fill),
                        }
                    }
                }
            }
            _ => {
                for _ in 0..size * size {
                    data.extend_from_slice(&fill);
                }
            }
        }
    }
    unity_render_core::world::CubeTexture {
        size,
        data,
        srgb,
        name: "skybox".into(),
    }
}

fn flat_view(device: &wgpu::Device, queue: &wgpu::Queue, rgba: [u8; 4]) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("flat"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

/// One lightmap-page bind group: the uniform, the colour page, the direction page, the
/// shadow-mask page and the clamp sampler (atlas pages must not wrap into a neighbouring
/// chart).
fn make_lightmap_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    color: &wgpu::TextureView,
    direction: &wgpu::TextureView,
    shadow_mask: &wgpu::TextureView,
    uniform: LightmapUniform,
) -> wgpu::BindGroup {
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("lightmap uniform"),
        contents: bytemuck::bytes_of(&uniform),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("lightmap"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(color),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(direction),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(shadow_mask),
            },
        ],
    })
}

/// A 1x1 cubemap view of one colour, for the disabled probe bind group.
pub(crate) fn flat_cube_view(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    rgba: [u8; 4],
) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("flat cube"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 6,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    for face in 0..6 {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: face,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
    }
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    })
}

/// One reflection-probe bind group: the uniform, the cubemap and the clamp sampler
/// (cube faces must not wrap into a neighbouring face).
fn make_probe_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    cube: &wgpu::TextureView,
    uniform: ProbeUniform,
) -> wgpu::BindGroup {
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("reflection probe uniform"),
        contents: bytemuck::bytes_of(&uniform),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("reflection probe"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(cube),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// Mip levels uploaded for a cubemap face of `size` texels (the full chain, so roughness
/// can reach a fully blurred capture).
#[cfg(feature = "world")]
fn cube_mip_count(size: u32) -> u32 {
    mip_count(size.max(1), size.max(1))
}

/// Whether one draw pass samples reflection / light probes at all.
///
/// The reproduction path gates probes by quality tier exactly like lightmaps
/// ([`QualityTier::probes`]): at Low every draw binds the disabled dummy group and
/// uploads the zero SH record, so the lite shader on a low-spec machine pays no cubemap
/// fetch and no SH polynomial. The UI layer never samples a probe at any tier.
pub(crate) fn probe_sampling_enabled(is_ui: bool, tier: QualityTier) -> bool {
    !is_ui && tier.probes()
}

/// The probe answers for one object at `center`: the reflection probe it samples and the
/// packed light-probe SH it carries. Evaluation lives in `unity-scene`; this only wires
/// the scene data to it. A lightmapped object carries no SH — its baked page is its
/// indirect light, and adding probe irradiance would double-light it.
#[cfg(feature = "world")]
fn probe_for_mesh(
    scene: &RenderScene,
    center: [f32; 3],
    lightmapped: bool,
) -> (Option<usize>, ShRecord) {
    let reflection_probe = unity_scene::probes::select_reflection_probe(
        &scene.world.reflection_probes,
        &scene.world.cubemaps,
        center,
    );
    let sh = if lightmapped {
        NO_SH
    } else {
        unity_scene::probes::sample_light_probes(&scene.world.light_probes, center)
            .map(|coeffs| unity_scene::probes::pack_sh(&coeffs))
            .unwrap_or(NO_SH)
    };
    (reflection_probe, sh)
}

/// Without the `world` feature there is no probe data: every object samples neither.
#[cfg(not(feature = "world"))]
fn probe_for_mesh(
    _scene: &RenderScene,
    _center: [f32; 3],
    _lightmapped: bool,
) -> (Option<usize>, ShRecord) {
    (None, NO_SH)
}

/// The fade weight an authored-LOD member draws with this frame: `Some(1.0)`
/// for the chosen level, a fraction during a cross-fade, and `None` when its
/// level is not chosen or the group is culled. With distance LOD disabled the
/// highest level always shows (the automatic path's "draw everything at
/// LOD 0" rule). Without the `world` feature there are no groups, so a tagged
/// mesh (only constructible by hand) draws at full weight.
#[cfg(feature = "world")]
fn lod_weight(
    scene: &GpuScene,
    assignment: unity_render_core::LodAssignment,
    view: &View,
    proj_y: f32,
    settings: &LodSettings,
) -> Option<f32> {
    if !settings.lod_enabled {
        return (assignment.level == 0).then_some(1.0);
    }
    let group = scene.lod_groups.get(assignment.group)?;
    let weights = unity_scene::components::evaluate_lod(group, view.eye, proj_y);
    let weight = weights.weight_of(assignment.level);
    (weight > 0.0).then_some(weight)
}

#[cfg(not(feature = "world"))]
fn lod_weight(
    _scene: &GpuScene,
    _assignment: unity_render_core::LodAssignment,
    _view: &View,
    _proj_y: f32,
    _settings: &LodSettings,
) -> Option<f32> {
    Some(1.0)
}

/// Decide which reproduction shader one draw pass uses.
///
/// An explicit override wins outright. Otherwise the quality tier sets the baseline — lite at Low
/// and Medium whatever the materials are — and only High may reach PBR, then only when every material
/// this pass draws belongs to [`ShaderFamily::Standard`]. Toon, particle, uGUI, skybox and unlit
/// families stay on the lite shader at every tier, which is what keeps an avatar-heavy scene cheap on
/// a low-spec machine where most materials are not surface shaders.
pub(crate) fn pass_mode_for(
    tier: QualityTier,
    override_mode: Option<ShaderMode>,
    drawn_families: impl IntoIterator<Item = ShaderFamily>,
    has_geometry: bool,
) -> ShaderMode {
    if let Some(mode) = override_mode {
        return mode;
    }
    if tier.default_shader_mode() == ShaderMode::Lite {
        return ShaderMode::Lite;
    }
    let mut pbr_only = true;
    for family in drawn_families {
        if family != ShaderFamily::Standard {
            pbr_only = false;
        }
    }
    if pbr_only && has_geometry {
        ShaderMode::Pbr
    } else {
        ShaderMode::Lite
    }
}

pub(crate) fn world_globals_for(scene: &GpuScene, max_lights: usize) -> WorldGlobals {
    #[cfg(feature = "world")]
    {
        world_block_from_packed(
            &scene.world_lights_pos,
            &scene.world_lights_color,
            &scene.world_lights_cone,
            &scene.world_lights_forward,
            &scene.world_lights_shadow,
            &scene.world_lights_shadow2,
            &scene.world_fog,
            max_lights,
        )
    }
    #[cfg(not(feature = "world"))]
    {
        let _ = (scene, max_lights);
        WorldGlobals::zeroed()
    }
}

pub struct GpuScene {
    pub(crate) geometries: Vec<GpuGeometry>,
    pub(crate) static_batches: Vec<GpuStaticBatch>,
    pub(crate) skinned_meshes: Vec<GpuSkinnedMesh>,
    pub(crate) materials: Vec<GpuMaterial>,
    /// The [`ShaderFamily`] of every material above, in the same order plus one trailing entry for
    /// the default fallback group. The draw path reads this to decide per pass whether the heavy
    /// PBR reproduction shader is allowed at all (see `Renderer::pass_shader_mode`).
    material_families: Vec<ShaderFamily>,
    /// Each material's name (plus the trailing default), for route labels.
    pub(crate) material_names: Vec<String>,
    /// Ambient sky/equator/ground colours times intensity, captured at
    /// upload for the real-shader path's `unity_Ambient*` built-ins.
    pub(crate) ambient: [[f32; 4]; 3],
    /// Each material's main-texture index (plus the trailing default's `None`),
    /// for line/trail ribbon draws.
    #[cfg(feature = "world")]
    material_textures: Vec<Option<usize>>,
    /// Authored LODGroups captured at upload (`world` feature).
    #[cfg(feature = "world")]
    lod_groups: Vec<unity_render_core::world::LodGroup>,
    /// Uploaded terrains (heightmap chunks, splat passes, trees).
    #[cfg(feature = "world")]
    terrains: Vec<GpuTerrain>,
    /// LineRenderers captured at upload.
    #[cfg(feature = "world")]
    lines: Vec<unity_render_core::world::Line>,
    /// TrailRenderers captured at upload (settings; history is runtime state).
    #[cfg(feature = "world")]
    trails: Vec<unity_render_core::world::Trail>,
    /// Caller-supplied trail histories, one per trail, initially empty: a
    /// freshly loaded static scene has no motion history and draws no trails
    /// until [`GpuScene::set_trail_history`] supplies points.
    #[cfg(feature = "world")]
    trail_histories: RefCell<Vec<Vec<unity_render_core::world::TrailPoint>>>,
    /// SpriteRenderers captured at upload.
    #[cfg(feature = "world")]
    sprites: Vec<unity_render_core::world::Sprite>,
    /// ParticleSystems captured at upload (settings; simulated per frame).
    #[cfg(feature = "world")]
    particles: Vec<unity_render_core::world::ParticleSystem>,
    /// Uploaded particle meshes, parallel to `particles` (mesh mode only).
    #[cfg(feature = "world")]
    particle_meshes: Vec<Option<(wgpu::Buffer, wgpu::Buffer, u32)>>,
    /// The particle clock: the last frame time `prepare` was given.
    #[cfg(feature = "world")]
    particle_clock: Cell<f32>,
    /// A pinned particle time, when the caller set one; wins over the clock.
    #[cfg(feature = "world")]
    particle_time_override: Cell<Option<f32>>,
    /// The authored post-processing captured at upload, when the world
    /// carried an effective global volume profile.
    #[cfg(feature = "world")]
    post_process: Option<unity_render_core::world::PostProcess>,
    /// Planar mirrors captured at upload, plus any added at runtime
    /// through [`GpuScene::add_mirror`]. Behind a `RefCell` like the
    /// trail histories: the frame loop holds `&GpuScene`, and a caller
    /// (a world script translating `VRCMirrorReflection`, a game) may
    /// add, move or toggle mirrors between frames.
    #[cfg(feature = "world")]
    mirrors: RefCell<Vec<unity_render_core::world::Mirror>>,
    /// The uploaded skybox background, when the scene carried one.
    #[cfg(feature = "world")]
    skybox: Option<GpuSkybox>,
    /// One bind group per baked lightmap page, in page order; empty without the `world`
    /// feature or when the input carried no lightmaps.
    lightmap_groups: Vec<wgpu::BindGroup>,
    /// One bind group per reflection probe, in probe order; empty without the `world`
    /// feature or when the input carried no probes.
    probe_groups: Vec<wgpu::BindGroup>,
    /// The uploaded cubemap views, kept alive for the probe bind groups.
    _probe_cube_views: Vec<wgpu::TextureView>,
    has_ui_layer: bool,
    ui_scene_groups: Vec<wgpu::BindGroup>,
    ugui: Option<UguiScene>,
    ugui_runtime: RefCell<GpuUguiRuntime>,
    ugui_canvas_count: usize,
    _textures: Vec<wgpu::TextureView>,
    _fallbacks: [wgpu::TextureView; 3],
    /// Sampling view over every shadow cascade layer, kept alive for the bind group.
    _shadow_view: wgpu::TextureView,
    /// One single-layer view per allocated cascade, for the shadow passes.
    shadow_layer_views: Vec<wgpu::TextureView>,
    /// Sampling view over every spot shadow layer, kept alive for the bind group.
    _spot_shadow_view: wgpu::TextureView,
    /// One single-layer view per allocated spot shadow slot.
    spot_shadow_layer_views: Vec<wgpu::TextureView>,
    /// Sampling view over every point shadow face layer, kept alive for the bind group.
    _point_shadow_view: wgpu::TextureView,
    /// One single-layer view per allocated point shadow face (six per slot).
    point_shadow_layer_views: Vec<wgpu::TextureView>,
    pub(crate) shadow_group: wgpu::BindGroup,
    /// Per-cascade shadow resolution in texels, allocated at upload.
    shadow_resolution: u32,
    /// Allocated shadow cascades (0 when the upload tier had no shadows).
    shadow_cascades: usize,
    /// Spot shadow resolution in texels, allocated at upload.
    spot_shadow_resolution: u32,
    /// Allocated spot shadow slots (0 when the upload tier had no shadows or
    /// the scene no spot caster).
    spot_shadow_slots: usize,
    /// Point shadow resolution in texels per cube face, allocated at upload.
    point_shadow_resolution: u32,
    /// Allocated point shadow slots (0 likewise).
    point_shadow_slots: usize,
    /// The key directional light captured at upload.
    pub(crate) key_light: KeyLight,
    /// Scene bounds captured at upload, for fitting the shadow cascades.
    bounds: ([f32; 3], [f32; 3]),
    /// The scene lights and fog captured at upload time; empty when the `world` feature is off or the
    /// input carried none.
    #[cfg(feature = "world")]
    world_lights_pos: Vec<[f32; 4]>,
    #[cfg(feature = "world")]
    world_lights_color: Vec<[f32; 4]>,
    #[cfg(feature = "world")]
    world_lights_cone: Vec<[f32; 4]>,
    #[cfg(feature = "world")]
    world_lights_forward: Vec<[f32; 4]>,
    /// Per-light shadow records (strength/bias/soft flag and normal
    /// bias/radius/near/far), parallel to the other light arrays; the slot
    /// component is assigned per frame.
    #[cfg(feature = "world")]
    world_lights_shadow: Vec<[f32; 4]>,
    #[cfg(feature = "world")]
    world_lights_shadow2: Vec<[f32; 4]>,
    #[cfg(feature = "world")]
    world_fog: [f32; 8],
    _shadow_texture: wgpu::Texture,
    _spot_shadow_texture: wgpu::Texture,
    _point_shadow_texture: wgpu::Texture,
}

impl GpuScene {
    /// How many authored LODGroups this scene carries.
    #[cfg(feature = "world")]
    pub fn lod_group_count(&self) -> usize {
        self.lod_groups.len()
    }

    /// How many LineRenderers this scene carries.
    #[cfg(feature = "world")]
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// How many TrailRenderers this scene carries.
    #[cfg(feature = "world")]
    pub fn trail_count(&self) -> usize {
        self.trails.len()
    }

    /// How many SpriteRenderers this scene carries.
    #[cfg(feature = "world")]
    pub fn sprite_count(&self) -> usize {
        self.sprites.len()
    }

    /// The authored post-processing captured at upload, when the world
    /// carried one. It applies at Medium/High quality; Low ignores it.
    #[cfg(feature = "world")]
    pub fn post_process(&self) -> Option<unity_render_core::world::PostProcess> {
        self.post_process
    }

    /// How many planar mirrors this scene carries (enabled or not).
    #[cfg(feature = "world")]
    pub fn mirror_count(&self) -> usize {
        self.mirrors.borrow().len()
    }

    /// Whether this scene carries a skybox background that draws.
    #[cfg(feature = "world")]
    pub fn has_skybox(&self) -> bool {
        self.skybox.is_some()
    }

    /// A snapshot of the scene's mirrors, in index order.
    #[cfg(feature = "world")]
    pub fn mirrors(&self) -> Vec<unity_render_core::world::Mirror> {
        self.mirrors.borrow().clone()
    }

    /// Add a mirror at runtime, returning its index for the setters
    /// below. This is how a caller that interprets an authored mirror
    /// component (VRChat's `VRCMirrorReflection` in the future
    /// `vrc-render`) supplies the generic plane the renderer reflects
    /// in; mirrors present in the loaded scene model arrive the same
    /// way at upload.
    #[cfg(feature = "world")]
    pub fn add_mirror(&self, mirror: unity_render_core::world::Mirror) -> usize {
        let mut mirrors = self.mirrors.borrow_mut();
        mirrors.push(mirror);
        mirrors.len() - 1
    }

    /// Replace mirror `index` wholesale (move it, resize it, retint
    /// it). Out-of-range indices are ignored so a stale handle cannot
    /// panic the frame loop.
    #[cfg(feature = "world")]
    pub fn set_mirror(&self, index: usize, mirror: unity_render_core::world::Mirror) {
        if let Some(slot) = self.mirrors.borrow_mut().get_mut(index) {
            *slot = mirror;
        }
    }

    /// Enable or disable mirror `index`: disabled draws neither the
    /// surface nor a reflection. Out-of-range indices are ignored.
    #[cfg(feature = "world")]
    pub fn set_mirror_enabled(&self, index: usize, enabled: bool) {
        if let Some(slot) = self.mirrors.borrow_mut().get_mut(index) {
            slot.enabled = enabled;
        }
    }

    /// Remove mirror `index`, shifting later indices down. Returns
    /// whether anything was removed.
    #[cfg(feature = "world")]
    pub fn remove_mirror(&self, index: usize) -> bool {
        let mut mirrors = self.mirrors.borrow_mut();
        if index < mirrors.len() {
            mirrors.remove(index);
            true
        } else {
            false
        }
    }

    /// Remove every mirror from the scene.
    #[cfg(feature = "world")]
    pub fn clear_mirrors(&self) {
        self.mirrors.borrow_mut().clear();
    }

    /// Number of uploaded terrains.
    pub fn terrain_count(&self) -> usize {
        #[cfg(feature = "world")]
        {
            self.terrains.len()
        }
        #[cfg(not(feature = "world"))]
        {
            0
        }
    }

    /// Number of uploaded tree instances across all terrains.
    pub fn tree_instance_count(&self) -> usize {
        #[cfg(feature = "world")]
        {
            self.terrains.iter().map(|t| t.trees.len()).sum()
        }
        #[cfg(not(feature = "world"))]
        {
            0
        }
    }

    /// Number of detail (grass) prototypes across all terrains.
    pub fn detail_prototype_count(&self) -> usize {
        #[cfg(feature = "world")]
        {
            self.terrains.iter().map(|t| t.detail_prototype_count).sum()
        }
        #[cfg(not(feature = "world"))]
        {
            0
        }
    }

    /// Number of evaluated detail (grass) instances across all
    /// terrains, before the quality tier's per-frame thinning.
    pub fn detail_instance_count(&self) -> usize {
        #[cfg(feature = "world")]
        {
            self.terrains.iter().map(|t| t.detail_instances.len()).sum()
        }
        #[cfg(not(feature = "world"))]
        {
            0
        }
    }

    /// Supply the position history of trail `index` for subsequent frames:
    /// points in any order with their age in seconds (0 at the emitter/head).
    /// This is the runtime half of a TrailRenderer — the loaded scene carries
    /// only its settings, so a static world draws no trail until a caller
    /// that moves the emitter feeds it history. Out-of-range indices are
    /// ignored so a stale handle cannot panic the frame loop.
    #[cfg(feature = "world")]
    pub fn set_trail_history(
        &self,
        index: usize,
        points: Vec<unity_render_core::world::TrailPoint>,
    ) {
        if let Some(history) = self.trail_histories.borrow_mut().get_mut(index) {
            *history = points;
        }
    }

    /// How many ParticleSystems this scene carries.
    #[cfg(feature = "world")]
    pub fn particle_system_count(&self) -> usize {
        self.particles.len()
    }

    /// Pin the particle simulation time, or release it back to the frame
    /// clock with `None`. By default particles simulate at the time
    /// `Renderer::prepare` was last given (the animation clock), so a
    /// still render at time `t` shows the particles alive at `t` and a
    /// window advancing time animates them. Pinning is the runtime half
    /// for a caller with its own particle clock — the analogue of
    /// [`Self::set_trail_history`] for trails. The simulation is
    /// deterministic, so the same pinned time always draws the same
    /// particles.
    #[cfg(feature = "world")]
    pub fn set_particle_time(&self, time: Option<f32>) {
        self.particle_time_override.set(time);
    }

    /// The time particles currently simulate at (the pinned time, else the
    /// frame clock).
    #[cfg(feature = "world")]
    pub fn particle_time(&self) -> f32 {
        self.particle_time_override
            .get()
            .unwrap_or_else(|| self.particle_clock.get())
    }

    /// How many baked lightmap pages this scene carries (usable or not).
    pub fn lightmap_page_count(&self) -> usize {
        self.lightmap_groups.len()
    }

    /// How many reflection probes this scene carries (usable or not).
    pub fn reflection_probe_count(&self) -> usize {
        self.probe_groups.len()
    }

    /// Whether this scene contains any 3D world-space UI meshes (`RenderLayer::Ui`).
    pub fn has_ui_layer(&self) -> bool {
        self.has_ui_layer
    }

    /// Whether this scene contains any enabled ScreenSpace uGUI canvases.
    pub fn has_screen_ugui(&self) -> bool {
        self.ugui.is_some()
    }

    /// Total number of uGUI canvases in the uploaded scene (ScreenSpace and WorldSpace).
    pub fn ugui_canvas_count(&self) -> usize {
        self.ugui_canvas_count
    }

    /// The uploaded ScreenSpace [`UguiScene`], if any enabled screen-space canvas is present.
    pub fn ugui(&self) -> Option<&UguiScene> {
        self.ugui.as_ref()
    }

    /// Route a pointer move event at screen pixel `(x, y)` through the most recently laid-out
    /// ScreenSpace uGUI canvases.
    pub fn ugui_pointer_move(
        &self,
        state: &mut UguiInteractionState,
        x: f32,
        y: f32,
    ) -> (bool, Vec<UguiEvent>) {
        let Some(ugui) = self.ugui.as_ref() else {
            return (false, Vec::new());
        };
        let rt = self.ugui_runtime.borrow();
        state.pointer_move(ugui, &rt.last_layout, x, y)
    }

    /// Route a primary pointer button press at screen pixel `(x, y)` through the most recently
    /// laid-out ScreenSpace uGUI canvases.
    pub fn ugui_pointer_down(
        &self,
        state: &mut UguiInteractionState,
        x: f32,
        y: f32,
    ) -> (bool, Vec<UguiEvent>) {
        let Some(ugui) = self.ugui.as_ref() else {
            return (false, Vec::new());
        };
        let rt = self.ugui_runtime.borrow();
        state.pointer_down(ugui, &rt.last_layout, x, y)
    }

    /// Route a primary pointer button release at screen pixel `(x, y)` through the most recently
    /// laid-out ScreenSpace uGUI canvases.
    pub fn ugui_pointer_up(
        &self,
        state: &mut UguiInteractionState,
        x: f32,
        y: f32,
    ) -> (bool, Vec<UguiEvent>) {
        let Some(ugui) = self.ugui.as_ref() else {
            return (false, Vec::new());
        };
        let rt = self.ugui_runtime.borrow();
        state.pointer_up(ugui, &rt.last_layout, x, y)
    }

    /// The bytes every shadow map costs: resolution squared per cascade, spot
    /// slot and point cube face, four bytes a depth texel.
    pub fn shadow_bytes(&self) -> u64 {
        let layer = |resolution: u32, layers: usize| {
            (resolution as u64) * (resolution as u64) * (layers.max(1) as u64) * 4
        };
        layer(self.shadow_resolution, self.shadow_cascades)
            + layer(self.spot_shadow_resolution, self.spot_shadow_slots)
            + layer(self.point_shadow_resolution, self.point_shadow_slots * 6)
    }

    /// Allocated shadow cascades for this scene (0 when uploaded at a tier without
    /// shadows or with a key light that casts nothing).
    pub fn shadow_cascade_count(&self) -> usize {
        self.shadow_cascades
    }

    /// Per-cascade shadow resolution in texels allocated for this scene.
    pub fn shadow_resolution(&self) -> u32 {
        self.shadow_resolution
    }

    /// Allocated spot shadow slots for this scene (0 when uploaded at a tier
    /// without positional shadows or with no spot caster).
    pub fn spot_shadow_count(&self) -> usize {
        self.spot_shadow_slots
    }

    /// Spot shadow resolution in texels allocated for this scene.
    pub fn spot_shadow_resolution(&self) -> u32 {
        self.spot_shadow_resolution
    }

    /// Allocated point shadow slots for this scene (six cube faces each).
    pub fn point_shadow_count(&self) -> usize {
        self.point_shadow_slots
    }

    /// Point shadow resolution in texels per cube face allocated for this scene.
    pub fn point_shadow_resolution(&self) -> u32 {
        self.point_shadow_resolution
    }

    /// Number of unique instanced static batches in this GPU scene.
    pub fn static_batch_count(&self) -> usize {
        self.static_batches.len()
    }

    /// Total static mesh instances across all batches.
    pub fn static_instance_count(&self) -> usize {
        self.static_batches.iter().map(|b| b.instances.len()).sum()
    }

    /// The length of the playing animation, or zero when nothing is
    /// animated: the longest first clip across the skinned meshes
    /// (the composed Animator initial state when the loader built
    /// one). The individual clips behind it do not stretch the loop.
    pub fn animation_length(&self) -> f32 {
        self.skinned_meshes
            .iter()
            .filter_map(|m| m.animations.first())
            .map(|a| a.length)
            .fold(0.0f32, f32::max)
    }

    /// Move one static instance this frame by setting its model matrix and recomputing its world bounds.
    ///
    /// `geometry_id` is the [`RenderMesh::content_geometry_id`] the instance was uploaded under; a game gives each dynamic object its own id so it forms a single-instance batch this can find.
    /// `instance` is the index within that batch (0 for a dedicated object). Out-of-range handles are ignored so a stale index cannot panic the frame loop.
    pub fn set_static_instance_model(&mut self, geometry_id: u64, instance: usize, model: Mat4) {
        let Some(geo_idx) = self
            .geometries
            .iter()
            .position(|g| g.geometry_id == geometry_id)
        else {
            return;
        };
        for batch in &mut self.static_batches {
            if batch.geo_idx != geo_idx {
                continue;
            }
            if let Some(inst) = batch.instances.get_mut(instance) {
                inst.model = model.0;
                inst.world_bounds = self.geometries[geo_idx].local_bounds.transformed(&model);
            }
            break;
        }
    }

    /// Move one skinned mesh root this frame by its ordinal among uploaded skinned meshes, recomputing its world bounds.
    /// The ordinal is the position in upload order; a game with a single animated avatar uses 0. Out-of-range ordinals are ignored.
    pub fn set_skinned_model(&mut self, ordinal: usize, model: Mat4) {
        if let Some(mesh) = self.skinned_meshes.get_mut(ordinal) {
            mesh.model = model.0;
            mesh.world_bounds = mesh.local_bounds.transformed(&model).expanded(2.0);
        }
    }

    /// The blend-shape channel names of one skinned mesh (by its ordinal
    /// among uploaded skinned meshes, as in [`Self::set_skinned_model`]),
    /// in channel order; empty for a mesh without blend shapes or an
    /// out-of-range ordinal.
    pub fn blend_shape_names(&self, ordinal: usize) -> Vec<&str> {
        self.skinned_meshes
            .get(ordinal)
            .map(|mesh| {
                mesh.blend_shapes
                    .iter()
                    .map(|shape| shape.name.as_str())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The current weight of one blend-shape channel (Unity's 0..=100
    /// scale); `None` for an out-of-range mesh or channel.
    pub fn blend_shape_weight(&self, ordinal: usize, index: usize) -> Option<f32> {
        let mesh = self.skinned_meshes.get(ordinal)?;
        if index >= mesh.blend_shapes.len() {
            return None;
        }
        Some(
            mesh.blend_shape_weights
                .borrow()
                .get(index)
                .copied()
                .unwrap_or(0.0),
        )
    }

    /// Set one blend-shape channel's weight at runtime (Unity's 0..=100
    /// scale; values outside extrapolate). The next frame re-evaluates the
    /// mesh in every path — reproduction CPU/GPU skinning and both
    /// real-shader skinning shapes — even at an unchanged animation time.
    /// A channel the playing clip animates is driven by its curve again on
    /// the next frame, as an Animator would overwrite it. Returns `false`
    /// for an out-of-range mesh or channel.
    pub fn set_blend_shape_weight(&mut self, ordinal: usize, index: usize, weight: f32) -> bool {
        let Some(mesh) = self.skinned_meshes.get_mut(ordinal) else {
            return false;
        };
        if index >= mesh.blend_shapes.len() {
            return false;
        }
        let mut weights = mesh.blend_shape_weights.borrow_mut();
        if weights.len() < mesh.blend_shapes.len() {
            weights.resize(mesh.blend_shapes.len(), 0.0);
        }
        if weights[index] != weight {
            weights[index] = weight;
            mesh.blend_dirty.set(true);
        }
        true
    }

    /// [`Self::set_blend_shape_weight`] by channel name; `false` when the
    /// mesh has no channel of that name.
    pub fn set_blend_shape_weight_by_name(
        &mut self,
        ordinal: usize,
        name: &str,
        weight: f32,
    ) -> bool {
        let Some(index) = self.skinned_meshes.get(ordinal).and_then(|mesh| {
            mesh.blend_shapes
                .iter()
                .position(|shape| shape.name == name)
        }) else {
            return false;
        };
        self.set_blend_shape_weight(ordinal, index, weight)
    }
}

pub(crate) struct GpuGeometry {
    pub(crate) vertex: wgpu::Buffer,
    /// The second UV set (lightmap UVs), or zeros for a mesh without one.
    pub(crate) uv2: wgpu::Buffer,
    /// Unit blend indices/weights for a static mesh drawn by a
    /// shader-skinning real program (which then reads an identity
    /// palette); `None` when no such material uses this geometry.
    pub(crate) skin_dummy: Option<(wgpu::Buffer, wgpu::Buffer)>,
    pub(crate) index: wgpu::Buffer,
    /// Per submesh: LOD index ranges `[LOD0, optional LOD1, optional LOD2]`.
    pub(crate) submesh_lods: Vec<Vec<Range<u32>>>,
    max_lods: usize,
    local_bounds: BoundingSphere,
    /// The [`RenderMesh::content_geometry_id`] this geometry was uploaded under, so an application can address instances of it later.
    geometry_id: u64,
}

struct StaticInstance {
    model: [f32; 16],
    world_bounds: BoundingSphere,
    /// Lightmap scale/offset for this instance (`xy` scale, `zw` offset).
    lightmap_st: [f32; 4],
    /// Packed light-probe SH for this instance (`NO_SH` when lightmapped or probe-less).
    sh: ShRecord,
    /// Authored LODGroup assignment, when this instance is a group member.
    lod: Option<unity_render_core::LodAssignment>,
}

pub(crate) struct GpuStaticBatch {
    pub(crate) geo_idx: usize,
    pub(crate) layer: RenderLayer,
    pub(crate) submeshes: Vec<GpuBatchSubmesh>,
    has_opaque: bool,
    has_transparent: bool,
    instances: Vec<StaticInstance>,
    /// The lightmap atlas page every instance in this batch samples, when lightmapped.
    lightmap: Option<usize>,
    /// The reflection probe every instance in this batch samples, when one contains them.
    reflection_probe: Option<usize>,
}

pub(crate) struct GpuBatchSubmesh {
    pub(crate) submesh_index: usize,
    pub(crate) material: usize,
    pub(crate) transparent: bool,
}

pub(crate) struct GpuMaterial {
    pub(crate) group: wgpu::BindGroup,
    pub(crate) transparent: bool,
    /// The converted program, when the material resolved one and it
    /// converted; `None` draws through the reproduction path.
    pub(crate) real: Option<Box<crate::real_draw::RealMaterial>>,
    /// The route decision from upload, for debug labels.
    pub(crate) route: crate::real_shaders::RouteDecision,
}

pub(crate) struct GpuSkinnedMesh {
    pub(crate) vertex: wgpu::Buffer,
    /// The second UV set (lightmap UVs), or zeros for a mesh without one.
    pub(crate) uv2: wgpu::Buffer,
    /// CPU-skinned vertex stream for a pre-skinned real program (the
    /// vertices Unity's engine-side skinning would hand it), kept current
    /// by `update_bones` in either skinning mode. `None` when no such
    /// material uses this mesh.
    pub(crate) real_skinned_vertex: Option<wgpu::Buffer>,
    /// Bind-pose vertex stream for a shader-skinning real program, which
    /// must not see the CPU/GPU-skinned stream in `vertex`. `None` when no
    /// such material uses this mesh.
    pub(crate) real_bind_vertex: Option<wgpu::Buffer>,
    /// Source blend weights for a shader-skinning real program (the
    /// reproduction stream's weights are overwritten with unit weights in
    /// CPU skinning mode).
    pub(crate) real_skin_weights: Option<wgpu::Buffer>,
    /// Blend indices as floats, for a shader-skinning program declaring
    /// `BLENDINDICES` as `float4`.
    pub(crate) real_indices_f32: Option<wgpu::Buffer>,
    /// This frame's bone palette, for a shader-skinning real program's
    /// palette block. Filled by `update_bones` when such a material uses
    /// this mesh; empty otherwise.
    pub(crate) palette: RefCell<Vec<[f32; 16]>>,
    /// Frame time `real_skinned_vertex` was last filled for.
    real_vertex_time: Cell<f32>,
    /// The lightmap atlas page this mesh samples, when lightmapped.
    lightmap: Option<usize>,
    /// Lightmap scale/offset for this mesh (`xy` scale, `zw` offset).
    lightmap_st: [f32; 4],
    /// The reflection probe this mesh samples, when one contains it.
    reflection_probe: Option<usize>,
    /// Packed light-probe SH for this mesh (`NO_SH` when lightmapped or probe-less).
    sh: ShRecord,
    /// Source interleaved vertex stream, kept for the CPU skinning path.
    vertex_data: Vec<f32>,
    /// Source bone indices/weights, kept for the CPU path and for restoring GPU weights.
    skin_indices: Vec<u32>,
    skin_weights: Vec<f32>,
    /// The mesh's blend-shape channels, kept so a weight change can
    /// re-evaluate the morphed stream.
    blend_shapes: Vec<BlendShape>,
    /// Current channel weights, parallel to `blend_shapes`. Interior
    /// mutability because `update_bones` drives the channels the playing
    /// clip animates at the frame time, from a shared scene.
    blend_shape_weights: RefCell<Vec<f32>>,
    /// A weight changed since the uploaded streams were last evaluated
    /// (set at upload when the authored weights already move vertices).
    blend_dirty: Cell<bool>,
    pub(crate) index: wgpu::Buffer,
    pub(crate) bone_attrs: (wgpu::Buffer, wgpu::Buffer),
    layer: RenderLayer,
    pub(crate) submeshes: Vec<GpuSkinnedSubmesh>,
    bones: GpuBones,
    pub(crate) bones_data: Vec<unity_render_core::Bone>,
    bind_poses: Vec<[f32; 16]>,
    animations: Vec<unity_render_core::Animation>,
    model: [f32; 16],
    world_bounds: BoundingSphere,
    /// Untransformed bounding sphere, kept so a moved root can recompute its world bounds.
    local_bounds: BoundingSphere,
    time: Cell<f32>,
    /// Authored LODGroup assignment, when this mesh is a group member.
    lod: Option<unity_render_core::LodAssignment>,
}

pub(crate) struct GpuSkinnedSubmesh {
    pub(crate) index_start: u32,
    pub(crate) index_count: u32,
    pub(crate) material: usize,
    pub(crate) transparent: bool,
}

struct GpuBones {
    buffer: wgpu::Buffer,
    group: wgpu::BindGroup,
}

const IDENTITY: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// Build a sub-frustum [`View`] whose NDC `[-1, 1] x [-1, 1]` maps exactly onto screen UV
/// `[u0, u1] x [v0, v1]` (`v = 0` top, `v = 1` bottom) while keeping depth `z` identical.
#[cfg(feature = "vr")]
fn crop_view_for_uv_rect(view: &View, u0: f32, v0: f32, u1: f32, v1: f32) -> View {
    let x0 = u0 * 2.0 - 1.0;
    let x1 = u1 * 2.0 - 1.0;
    let y0 = 1.0 - v1 * 2.0;
    let y1 = 1.0 - v0 * 2.0;
    let cx = 0.5 * (x0 + x1);
    let cy = 0.5 * (y0 + y1);
    let sx = 2.0 / (x1 - x0).max(1e-6);
    let sy = 2.0 / (y1 - y0).max(1e-6);
    let crop = Mat4([
        sx,
        0.0,
        0.0,
        0.0,
        0.0,
        sy,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        -cx * sx,
        -cy * sy,
        0.0,
        1.0,
    ]);
    View {
        eye: view.eye,
        view_projection: crop.mul(&Mat4(view.view_projection)).0,
        view: view.view,
        projection: crop.mul(&Mat4(view.projection)).0,
    }
}

fn mip_count(width: u32, height: u32) -> u32 {
    let mut n = 1;
    let mut size = width.max(height);
    while size > 1 {
        size /= 2;
        n += 1;
    }
    n
}

fn downsample_into(data: &[u8], width: u32, height: u32, out: &mut Vec<u8>) {
    let (w, h) = (width as usize, height as usize);
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    out.clear();
    out.resize(nw * nh * 4, 0);
    for y in 0..nh {
        for x in 0..nw {
            let (x0, y0) = (x * 2, y * 2);
            let x1 = (x0 + 1).min(w - 1);
            let y1 = (y0 + 1).min(h - 1);
            for c in 0..4 {
                let p = |px: usize, py: usize| {
                    data.get((py * w + px) * 4 + c).copied().unwrap_or(0u8) as u32
                };
                let sum = p(x0, y0) + p(x1, y0) + p(x0, y1) + p(x1, y1);
                out[(y * nw + x) * 4 + c] = (sum / 4) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unity_render_core::primitives::{self, Primitive};

    fn primitive_grid_scene(count: usize, kind: Primitive) -> RenderScene {
        let mut scene = RenderScene {
            name: "grid".into(),
            materials: vec![Material {
                color: [0.8, 0.4, 0.2, 1.0],
                metallic: 0.2,
                smoothness: 0.7,
                cutoff: 0.5,
                ..Default::default()
            }],
            ..Default::default()
        };
        let side = (count as f32).sqrt().ceil() as usize;
        for i in 0..count {
            let gx = (i % side) as f32 * 2.0;
            let gz = (i / side) as f32 * 2.0;
            let m = Mat4::from_trs([gx, 0.0, gz], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);
            scene.meshes.push(primitives::make_mesh(kind, 0, m));
        }
        scene
    }

    /// Authored LODGroup levels select by screen height (only the chosen
    /// level draws, culled below the last threshold), and line/trail/sprite
    /// components draw as ribbons/quads — a trail only once history is fed.
    #[cfg(feature = "world")]
    #[test]
    fn lod_group_and_ribbon_components_draw_by_distance() {
        use unity_render_core::world::{
            Curve, Gradient, Line, LodFadeMode, LodGroup, LodLevel, Sprite, Trail, TrailPoint,
        };
        let Ok(renderer) = Renderer::new() else {
            return; // skip if no GPU adapter on CI
        };
        let mut scene = primitive_grid_scene(2, Primitive::Cube);
        for (i, mesh) in scene.meshes.iter_mut().enumerate() {
            mesh.transform = Mat4::identity();
            mesh.lod = Some(unity_render_core::LodAssignment { group: 0, level: i });
        }
        scene.world.lod_groups.push(LodGroup {
            center: [0.0; 3],
            radius: 1.0,
            levels: vec![
                LodLevel {
                    screen_relative_height: 0.5,
                    fade_transition_width: 0.0,
                },
                LodLevel {
                    screen_relative_height: 0.1,
                    fade_transition_width: 0.0,
                },
            ],
            fade_mode: LodFadeMode::None,
            animate_cross_fading: false,
        });
        scene.world.lines.push(Line {
            positions: vec![[-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
            width_curve: Curve::constant(0.2),
            gradient: Gradient::default(),
            ..Default::default()
        });
        scene.world.trails.push(Trail {
            width_curve: Curve::constant(0.2),
            ..Default::default()
        });
        scene.world.sprites.push(Sprite {
            color: [1.0, 0.0, 0.0, 1.0],
            ..Default::default()
        });
        let gpu = renderer.upload(&scene).unwrap();
        assert_eq!(gpu.lod_group_count(), 1);
        assert_eq!(gpu.line_count(), 1);
        assert_eq!(gpu.trail_count(), 1);
        assert_eq!(gpu.sprite_count(), 1);

        let camera = |distance: f32| Camera {
            target: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            distance,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 500.0,
            ..Default::default()
        };
        // Near: LOD0 only; line + sprite draw, the history-less trail does not.
        renderer.render(&gpu, &camera(3.0), 0.0, 64, 64).unwrap();
        let stats = renderer.last_stats();
        assert_eq!(stats.total_instances, 2);
        assert_eq!(stats.drawn_instances, 1);
        assert_eq!(stats.ribbon_draws, 2);

        // Feeding trail history makes the trail draw too.
        gpu.set_trail_history(
            0,
            vec![
                TrailPoint {
                    position: [0.0, 0.5, 0.0],
                    age: 0.0,
                },
                TrailPoint {
                    position: [-1.0, 0.5, 0.0],
                    age: 0.5,
                },
            ],
        );
        renderer.render(&gpu, &camera(3.0), 0.0, 64, 64).unwrap();
        assert_eq!(renderer.last_stats().ribbon_draws, 3);

        // Farther: the coarser level takes over (still one instance).
        renderer.render(&gpu, &camera(20.0), 0.0, 64, 64).unwrap();
        assert_eq!(renderer.last_stats().drawn_instances, 1);

        // Below the last level's height the group is culled entirely.
        renderer.render(&gpu, &camera(100.0), 0.0, 64, 64).unwrap();
        assert_eq!(renderer.last_stats().drawn_instances, 0);
    }

    /// The world snapshot must survive upload and pack into the shader block the same way.
    #[cfg(feature = "world")]
    #[test]
    fn world_lights_and_fog_reach_the_shader_block() {
        let mut scene = primitive_grid_scene(1, Primitive::Cube);
        scene.world.lights.push(unity_render_core::world::Light {
            kind: unity_render_core::world::LightKind::Point,
            color: [1.0, 0.5, 0.25, 1.0],
            intensity: 2.0,
            range: 12.0,
            spot_angle_deg: 0.0,
            inner_spot_angle_deg: 0.0,
            position: [1.0, 2.0, 3.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            shadow: Default::default(),
            bake_mode: Default::default(),
        });
        scene.world.fog.enabled = true;
        scene.world.fog.mode = unity_render_core::world::FogMode::Linear;
        scene.world.fog.linear_start = 4.0;
        scene.world.fog.linear_end = 40.0;

        // Packing and block-building are pure functions shared with the upload path, so this runs on
        // CI runners that have no GPU adapter at all.
        let (pos, color, cone, forward, shadow, shadow2, fog) = pack_world_snapshot(&scene);
        assert_eq!(pos.len(), 1);
        assert_eq!(pos[0][3], 2.0, "point lights carry kind flag 2");
        assert_eq!(color[0][3], 12.0, "range travels in colour.w");

        let block = world_block_from_packed(
            &pos, &color, &cone, &forward, &shadow, &shadow2, &fog, MAX_LIGHTS,
        );
        assert_eq!(block.count_and_flags[0], 1.0);
        assert_eq!(
            block.fog_color[3], 1.0,
            "fog enabled flag travels in fog_color.w"
        );
        assert_eq!(block.fog_params[1], 4.0);
        assert_eq!(block.fog_params[2], 40.0);
        assert_eq!(block.fog_params[3], 1.0, "linear fog is mode 1");

        // A scene without lights or fog packs an all-zero block, which is what keeps avatar renders
        // byte-identical to the pre-world-lighting shader path.
        let bare = primitive_grid_scene(1, Primitive::Cube);
        let (bpos, bcolor, bcone, bforward, bshadow, bshadow2, bfog) = pack_world_snapshot(&bare);
        let bare_block = world_block_from_packed(
            &bpos, &bcolor, &bcone, &bforward, &bshadow, &bshadow2, &bfog, MAX_LIGHTS,
        );
        assert_eq!(bare_block.count_and_flags[0], 0.0);
        // The default fog colour still travels, but its enabled flag is off so the shader ignores it.
        assert_eq!(bare_block.fog_color[3], 0.0);
        assert_eq!(bare_block.lights_pos[7], [0.0; 4]);
    }

    #[cfg(feature = "world")]
    #[test]
    fn quality_tiers_cap_the_light_block_and_zero_the_unused_slots() {
        use unity_render_core::world::{FogMode, Light, LightKind};

        let mut scene = primitive_grid_scene(1, Primitive::Cube);
        for i in 0..5 {
            scene.world.lights.push(Light {
                kind: if i % 2 == 0 {
                    LightKind::Point
                } else {
                    LightKind::Spot
                },
                color: [1.0, 1.0, 1.0, 1.0],
                intensity: 1.0 + i as f32,
                range: 8.0,
                spot_angle_deg: 30.0,
                inner_spot_angle_deg: 20.0,
                position: [i as f32, 1.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                shadow: Default::default(),
                bake_mode: Default::default(),
            });
        }
        scene.world.fog.mode = FogMode::Linear;

        let (pos, color, cone, forward, shadow, shadow2, fog) = pack_world_snapshot(&scene);
        assert_eq!(
            pos.len(),
            5,
            "the snapshot carries every light the scene has"
        );

        // The tier cap is applied inside the pure packing function, so upload and tests share it.
        for (tier, expected) in [
            (QualityTier::Low, 2usize),
            (QualityTier::Medium, 4),
            (QualityTier::High, MAX_LIGHTS.min(5)),
        ] {
            let block = world_block_from_packed(
                &pos,
                &color,
                &cone,
                &forward,
                &shadow,
                &shadow2,
                &fog,
                tier.max_lights(),
            );
            assert_eq!(
                block.count_and_flags[0] as usize, expected,
                "{tier} carries {expected} lights"
            );
            assert_eq!(
                block.lights_pos[expected], [0.0; 4],
                "{tier} zeroes slot {expected}"
            );
            assert_eq!(block.lights_color[expected], [0.0; 4]);
            assert_eq!(block.lights_cone[expected], [0.0; 4]);
            assert_eq!(block.lights_forward[expected], [0.0; 4]);
        }

        // A tier above the hard shader limit still clamps to MAX_LIGHTS rather than overflowing.
        let over = world_block_from_packed(
            &pos,
            &color,
            &cone,
            &forward,
            &shadow,
            &shadow2,
            &fog,
            MAX_LIGHTS + 3,
        );
        assert_eq!(over.count_and_flags[0] as usize, MAX_LIGHTS.min(5));
    }

    #[test]
    fn shadow_sampling_follows_the_tier_and_never_runs_for_ui() {
        let key = KeyLight::fallback();
        // Low writes the "shadows off" flag instead of recompiling anything.
        assert_eq!(shadow_enabled_flag(false, QualityTier::Low, &key), 0.0);
        assert_eq!(shadow_enabled_flag(false, QualityTier::Medium, &key), 1.0);
        assert_eq!(shadow_enabled_flag(false, QualityTier::High, &key), 1.0);
        // The UI layer is drawn without a shadow map at every tier.
        assert_eq!(shadow_enabled_flag(true, QualityTier::High, &key), 0.0);
        // A key light that casts nothing and is not mixed never enables the branch, and
        // neither does a disabled (fully baked) key light.
        let mut no_shadow = KeyLight::fallback();
        no_shadow.shadow.casts = false;
        assert_eq!(
            shadow_enabled_flag(false, QualityTier::High, &no_shadow),
            0.0
        );
        // A mixed key light enables it for the baked shadow mask alone.
        no_shadow.shadow.mixed = true;
        assert_eq!(
            shadow_enabled_flag(false, QualityTier::High, &no_shadow),
            1.0
        );
        assert_eq!(
            shadow_enabled_flag(false, QualityTier::High, &KeyLight::disabled()),
            0.0
        );
    }

    #[test]
    fn lightmap_sampling_follows_the_tier_and_never_runs_for_ui() {
        // Low binds the disabled dummy group; Medium and High sample the baked pages.
        assert!(!lightmap_sampling_enabled(false, QualityTier::Low));
        assert!(lightmap_sampling_enabled(false, QualityTier::Medium));
        assert!(lightmap_sampling_enabled(false, QualityTier::High));
        assert!(!lightmap_sampling_enabled(true, QualityTier::High));
    }

    #[test]
    fn probe_sampling_follows_the_tier_and_never_runs_for_ui() {
        // Low binds the disabled dummy group and zeroes the SH record; Medium and High
        // sample both probe kinds.
        assert!(!probe_sampling_enabled(false, QualityTier::Low));
        assert!(probe_sampling_enabled(false, QualityTier::Medium));
        assert!(probe_sampling_enabled(false, QualityTier::High));
        assert!(!probe_sampling_enabled(true, QualityTier::High));
    }

    /// A reflection probe's red cubemap reddens a smooth cube at Medium (lite) and High
    /// (PBR), a green light probe greens a dynamic cube, and at Low both probes are
    /// inert: the frame is byte-identical to the probe-less scene.
    #[cfg(feature = "world")]
    #[test]
    fn probes_change_pixels_by_tier_and_are_inert_at_low() {
        use unity_render_core::world::{CubeTexture, LightProbes, ReflectionProbe};
        let Ok(renderer) = Renderer::new() else {
            return; // skip if no GPU adapter on CI
        };
        let scene_with = |reflection: bool, light_probe: bool| {
            let mut scene = primitive_grid_scene(1, Primitive::Cube);
            scene.materials[0].color = [1.0, 1.0, 1.0, 1.0];
            scene.materials[0].metallic = 0.9;
            scene.materials[0].smoothness = 0.9;
            if reflection {
                scene.world.cubemaps.push(CubeTexture {
                    size: 1,
                    data: [255, 0, 0, 255].repeat(6),
                    srgb: false,
                    name: "red".into(),
                });
                scene.world.reflection_probes.push(ReflectionProbe {
                    position: [0.0; 3],
                    box_size: [20.0; 3],
                    box_projection: true,
                    cubemap: Some(0),
                    ..Default::default()
                });
            }
            if light_probe {
                // Constant green irradiance: L0 only, scaled so evaluation returns 1.
                let mut sh = [0.0f32; 27];
                sh[9] = 1.0 / 0.282_095;
                scene.world.light_probes = LightProbes {
                    positions: vec![[0.0; 3]],
                    coefficients: vec![sh],
                    tetrahedra: Vec::new(),
                };
            }
            scene
        };
        let mean = |pixels: &[u8]| {
            let n = (pixels.len() / 4) as u64;
            let mut sum = [0u64; 3];
            for px in pixels.as_chunks::<4>().0 {
                for c in 0..3 {
                    sum[c] += u64::from(px[c]);
                }
            }
            [
                (sum[0] / n) as i32,
                (sum[1] / n) as i32,
                (sum[2] / n) as i32,
            ]
        };
        let render = |scene: &RenderScene, tier: QualityTier, mode: ShaderMode| {
            let gpu = renderer.upload(scene).unwrap();
            let cam = unity_scene::framing::frame_scene(scene);
            renderer.set_quality(tier);
            renderer.set_shader_mode(mode);
            renderer.render(&gpu, &cam, 0.0, 64, 64).unwrap()
        };

        // Reflection probe: red cast at Medium/lite and High/PBR, inert at Low.
        let bare = scene_with(false, false);
        let probed = scene_with(true, false);
        let gpu = renderer.upload(&probed).unwrap();
        assert_eq!(gpu.reflection_probe_count(), 1);
        for (tier, mode) in [
            (QualityTier::Medium, ShaderMode::Lite),
            (QualityTier::High, ShaderMode::Pbr),
        ] {
            let without = mean(&render(&bare, tier, mode));
            let with = mean(&render(&probed, tier, mode));
            assert!(
                with[0] > without[0] + 5 && with[1] < without[1] + 2,
                "{tier} {mode:?} red cubemap should redden the frame:                  without {without:?} with {with:?}"
            );
        }
        let low_bare = render(&bare, QualityTier::Low, ShaderMode::Lite);
        let low_probed = render(&probed, QualityTier::Low, ShaderMode::Lite);
        assert_eq!(
            low_bare, low_probed,
            "at Low the reflection probe must not change a single pixel"
        );

        // Light probe: green indirect on the dynamic cube at Medium, inert at Low.
        let lit = scene_with(false, true);
        let without = mean(&render(&bare, QualityTier::Medium, ShaderMode::Lite));
        let with = mean(&render(&lit, QualityTier::Medium, ShaderMode::Lite));
        assert!(
            with[1] > without[1] + 5,
            "green light probe should green the frame: without {without:?} with {with:?}"
        );
        let low_lit = render(&lit, QualityTier::Low, ShaderMode::Lite);
        assert_eq!(
            low_bare, low_lit,
            "at Low the light probe must not change a single pixel"
        );
    }

    /// A directional light shining down and toward +X, with soft shadows at a capped
    /// resolution so GPU tests stay cheap.
    #[cfg(feature = "world")]
    fn directional_light(
        bake_mode: unity_render_core::world::LightBakeMode,
        shadow_type: unity_render_core::world::ShadowType,
    ) -> unity_render_core::world::Light {
        use unity_render_core::world::{Light, LightKind, LightShadowSettings};
        Light {
            kind: LightKind::Directional,
            color: [1.0, 1.0, 1.0, 1.0],
            intensity: 1.0,
            range: 0.0,
            spot_angle_deg: 0.0,
            inner_spot_angle_deg: 0.0,
            position: [0.0; 3],
            // Rotates Unity forward (+Z) onto normalize([0.5, -1, 0]).
            rotation: [0.6324555, 0.3162278, 0.0, std::f32::consts::FRAC_1_SQRT_2],
            shadow: LightShadowSettings {
                shadow_type,
                custom_resolution: 512,
                ..Default::default()
            },
            bake_mode,
        }
    }

    #[cfg(feature = "world")]
    #[test]
    fn the_key_light_comes_from_the_scene_and_baked_lights_never_double_light() {
        use unity_render_core::world::{LightBakeMode, LightKind, ShadowType};

        // No lights at all (an avatar): the viewer's fallback key light, casting shadows.
        let bare = primitive_grid_scene(1, Primitive::Cube);
        let key = key_light_for(&bare);
        assert!(key.enabled && key.shadow.casts && !key.shadow.mixed);

        // A fully baked sun: no key light and nothing in the extra-light loop, because
        // its direct light is already in the lightmaps.
        let mut scene = primitive_grid_scene(1, Primitive::Cube);
        scene
            .world
            .lights
            .push(directional_light(LightBakeMode::Baked, ShadowType::Soft));
        let key = key_light_for(&scene);
        assert!(!key.enabled && !key.shadow.casts, "baked sun: {key:?}");
        let (pos, ..) = pack_world_snapshot(&scene);
        assert!(pos.is_empty(), "baked light must not re-enter the loop");

        // A realtime shadow-casting sun becomes the key light with its own direction and
        // settings, and leaves the extra-light loop; a point light stays in the loop.
        let mut sun = directional_light(LightBakeMode::Mixed, ShadowType::Soft);
        sun.intensity = 2.0;
        scene.world.lights.push(sun);
        let key = key_light_for(&scene);
        assert!(key.enabled && key.shadow.casts && key.shadow.soft && key.shadow.mixed);
        assert_eq!(key.color, [2.0, 2.0, 2.0]);
        assert!(
            key.dir[0] > 0.4 && key.dir[1] < -0.85,
            "key direction follows the light rotation: {:?}",
            key.dir
        );
        assert_eq!(key.shadow.requested_resolution, Some(512));
        let mut point = directional_light(LightBakeMode::Realtime, ShadowType::None);
        point.kind = LightKind::Point;
        scene.world.lights.push(point);
        let (pos, ..) = pack_world_snapshot(&scene);
        assert_eq!(pos.len(), 1, "only the point light is an extra light");
        assert_eq!(pos[0][3], 2.0);

        // Only point lights: no key light, so no fallback sun is invented for a world.
        let mut scene = primitive_grid_scene(1, Primitive::Cube);
        let mut point = directional_light(LightBakeMode::Realtime, ShadowType::None);
        point.kind = LightKind::Point;
        scene.world.lights.push(point);
        assert!(!key_light_for(&scene).enabled);
    }

    #[test]
    fn shadow_allocation_follows_the_tier_and_the_light_under_its_ceiling() {
        let key = KeyLight::fallback();
        assert_eq!(shadow_allocation(&key, QualityTier::Low), (256, 0));
        assert_eq!(shadow_allocation(&key, QualityTier::Medium), (1024, 2));
        assert_eq!(shadow_allocation(&key, QualityTier::High), (2048, 4));

        // The light may ask for less than the ceiling, never more.
        let mut small = KeyLight::fallback();
        small.shadow.requested_resolution = Some(512);
        assert_eq!(shadow_allocation(&small, QualityTier::High), (512, 4));
        let mut huge = KeyLight::fallback();
        huge.shadow.requested_resolution = Some(4096);
        assert_eq!(shadow_allocation(&huge, QualityTier::Medium), (1024, 2));

        // A key light that casts nothing allocates no cascades at any tier.
        let mut none = KeyLight::fallback();
        none.shadow.casts = false;
        assert_eq!(shadow_allocation(&none, QualityTier::High), (256, 0));
    }

    #[test]
    fn cascades_split_the_view_range_and_grow_coarser_with_distance() {
        let cam = Camera {
            target: [0.0, 0.0, 0.0],
            yaw: 0.0,
            pitch: 0.5,
            distance: 10.0,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 100.0,
            move_speed: 1.0,
        };
        let view = View::mono(&cam, 1.0);
        let bounds = ([-5.0, -1.0, -5.0], [5.0, 3.0, 5.0]);
        let key = KeyLight::fallback();

        // Low renders no cascades; Medium two, High four (when allocated).
        assert_eq!(
            cascade_set(&view, &key, bounds, 4, 1024, QualityTier::Low).count,
            0
        );
        let medium = cascade_set(&view, &key, bounds, 2, 1024, QualityTier::Medium);
        assert_eq!(medium.count, 2);
        let high = cascade_set(&view, &key, bounds, 4, 2048, QualityTier::High);
        assert_eq!(high.count, 4);
        // Raising the tier past the allocation samples only what was allocated.
        assert_eq!(
            cascade_set(&view, &key, bounds, 2, 1024, QualityTier::High).count,
            2
        );

        for set in [medium, high] {
            for i in 1..set.count {
                assert!(
                    set.splits[i] > set.splits[i - 1],
                    "splits increase: {:?}",
                    set.splits
                );
                assert!(
                    set.texel_world[i] > set.texel_world[i - 1],
                    "far cascades are coarser: {:?}",
                    set.texel_world
                );
            }
            // The last split covers the scene but not the camera's whole far plane.
            assert!(set.splits[set.count - 1] < 30.0, "{:?}", set.splits);
            for matrix in &set.matrices[..set.count] {
                assert!(matrix.iter().all(|v| v.is_finite()));
            }
            // The scene centre lands inside the last cascade's clip box.
            let m = Mat4(set.matrices[set.count - 1]);
            let clip = m.transform_point([0.0, 1.0, 0.0]);
            assert!(
                clip[0].abs() <= 1.0 && clip[1].abs() <= 1.0 && (0.0..=1.0).contains(&clip[2]),
                "centre clip {clip:?}"
            );
        }
    }

    #[test]
    fn instance_records_carry_the_lightmap_scale_offset_and_sh() {
        let mut sh = NO_SH;
        sh[6] = [0.1, 0.2, 0.3, 1.0];
        let record = instance_record(IDENTITY, [0.5, 0.25, 0.125, 0.75], sh, 0.25);
        assert_eq!(&record[..16], &IDENTITY[..]);
        assert_eq!(&record[16..20], &[0.5, 0.25, 0.125, 0.75]);
        // The packed SH follows, last record (with the enabled flag) at the tail.
        assert_eq!(&record[20..44], &[0.0; 24]);
        assert_eq!(&record[44..48], &[0.1, 0.2, 0.3, 1.0]);
        // The LOD cross-fade weight rides at the tail.
        assert_eq!(record[48], 0.25);
    }

    #[test]
    fn pass_mode_selection_table_covers_every_tier_and_family() {
        use unity_render_core::model::ShaderFamily;

        // An explicit override wins at every tier and for every family.
        assert_eq!(
            pass_mode_for(QualityTier::Low, Some(ShaderMode::Pbr), [], true),
            ShaderMode::Pbr
        );
        assert_eq!(
            pass_mode_for(
                QualityTier::High,
                Some(ShaderMode::Lite),
                [ShaderFamily::Standard],
                true
            ),
            ShaderMode::Lite
        );

        // Low and Medium are lite whatever the materials are.
        assert_eq!(
            pass_mode_for(QualityTier::Low, None, [ShaderFamily::Standard], true),
            ShaderMode::Lite
        );
        assert_eq!(
            pass_mode_for(QualityTier::Medium, None, [ShaderFamily::Standard], true),
            ShaderMode::Lite
        );

        // High reaches PBR only when everything drawn is a standard surface shader.
        assert_eq!(
            pass_mode_for(
                QualityTier::High,
                None,
                [ShaderFamily::Standard, ShaderFamily::Standard],
                true
            ),
            ShaderMode::Pbr
        );
        for family in [
            ShaderFamily::Toon,
            ShaderFamily::Particle,
            ShaderFamily::UiOrText,
            ShaderFamily::Skybox,
            ShaderFamily::Unlit,
            ShaderFamily::Other,
        ] {
            assert_eq!(
                pass_mode_for(
                    QualityTier::High,
                    None,
                    [ShaderFamily::Standard, family],
                    true
                ),
                ShaderMode::Lite,
                "{family:?} keeps the frame on the lite reproduction shader even at high"
            );
        }

        // No geometry means no reason to spend the heavy path.
        assert_eq!(
            pass_mode_for(QualityTier::High, None, [], false),
            ShaderMode::Lite
        );
    }

    #[test]
    fn instancing_batches_cubes_into_single_draw_call_and_supports_both_shaders() {
        let Ok(renderer) = Renderer::new() else {
            return; // skip if no GPU adapter on CI
        };
        let scene = primitive_grid_scene(64, Primitive::Cube);
        let gpu = renderer.upload(&scene).unwrap();
        assert_eq!(gpu.static_batch_count(), 1);
        assert_eq!(gpu.static_instance_count(), 64);

        let mut cam = unity_scene::framing::frame_scene(&scene);
        cam.distance *= 1.3;
        renderer.set_shader_mode(ShaderMode::Pbr);
        let pbr_pixels = renderer.render(&gpu, &cam, 0.0, 160, 90).unwrap();
        let stats = renderer.last_stats();
        assert_eq!(stats.total_instances, 64);
        assert_eq!(stats.drawn_instances, 64);
        assert_eq!(stats.draw_calls, 1);

        renderer.set_shader_mode(ShaderMode::Lite);
        let lite_pixels = renderer.render(&gpu, &cam, 0.0, 160, 90).unwrap();
        assert_eq!(pbr_pixels.len(), lite_pixels.len());
        // Both shaders must draw non-background pixels and differ visibly in shading.
        assert_ne!(pbr_pixels, lite_pixels);
    }

    /// A lightmapped mesh samples its baked page at Medium and above, shades analytically at
    /// Low (the tier gate), and a mesh assigned a page without UV2 falls back at every tier.
    #[cfg(feature = "world")]
    #[test]
    fn lightmaps_sample_by_tier_and_fall_back_without_uv2() {
        let Ok(renderer) = Renderer::new() else {
            return; // skip if no GPU adapter on CI
        };
        let scene_with = |with_uv2: bool| {
            let mut scene = primitive_grid_scene(1, Primitive::Cube);
            scene.materials[0].color = [1.0, 1.0, 1.0, 1.0];
            // One red baked page: indirect light is pure red wherever it is sampled.
            scene.textures.push(unity_render_core::Texture {
                width: 1,
                height: 1,
                data: vec![255, 0, 0, 255],
                name: "lightmap".into(),
                srgb: false,
            });
            scene
                .world
                .lightmaps
                .push(unity_render_core::world::Lightmap {
                    color_texture: Some(0),
                    ..Default::default()
                });
            let mesh = &mut scene.meshes[0];
            if with_uv2 {
                mesh.uv2 = vec![[0.5, 0.5]; mesh.vertex_count as usize];
            }
            mesh.lightmap = Some(unity_render_core::LightmapAssignment::identity(0));
            scene
        };
        // Mean colour over the frame: the cube need not cover the centre pixel exactly.
        let centre = |pixels: &[u8], _w: usize, _h: usize| {
            let n = (pixels.len() / 4) as u64;
            let mut sum = [0u64; 3];
            for px in pixels.as_chunks::<4>().0 {
                for c in 0..3 {
                    sum[c] += u64::from(px[c]);
                }
            }
            [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]
        };

        let scene = scene_with(true);
        let gpu = renderer.upload(&scene).unwrap();
        assert_eq!(gpu.lightmap_page_count(), 1);
        let cam = unity_scene::framing::frame_scene(&scene);
        renderer.set_quality(QualityTier::Low);
        let low = renderer.render(&gpu, &cam, 0.0, 64, 64).unwrap();
        renderer.set_quality(QualityTier::Medium);
        let medium = renderer.render(&gpu, &cam, 0.0, 64, 64).unwrap();
        let (low_c, medium_c) = (centre(&low, 64, 64), centre(&medium, 64, 64));
        assert!(
            medium_c[0] > low_c[0] && medium_c[1] < low_c[1],
            "baked red page should redden the centre pixel: low {low_c:?} medium {medium_c:?}"
        );

        // Assigned a page but no second UV set: ordinary lighting even at Medium, so the
        // centre pixel matches the Low render of the lightmapped scene's analytic shading
        // in hue (no red cast).
        let bare = scene_with(false);
        let gpu = renderer.upload(&bare).unwrap();
        let cam = unity_scene::framing::frame_scene(&bare);
        renderer.set_quality(QualityTier::Medium);
        let fallback = renderer.render(&gpu, &cam, 0.0, 64, 64).unwrap();
        let fallback_c = centre(&fallback, 64, 64);
        assert!(
            fallback_c[1] >= medium_c[1],
            "without UV2 there is no baked red cast: fallback {fallback_c:?} medium {medium_c:?}"
        );
    }

    /// Mean luminance of a frame, for comparing shadowed and unshadowed renders of the
    /// same scene without depending on exact pixel positions.
    #[cfg(feature = "world")]
    fn mean_luminance(pixels: &[u8]) -> f32 {
        let n = (pixels.len() / 4).max(1) as f32;
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|px| (px[0] as f32 + px[1] as f32 + px[2] as f32) / 3.0)
            .sum::<f32>()
            / n
    }

    /// A white ground plane with a cube standing on it, lit by one directional light
    /// shining down and toward +X so the cube throws a shadow across the plane.
    #[cfg(feature = "world")]
    fn shadow_scene(
        bake_mode: unity_render_core::world::LightBakeMode,
        shadow_type: unity_render_core::world::ShadowType,
    ) -> RenderScene {
        let mut scene = RenderScene {
            name: "shadow".into(),
            materials: vec![Material {
                color: [1.0, 1.0, 1.0, 1.0],
                smoothness: 0.5,
                cutoff: 0.5,
                ..Default::default()
            }],
            ..Default::default()
        };
        scene.meshes.push(primitives::make_mesh(
            Primitive::Plane,
            0,
            Mat4::from_trs([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [0.4, 1.0, 0.4]),
        ));
        scene.meshes.push(primitives::make_mesh(
            Primitive::Cube,
            0,
            Mat4::from_trs([0.0, 0.8, 0.0], [0.0, 0.0, 0.0, 1.0], [1.6, 1.6, 1.6]),
        ));
        // Dim enough that lit ground does not saturate to white, which would hide the
        // shadow's darkening in the frame mean.
        let mut sun = directional_light(bake_mode, shadow_type);
        sun.intensity = 0.6;
        scene.world.lights.push(sun);
        scene
    }

    #[cfg(feature = "world")]
    fn shadow_camera() -> Camera {
        Camera {
            target: [0.3, 0.0, 0.0],
            yaw: 0.0,
            pitch: 1.0,
            distance: 7.0,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 50.0,
            move_speed: 1.0,
        }
    }

    /// The cascaded shadow map darkens the ground in both shaders, Low renders without
    /// it, and a fully baked sun adds no analytic direct light on top of the lightmaps.
    #[cfg(feature = "world")]
    #[test]
    fn directional_shadow_darkens_the_ground_in_both_shaders() {
        use unity_render_core::world::{LightBakeMode, ShadowType};
        let Ok(renderer) = Renderer::new() else {
            return; // skip if no GPU adapter on CI
        };
        let cam = shadow_camera();

        // Medium + lite: two cascades at the light's capped 512-texel resolution.
        renderer.set_quality(QualityTier::Medium);
        renderer.clear_shader_override();
        let shadowed = renderer
            .upload(&shadow_scene(LightBakeMode::Realtime, ShadowType::Soft))
            .unwrap();
        assert_eq!(shadowed.shadow_cascade_count(), 2);
        assert_eq!(shadowed.shadow_resolution(), 512);
        let medium = mean_luminance(&renderer.render(&shadowed, &cam, 0.0, 128, 128).unwrap());

        let unshadowed = renderer
            .upload(&shadow_scene(LightBakeMode::Realtime, ShadowType::None))
            .unwrap();
        assert_eq!(unshadowed.shadow_cascade_count(), 0);
        let no_shadow = mean_luminance(&renderer.render(&unshadowed, &cam, 0.0, 128, 128).unwrap());
        assert!(
            medium < no_shadow - 2.0,
            "lite shadow should darken the frame: shadowed {medium} unshadowed {no_shadow}"
        );

        // Low: no shadow sampling, so the same upload renders unshadowed.
        renderer.set_quality(QualityTier::Low);
        let low = mean_luminance(&renderer.render(&shadowed, &cam, 0.0, 128, 128).unwrap());
        assert!(
            low > medium + 2.0,
            "low tier should not sample the shadow map: low {low} medium {medium}"
        );

        // High + PBR: four cascades, same darkening through the PBR shader.
        renderer.set_quality(QualityTier::High);
        renderer.set_shader_mode(ShaderMode::Pbr);
        let shadowed = renderer
            .upload(&shadow_scene(LightBakeMode::Realtime, ShadowType::Soft))
            .unwrap();
        assert_eq!(shadowed.shadow_cascade_count(), 4);
        let pbr_shadow = mean_luminance(&renderer.render(&shadowed, &cam, 0.0, 128, 128).unwrap());
        let unshadowed = renderer
            .upload(&shadow_scene(LightBakeMode::Realtime, ShadowType::None))
            .unwrap();
        let pbr_no_shadow =
            mean_luminance(&renderer.render(&unshadowed, &cam, 0.0, 128, 128).unwrap());
        // The PBR direct diffuse term is divided by pi, so the same shadow darkens the
        // frame mean by less than in the lite shader; half a level is still a clear,
        // deterministic difference on a real adapter.
        assert!(
            pbr_shadow < pbr_no_shadow - 0.5,
            "pbr shadow should darken the frame: shadowed {pbr_shadow} unshadowed {pbr_no_shadow}"
        );

        // A fully baked sun contributes no analytic direct light: only the ambient term
        // remains, far darker than the realtime sun's unshadowed render.
        renderer.set_quality(QualityTier::Medium);
        renderer.clear_shader_override();
        let baked = renderer
            .upload(&shadow_scene(LightBakeMode::Baked, ShadowType::Soft))
            .unwrap();
        assert_eq!(baked.shadow_cascade_count(), 0);
        let baked_mean = mean_luminance(&renderer.render(&baked, &cam, 0.0, 128, 128).unwrap());
        assert!(
            baked_mean < no_shadow - 10.0,
            "baked sun must not double-light: baked {baked_mean} realtime {no_shadow}"
        );
    }

    /// Positional shadow allocation follows the tier caps and ceilings, a
    /// caster may ask for less resolution than the ceiling, and a fully baked
    /// spot/point light allocates (and casts) nothing.
    #[cfg(feature = "world")]
    #[test]
    fn positional_shadow_allocation_follows_the_tier_and_skips_baked_lights() {
        use unity_render_core::world::{LightBakeMode, LightKind, ShadowType};
        let mut scene = primitive_grid_scene(1, Primitive::Cube);
        for kind in [
            LightKind::Spot,
            LightKind::Spot,
            LightKind::Spot,
            LightKind::Point,
            LightKind::Point,
        ] {
            let mut light = directional_light(LightBakeMode::Realtime, ShadowType::Soft);
            light.kind = kind;
            light.shadow.custom_resolution = -1;
            scene.world.lights.push(light);
        }
        // Low allocates nothing; Medium caps at two spot and one point;
        // High takes all three spots and both points.
        assert_eq!(
            positional_shadow_allocation(&scene, QualityTier::Low),
            ((256, 0), (256, 0))
        );
        assert_eq!(
            positional_shadow_allocation(&scene, QualityTier::Medium),
            ((512, 2), (512, 1))
        );
        assert_eq!(
            positional_shadow_allocation(&scene, QualityTier::High),
            ((1024, 3), (512, 2))
        );
        // A caster asking for 256 texels gets 256 under the Medium ceiling.
        scene.world.lights[0].shadow.custom_resolution = 256;
        scene.world.lights[1].shadow.custom_resolution = 256;
        scene.world.lights[2].shadow.custom_resolution = 256;
        assert_eq!(
            positional_shadow_allocation(&scene, QualityTier::Medium).0,
            (256, 2)
        );
        // Fully baked casters allocate nothing, like the baked sun.
        for light in &mut scene.world.lights {
            light.bake_mode = LightBakeMode::Baked;
        }
        assert_eq!(
            positional_shadow_allocation(&scene, QualityTier::High),
            ((256, 0), (256, 0))
        );
        let (pos, ..) = pack_world_snapshot(&scene);
        assert!(
            pos.is_empty(),
            "baked lights never enter the extra-light loop"
        );
    }

    /// Slot assignment is by priority (intensity and camera distance) under
    /// the tier cap, the packed shadow records carry strength/bias/radius and
    /// near/far, and the spot/point matrices project receivers inside their
    /// clip boxes.
    #[cfg(feature = "world")]
    #[test]
    fn positional_shadow_slots_go_to_the_brightest_nearest_casters() {
        use unity_render_core::world::{
            Light, LightBakeMode, LightKind, LightShadowSettings, ShadowType,
        };
        let mut scene = primitive_grid_scene(1, Primitive::Cube);
        // Three spot casters: dim-near, bright-far, bright-near. Medium has
        // two spot slots, so the dim one must lose despite being nearest.
        for (intensity, position) in [
            (0.2, [0.0, 3.0, 0.0]),
            (3.0, [30.0, 3.0, 0.0]),
            (3.0, [0.0, 3.0, 0.0]),
        ] {
            scene.world.lights.push(Light {
                kind: LightKind::Spot,
                color: [1.0, 1.0, 1.0, 1.0],
                intensity,
                range: 40.0,
                spot_angle_deg: 60.0,
                inner_spot_angle_deg: 40.0,
                position,
                rotation: [0.0, 0.0, 0.0, 1.0],
                shadow: LightShadowSettings {
                    shadow_type: ShadowType::Soft,
                    strength: 0.8,
                    radius: 0.25,
                    near_plane: 0.5,
                    ..Default::default()
                },
                bake_mode: LightBakeMode::Realtime,
            });
        }
        let (pos, color, cone, forward, shadow, shadow2, _fog) = pack_world_snapshot(&scene);
        assert_eq!(
            shadow[0],
            [-1.0, 0.8, (0.05f32 * 0.024).clamp(0.0, 0.01), 1.0]
        );
        assert_eq!(shadow2[0][1], 0.25, "shadow radius travels in world units");
        assert_eq!(shadow2[0][2], 0.5, "near plane travels");
        assert_eq!(shadow2[0][3], 40.0, "far plane is the light range");

        let plan = positional_shadow_plan_from(
            &pos,
            &color,
            &cone,
            &forward,
            &shadow,
            &shadow2,
            2,
            0,
            [0.0, 1.0, 8.0],
            QualityTier::Medium,
        );
        assert_eq!(plan.spot_count, 2);
        assert_eq!(
            plan.assignments[2], 0,
            "bright and near wins the first slot"
        );
        assert_eq!(plan.assignments[1], 1, "bright but far takes the second");
        assert_eq!(plan.assignments[0], -1, "dim caster gets no slot at Medium");
        // Low assigns nothing at all.
        let low = positional_shadow_plan_from(
            &pos,
            &color,
            &cone,
            &forward,
            &shadow,
            &shadow2,
            2,
            0,
            [0.0, 1.0, 8.0],
            QualityTier::Low,
        );
        assert_eq!(low.pass_count(), 0);

        // Clip-space helper: project a world point through a light matrix.
        let clip = |m: [f32; 16], p: [f32; 3]| {
            let w = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15];
            [
                (m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12]) / w,
                (m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13]) / w,
                (m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14]) / w,
            ]
        };
        // Spot at the origin aiming +Z: a point on the axis lands centred.
        let spot = spot_shadow_matrix([0.0; 3], [0.0, 0.0, 1.0], 1.0, 0.1, 20.0);
        let c = clip(spot, [0.0, 0.0, 5.0]);
        assert!(
            c[0].abs() < 1e-5 && c[1].abs() < 1e-5 && (0.0..1.0).contains(&c[2]),
            "{c:?}"
        );
        // Point faces: a receiver toward +X is inside face 0 and behind face 1.
        let faces = point_shadow_matrices([0.0; 3], 0.1, 20.0);
        let c = clip(faces[0], [5.0, 1.0, -1.0]);
        assert!(
            c[0].abs() <= 1.0 && c[1].abs() <= 1.0 && (0.0..1.0).contains(&c[2]),
            "{c:?}"
        );
        let behind_w = faces[1][3] * 5.0 + faces[1][7] + -faces[1][11] + faces[1][15];
        assert!(behind_w < 0.0, "the -X face sees a +X receiver behind it");
    }

    /// A spot and a point shadow each darken the ground in both shaders, Low
    /// renders without them, and the frame stats count the depth passes.
    #[cfg(feature = "world")]
    #[test]
    fn spot_and_point_shadows_darken_the_ground_in_both_shaders() {
        use unity_render_core::world::{LightBakeMode, LightKind, ShadowType};
        let Ok(renderer) = Renderer::new() else {
            return; // skip if no GPU adapter on CI
        };
        let cam = shadow_camera();
        let scene_with = |kind: LightKind, shadow_type: ShadowType| {
            let mut scene = shadow_scene(LightBakeMode::Realtime, ShadowType::None);
            scene.world.lights.clear();
            let mut light = directional_light(LightBakeMode::Realtime, shadow_type);
            light.kind = kind;
            light.position = [-3.0, 4.0, 0.0];
            light.range = 20.0;
            light.spot_angle_deg = 70.0;
            light.inner_spot_angle_deg = 50.0;
            light.intensity = 1.2;
            light.shadow.radius = 0.1;
            scene.world.lights.push(light);
            scene
        };
        for (kind, passes) in [(LightKind::Spot, 1u32), (LightKind::Point, 6u32)] {
            // Medium + lite.
            renderer.set_quality(QualityTier::Medium);
            renderer.clear_shader_override();
            let shadowed = renderer
                .upload(&scene_with(kind, ShadowType::Soft))
                .unwrap();
            if kind == LightKind::Spot {
                assert_eq!(shadowed.spot_shadow_count(), 1);
            } else {
                assert_eq!(shadowed.point_shadow_count(), 1);
            }
            let medium = mean_luminance(&renderer.render(&shadowed, &cam, 0.0, 128, 128).unwrap());
            assert_eq!(renderer.last_stats().positional_shadow_passes, passes);
            let unshadowed = renderer
                .upload(&scene_with(kind, ShadowType::None))
                .unwrap();
            let no_shadow =
                mean_luminance(&renderer.render(&unshadowed, &cam, 0.0, 128, 128).unwrap());
            assert!(
                medium < no_shadow - 1.0,
                "{kind:?} lite shadow should darken: shadowed {medium} unshadowed {no_shadow}"
            );
            // Low samples no positional shadow map.
            renderer.set_quality(QualityTier::Low);
            let low = mean_luminance(&renderer.render(&shadowed, &cam, 0.0, 128, 128).unwrap());
            assert_eq!(renderer.last_stats().positional_shadow_passes, 0);
            assert!(
                low > medium + 1.0,
                "{kind:?} low tier should not sample the shadow map: low {low} medium {medium}"
            );
            // High + PBR.
            renderer.set_quality(QualityTier::High);
            renderer.set_shader_mode(ShaderMode::Pbr);
            let shadowed = renderer
                .upload(&scene_with(kind, ShadowType::Soft))
                .unwrap();
            let pbr_shadow =
                mean_luminance(&renderer.render(&shadowed, &cam, 0.0, 128, 128).unwrap());
            let unshadowed = renderer
                .upload(&scene_with(kind, ShadowType::None))
                .unwrap();
            let pbr_no_shadow =
                mean_luminance(&renderer.render(&unshadowed, &cam, 0.0, 128, 128).unwrap());
            assert!(
                pbr_shadow < pbr_no_shadow - 0.5,
                "{kind:?} pbr shadow should darken: shadowed {pbr_shadow} unshadowed {pbr_no_shadow}"
            );
        }
    }

    /// Mixed lighting: a lightmapped receiver reads the baked shadow mask instead of the
    /// realtime cascade, so a black mask kills the key light's direct term.
    #[cfg(feature = "world")]
    #[test]
    fn shadow_mask_occludes_the_mixed_key_light() {
        use unity_render_core::world::{LightBakeMode, Lightmap, ShadowType};
        let Ok(renderer) = Renderer::new() else {
            return; // skip if no GPU adapter on CI
        };
        let scene_with_mask = |mask: u8| {
            let mut scene = RenderScene {
                name: "shadow-mask".into(),
                materials: vec![Material {
                    color: [1.0, 1.0, 1.0, 1.0],
                    smoothness: 0.5,
                    cutoff: 0.5,
                    ..Default::default()
                }],
                ..Default::default()
            };
            scene.textures.push(unity_render_core::Texture {
                width: 1,
                height: 1,
                // A dim baked page: with a white page the indirect term alone saturates
                // the plane and the mask's occlusion would be invisible.
                data: vec![32, 32, 32, 255],
                name: "lightmap".into(),
                srgb: false,
            });
            scene.textures.push(unity_render_core::Texture {
                width: 1,
                height: 1,
                data: vec![mask, mask, mask, 255],
                name: "shadow-mask".into(),
                srgb: false,
            });
            scene.world.lightmaps.push(Lightmap {
                color_texture: Some(0),
                direction_texture: None,
                shadow_mask_texture: Some(1),
            });
            let mut plane = primitives::make_mesh(
                Primitive::Plane,
                0,
                Mat4::from_trs([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [0.5, 1.0, 0.5]),
            );
            plane.uv2 = vec![[0.5, 0.5]; plane.vertex_count as usize];
            plane.lightmap = Some(unity_render_core::LightmapAssignment::identity(0));
            scene.meshes.push(plane);
            let mut sun = directional_light(LightBakeMode::Mixed, ShadowType::Soft);
            sun.intensity = 0.6;
            scene.world.lights.push(sun);
            scene
        };
        renderer.set_quality(QualityTier::Medium);
        renderer.clear_shader_override();
        let cam = shadow_camera();
        let lit = renderer.upload(&scene_with_mask(255)).unwrap();
        let lit_mean = mean_luminance(&renderer.render(&lit, &cam, 0.0, 128, 128).unwrap());
        let occluded = renderer.upload(&scene_with_mask(0)).unwrap();
        let occluded_mean =
            mean_luminance(&renderer.render(&occluded, &cam, 0.0, 128, 128).unwrap());
        assert!(
            occluded_mean < lit_mean - 5.0,
            "black shadow mask should occlude the key light: occluded {occluded_mean} lit {lit_mean}"
        );
    }

    #[test]
    fn frustum_culling_and_distance_lod_reduce_work() {
        let Ok(renderer) = Renderer::new() else {
            return;
        };
        // Place two spheres: one right in front of the camera, one behind, one far away.
        let mut scene = RenderScene {
            name: "cull".into(),
            materials: vec![Material {
                color: [0.3, 0.7, 0.9, 1.0],
                smoothness: 0.5,
                cutoff: 0.5,
                ..Default::default()
            }],
            ..Default::default()
        };
        let positions = [
            [0.0, 0.0, 0.0],   // close in view -> LOD0
            [0.0, 0.0, 20.0],  // behind camera -> frustum culled
            [0.0, 0.0, -55.0], // far in view -> coarser LOD (LOD1 or LOD2)
        ];
        for p in positions {
            let m = Mat4::from_trs(p, [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);
            scene
                .meshes
                .push(primitives::make_mesh(Primitive::Sphere, 0, m));
        }
        let gpu = renderer.upload(&scene).unwrap();
        let cam = Camera {
            target: [0.0, 0.0, 0.0],
            yaw: 0.0,
            pitch: 0.0,
            distance: 5.0,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 200.0,
            move_speed: 1.0,
        };
        let _ = renderer.render(&gpu, &cam, 0.0, 128, 128).unwrap();
        let stats = renderer.last_stats();
        assert_eq!(stats.total_instances, 3);
        assert_eq!(stats.frustum_culled, 1);
        assert_eq!(stats.drawn_instances, 2);
        assert_eq!(stats.lod_counts[0], 1);
        assert!(
            stats.lod_counts[1] + stats.lod_counts[2] == 1,
            "expected far sphere to pick LOD1 or LOD2, got {:?}",
            stats.lod_counts
        );
    }

    #[test]
    fn foveated_world_preserves_depth_occlusion_for_full_res_3d_ui_and_2d_overlay() {
        let Ok(renderer) = Renderer::new() else {
            return;
        };
        use unity_render_core::ui::{make_world_panel, unlit_ui_material};

        // Material 0: bright blue world occluder; Material 1: bright unlit green 3D UI panel.
        let mut scene = RenderScene {
            name: "foveated-ui".into(),
            materials: vec![
                Material {
                    color: [0.05, 0.15, 1.0, 1.0],
                    unlit: true,
                    ..Default::default()
                },
                unlit_ui_material([0.05, 1.0, 0.1, 1.0], None, false),
            ],
            ..Default::default()
        };

        // World cube on the LEFT half at z = -1.0 (closer to camera at z = +4.0).
        let occluder_xform =
            Mat4::from_trs([-0.9, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0], [1.6, 2.0, 0.5]);
        scene
            .meshes
            .push(primitives::make_mesh(Primitive::Cube, 0, occluder_xform));

        // 3D World-space UI panel spanning left & right at z = 0.0 (behind the cube!).
        let panel_xform = Mat4::from_trs([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);
        scene
            .meshes
            .push(make_world_panel(3.6, 1.8, 1, panel_xform, true));

        let gpu = renderer.upload(&scene).unwrap();
        assert!(gpu.has_ui_layer());

        let cam = Camera {
            target: [0.0, 0.0, 0.0],
            yaw: 0.0,
            pitch: 0.0,
            distance: 4.5,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 50.0,
            move_speed: 1.0,
        };

        // 2D HUD overlay: crisp bright red rect at top-left, clipped to [8, 8, 24, 24].
        let mut ui = UiDrawList::new();
        ui.push_clip([8, 8, 24, 24]);
        ui.add_rect(0.0, 0.0, 64.0, 64.0, [1.0, 0.05, 0.05, 1.0]);
        ui.pop_clip();

        // Enable balanced foveation for World; 3D UI & 2D UI remain full native resolution.
        renderer.set_foveation(FoveationConfig::balanced());
        let (w, h) = (160u32, 120u32);
        let pixels = renderer.render_with_ui(&gpu, &cam, 0.0, &ui, w, h).unwrap();
        let stats = renderer.last_stats();
        assert_eq!(stats.ui_3d_instances, 1);
        assert_eq!(stats.ui_2d_draw_calls, 1);

        let px = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * w + x) * 4) as usize;
            [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
        };

        // 1) Left mid-screen: World cube is in front of 3D UI panel -> must be blue, NOT green!
        let left_mid = px(52, 60);
        assert!(
            left_mid[2] > 180 && left_mid[1] < 140,
            "expected world cube to occlude 3D UI panel on the left, got {left_mid:?}"
        );

        // 2) Right mid-screen: 3D UI panel is unoccluded -> must be bright green!
        let right_mid = px(115, 60);
        assert!(
            right_mid[1] > 200 && right_mid[2] < 120,
            "expected unoccluded 3D UI panel on the right, got {right_mid:?}"
        );

        // 3) 2D overlay inside clip rect [8..32, 8..32]: must be crisp red.
        let inside_clip = px(16, 16);
        assert!(
            inside_clip[0] > 200 && inside_clip[1] < 100 && inside_clip[2] < 100,
            "expected 2D UI overlay inside clip rect to be red, got {inside_clip:?}"
        );

        // 4) Outside clip rect at (4, 4): must NOT be red (background).
        let outside_clip = px(4, 4);
        assert!(
            outside_clip[0] < 100,
            "expected scissor clip to mask (4, 4), got {outside_clip:?}"
        );

        // 5) Standalone VR quad-layer 2D UI path (transparent clear + custom UI texture).
        let tex_handle = renderer.upload_ui_texture(&unity_render_core::Texture {
            width: 1,
            height: 1,
            data: vec![255, 255, 0, 255],
            name: "yellow".into(),
            srgb: true,
        });
        let mut quad_ui = UiDrawList::new();
        quad_ui.add_textured_rect(
            10.0,
            10.0,
            20.0,
            20.0,
            [0.0, 0.0],
            [1.0, 1.0],
            tex_handle,
            [1.0, 1.0, 1.0, 1.0],
        );
        let quad_pixels = renderer.render_ui_2d(None, &quad_ui, 64, 64).unwrap();
        let qpx = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * 64 + x) * 4) as usize;
            [
                quad_pixels[i],
                quad_pixels[i + 1],
                quad_pixels[i + 2],
                quad_pixels[i + 3],
            ]
        };
        assert_eq!(qpx(2, 2)[3], 0, "outside quad UI must remain transparent");
        let inside_quad = qpx(20, 20);
        assert!(
            inside_quad[0] > 200
                && inside_quad[1] > 200
                && inside_quad[2] < 30
                && inside_quad[3] == 255,
            "expected yellow opaque custom UI texture pixel, got {inside_quad:?}"
        );
    }

    #[test]
    fn screen_space_ugui_renders_crisp_with_foveation_text_clip_and_interaction() {
        let Ok(renderer) = Renderer::new() else {
            return;
        };
        use unity_scene::ugui::{
            CanvasRenderMode, RectTransformData, UguiCanvas, UguiGraphic, UguiImage, UguiMask,
            UguiNode, UguiSelectable, UguiSelectableKind, UguiText, UguiTextAlignment,
        };

        let mut scene = RenderScene {
            name: "screen-ugui".into(),
            materials: vec![Material {
                color: [0.25, 0.25, 0.3, 1.0],
                unlit: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        scene.meshes.push(primitives::make_mesh(
            Primitive::Cube,
            0,
            Mat4::from_trs([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]),
        ));

        let top_left_rect = |x: f32, y: f32, w: f32, h: f32| RectTransformData {
            anchor_min: [0.0, 1.0],
            anchor_max: [0.0, 1.0],
            anchored_position: [x, -y],
            size_delta: [w, h],
            pivot: [0.0, 1.0],
            ..Default::default()
        };

        let mut ugui = UguiScene::default();
        // Node 0: dark background panel [10..170, 10..140]
        ugui.nodes.push(UguiNode {
            id: 1,
            name: "BgPanel".into(),
            rect: top_left_rect(10.0, 10.0, 160.0, 130.0),
            graphic: Some(UguiGraphic::Image(UguiImage {
                color: [0.08, 0.08, 0.1, 1.0],
                raycast_target: false,
                ..Default::default()
            })),
            ..Default::default()
        });
        // Node 1: RectMask2D container [20..60, 20..60]
        ugui.nodes.push(UguiNode {
            id: 2,
            name: "ClipMask".into(),
            rect: top_left_rect(20.0, 20.0, 40.0, 40.0),
            children: vec![2],
            mask: Some(UguiMask::RectMask2D { padding: [0.0; 4] }),
            ..Default::default()
        });
        // Node 2: oversized yellow child image [10..90, 10..90] (clipped to [20..60, 20..60])
        ugui.nodes.push(UguiNode {
            id: 3,
            name: "ClippedChild".into(),
            rect: top_left_rect(-10.0, -10.0, 80.0, 80.0),
            graphic: Some(UguiGraphic::Image(UguiImage {
                color: [1.0, 0.95, 0.05, 1.0],
                raycast_target: false,
                ..Default::default()
            })),
            ..Default::default()
        });
        // Node 3: bright white text label "HI" at [20..160, 76..132]
        ugui.nodes.push(UguiNode {
            id: 4,
            name: "Label".into(),
            rect: top_left_rect(20.0, 76.0, 140.0, 56.0),
            graphic: Some(UguiGraphic::Text(UguiText {
                text: "HI".into(),
                color: [1.0, 1.0, 1.0, 1.0],
                font_size: 28.0,
                alignment: UguiTextAlignment::UpperLeft,
                raycast_target: false,
                ..Default::default()
            })),
            ..Default::default()
        });
        // Node 4: interactive button [100..160, 20..60] (normal=blue, hover=green, pressed=red)
        ugui.nodes.push(UguiNode {
            id: 5,
            name: "ActionButton".into(),
            rect: top_left_rect(100.0, 20.0, 60.0, 40.0),
            graphic: Some(UguiGraphic::Image(UguiImage {
                color: [1.0, 1.0, 1.0, 1.0],
                raycast_target: true,
                ..Default::default()
            })),
            selectable: Some(UguiSelectable {
                kind: UguiSelectableKind::Button,
                interactable: true,
                normal_color: [0.05, 0.15, 1.0, 1.0],
                highlighted_color: [0.05, 1.0, 0.1, 1.0],
                pressed_color: [1.0, 0.05, 0.05, 1.0],
                selected_color: [0.05, 0.15, 1.0, 1.0],
                ..Default::default()
            }),
            ..Default::default()
        });
        ugui.canvases.push(UguiCanvas {
            name: "OverlayCanvas".into(),
            enabled: true,
            render_mode: CanvasRenderMode::ScreenSpaceOverlay,
            root_nodes: vec![0, 1, 3, 4],
            ..Default::default()
        });
        scene.ugui = ugui;

        let gpu = renderer.upload(&scene).unwrap();
        assert!(gpu.has_screen_ugui());
        assert_eq!(gpu.ugui_canvas_count(), 1);
        assert!(gpu.ugui().is_some());

        let cam = Camera {
            target: [0.0, 0.0, 0.0],
            yaw: 0.0,
            pitch: 0.0,
            distance: 4.5,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 50.0,
            move_speed: 1.0,
        };

        // Enable balanced foveation for the 3D world; ScreenSpace uGUI must stay crisp native res.
        renderer.set_foveation(FoveationConfig::balanced());
        let (w, h) = (200u32, 160u32);
        let px = |buf: &[u8], x: u32, y: u32| -> [u8; 4] {
            let i = ((y * w + x) * 4) as usize;
            [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
        };

        let mut state = UguiInteractionState::new();

        // 1) Default state: button is blue, RectMask2D clips child, Text draws bright glyphs.
        let frame_default = renderer
            .render_with_ugui(&gpu, &cam, 0.0, &state, w, h)
            .unwrap();
        let btn_default = px(&frame_default, 130, 40);
        assert!(
            btn_default[2] > 200 && btn_default[0] < 100 && btn_default[1] < 140,
            "expected button to be blue in normal state, got {btn_default:?}"
        );

        // RectMask2D: inside [20..60, 20..60] is yellow; outside at (75, 40) is clipped to dark bg.
        let inside_mask = px(&frame_default, 40, 40);
        assert!(
            inside_mask[0] > 200 && inside_mask[1] > 200 && inside_mask[2] < 100,
            "expected yellow clipped child inside RectMask2D, got {inside_mask:?}"
        );
        let outside_mask = px(&frame_default, 75, 40);
        assert!(
            outside_mask[0] < 110 && outside_mask[1] < 110,
            "expected RectMask2D to clip child at (75, 40), got {outside_mask:?}"
        );

        // Text "HI": scan text rect [20..120, 76..130] for bright white glyph pixels.
        let mut bright_glyph_pixels = 0u32;
        for y in 76..130 {
            for x in 20..120 {
                let c = px(&frame_default, x, y);
                if c[0] > 180 && c[1] > 180 && c[2] > 180 {
                    bright_glyph_pixels += 1;
                }
            }
        }
        assert!(
            bright_glyph_pixels >= 16,
            "expected bright rendered glyphs for 'HI' from GlyphAtlas, found {bright_glyph_pixels} pixels"
        );

        // 2) Hover over button -> green.
        let (consumed, evs) = gpu.ugui_pointer_move(&mut state, 130.0, 40.0);
        assert!(consumed);
        assert!(evs.is_empty());
        let frame_hover = renderer
            .render_with_ugui(&gpu, &cam, 0.0, &state, w, h)
            .unwrap();
        let btn_hover = px(&frame_hover, 130, 40);
        assert!(
            btn_hover[1] > 200 && btn_hover[0] < 100 && btn_hover[2] < 120,
            "expected button to be green when hovered, got {btn_hover:?}"
        );

        // 3) Press button -> red.
        let (consumed, evs) = gpu.ugui_pointer_down(&mut state, 130.0, 40.0);
        assert!(consumed);
        assert!(evs.is_empty());
        let frame_press = renderer
            .render_with_ugui(&gpu, &cam, 0.0, &state, w, h)
            .unwrap();
        let btn_press = px(&frame_press, 130, 40);
        assert!(
            btn_press[0] > 200 && btn_press[1] < 100 && btn_press[2] < 100,
            "expected button to be red when pressed, got {btn_press:?}"
        );

        // 4) Release button -> emits UguiEvent::Clicked.
        let (consumed, evs) = gpu.ugui_pointer_up(&mut state, 130.0, 40.0);
        assert!(consumed);
        assert_eq!(
            evs,
            vec![UguiEvent::Clicked {
                node_index: 4,
                node_id: 5,
                name: "ActionButton".into(),
            }]
        );

        // 5) Standalone VR XrCompositionLayerQuad path via render_ugui_2d.
        let quad = renderer.render_ugui_2d(&gpu, &state, w, h).unwrap();
        assert_eq!(
            px(&quad, 2, 2)[3],
            0,
            "expected transparent background outside uGUI panel in render_ugui_2d"
        );
        assert_eq!(
            px(&quad, 130, 40)[3],
            255,
            "expected opaque uGUI panel pixel in render_ugui_2d"
        );

        // 6) In-place update_ui_texture_bytes does not grow ui_textures vector.
        let base_count = renderer.ui_textures.borrow().len();
        let handle = renderer.upload_ui_texture_bytes(2, 2, false, &[255u8; 16]);
        assert_eq!(renderer.ui_textures.borrow().len(), base_count + 1);
        assert!(renderer.update_ui_texture_bytes(handle, 2, 2, false, &[128u8; 16]));
        assert_eq!(renderer.ui_textures.borrow().len(), base_count + 1);
        assert!(renderer.update_ui_texture_bytes(handle, 4, 4, true, &[64u8; 64]));
        assert_eq!(renderer.ui_textures.borrow().len(), base_count + 1);
        assert!(!renderer.update_ui_texture_bytes(UiTexture::White, 1, 1, false, &[0; 4]));
    }

    #[test]
    fn world_space_ugui_bakes_into_ui_layer_with_depth_occlusion() {
        let Ok(renderer) = Renderer::new() else {
            return;
        };
        use unity_scene::ugui::{
            CanvasRenderMode, RectTransformData, UguiCanvas, UguiGraphic, UguiImage, UguiNode,
            UguiText, UguiTextAlignment,
        };

        // Material 0: bright unlit red world occluder cube.
        let mut scene = RenderScene {
            name: "world-ugui".into(),
            materials: vec![Material {
                color: [1.0, 0.05, 0.05, 1.0],
                unlit: true,
                ..Default::default()
            }],
            ..Default::default()
        };

        // Smaller red cube in front of the center of the canvas (z = +0.5).
        scene.meshes.push(primitives::make_mesh(
            Primitive::Cube,
            0,
            Mat4::from_trs([0.0, 0.0, 0.5], [0.0, 0.0, 0.0, 1.0], [0.8, 0.8, 0.4]),
        ));

        // WorldSpace canvas at z = 0 spanning [-2.0..2.0] x [-1.0..1.0] in world space.
        let mut ugui = UguiScene::default();
        // Node 0: full-canvas bright green Image.
        ugui.nodes.push(UguiNode {
            id: 1,
            name: "Panel".into(),
            rect: RectTransformData {
                anchor_min: [0.0, 0.0],
                anchor_max: [1.0, 1.0],
                anchored_position: [0.0, 0.0],
                size_delta: [0.0, 0.0],
                pivot: [0.5, 0.5],
                ..Default::default()
            },
            graphic: Some(UguiGraphic::Image(UguiImage {
                color: [0.05, 1.0, 0.1, 1.0],
                ..Default::default()
            })),
            ..Default::default()
        });
        // Node 1: white Text on the right half of the canvas.
        ugui.nodes.push(UguiNode {
            id: 2,
            name: "Title".into(),
            rect: RectTransformData {
                anchor_min: [0.55, 0.2],
                anchor_max: [0.95, 0.8],
                anchored_position: [0.0, 0.0],
                size_delta: [0.0, 0.0],
                pivot: [0.5, 0.5],
                ..Default::default()
            },
            graphic: Some(UguiGraphic::Text(UguiText {
                text: "UI".into(),
                color: [1.0, 1.0, 1.0, 1.0],
                font_size: 40.0,
                alignment: UguiTextAlignment::MiddleCenter,
                ..Default::default()
            })),
            ..Default::default()
        });
        ugui.canvases.push(UguiCanvas {
            name: "WorldCanvas".into(),
            enabled: true,
            render_mode: CanvasRenderMode::WorldSpace,
            world_transform: Mat4::from_trs(
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
                [0.01, 0.01, 0.01],
            ),
            world_size: [400.0, 200.0],
            root_nodes: vec![0, 1],
            ..Default::default()
        });
        scene.ugui = ugui;

        unity_scene::ugui::bake_world_canvases(&mut scene);

        let gpu = renderer.upload(&scene).unwrap();
        assert!(gpu.has_ui_layer());
        assert!(!gpu.has_screen_ugui());
        assert_eq!(gpu.ugui_canvas_count(), 1);

        let cam = Camera {
            target: [0.0, 0.0, 0.0],
            yaw: 0.0,
            pitch: 0.0,
            distance: 4.5,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 50.0,
            move_speed: 1.0,
        };

        renderer.set_foveation(FoveationConfig::balanced());
        let (w, h) = (160u32, 120u32);
        let pixels = renderer.render(&gpu, &cam, 0.0, w, h).unwrap();
        let px = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * w + x) * 4) as usize;
            [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
        };

        // Center pixel must be occluded by the red World cube in front of the WorldSpace canvas.
        let center = px(w / 2, h / 2);
        assert!(
            center[0] > 200 && center[1] < 100 && center[2] < 100,
            "expected red World cube to occlude WorldSpace uGUI at center, got {center:?}"
        );

        // Unoccluded left side of the WorldSpace canvas must be crisp green.
        let left_side = px(w / 4, h / 2);
        assert!(
            left_side[1] > 200 && left_side[0] < 100 && left_side[2] < 120,
            "expected unoccluded green WorldSpace uGUI panel on the left, got {left_side:?}"
        );
    }

    #[test]
    fn custom_ui_takes_priority_over_ugui_in_draw_order_vr_quad_and_hit_test() {
        let Ok(renderer) = Renderer::new() else {
            return;
        };
        use unity_scene::ugui::{
            CanvasRenderMode, RectTransformData, UguiCanvas, UguiGraphic, UguiImage, UguiNode,
            UguiScene, UguiSelectable, UguiSelectableKind,
        };

        let mut scene = RenderScene::default();
        let mut ugui = UguiScene::default();
        // Green uGUI button covering [20..140, 20..100] in 160x120.
        ugui.nodes.push(UguiNode {
            id: 100,
            name: "UguiButton".into(),
            active: true,
            rect: RectTransformData {
                anchor_min: [0.0, 1.0],
                anchor_max: [0.0, 1.0],
                anchored_position: [80.0, -60.0],
                size_delta: [120.0, 80.0],
                pivot: [0.5, 0.5],
                ..Default::default()
            },
            graphic: Some(UguiGraphic::Image(UguiImage {
                color: [0.1, 0.9, 0.2, 1.0],
                raycast_target: true,
                ..Default::default()
            })),
            selectable: Some(UguiSelectable {
                kind: UguiSelectableKind::Button,
                interactable: true,
                normal_color: [1.0, 1.0, 1.0, 1.0],
                highlighted_color: [0.2, 0.5, 1.0, 1.0],
                pressed_color: [1.0, 0.2, 0.2, 1.0],
                ..Default::default()
            }),
            ..Default::default()
        });
        ugui.canvases.push(UguiCanvas {
            name: "HudCanvas".into(),
            enabled: true,
            render_mode: CanvasRenderMode::ScreenSpaceOverlay,
            root_nodes: vec![0],
            ..Default::default()
        });
        scene.ugui = ugui;

        let gpu = renderer.upload(&scene).unwrap();
        let cam = Camera::default();
        let (w, h) = (160u32, 120u32);

        // Custom 2D UI panel covering the right half of the uGUI button: [80..150, 20..100] (magenta).
        let mut custom_ui = UiDrawList::new();
        custom_ui.add_rect(80.0, 20.0, 70.0, 80.0, [0.95, 0.1, 0.95, 1.0]);

        let mut ugui_state = UguiInteractionState::new();
        let pixels = renderer
            .render_with_ugui_and_ui(&gpu, &cam, 0.0, &ugui_state, &custom_ui, w, h)
            .unwrap();
        let px = |buf: &[u8], x: u32, y: u32| -> [u8; 4] {
            let i = ((y * w + x) * 4) as usize;
            [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
        };

        // Exposed left half of the uGUI button is green.
        let ugui_only = px(&pixels, 45, 60);
        assert!(
            ugui_only[1] > 200 && ugui_only[0] < 100,
            "expected green uGUI on exposed region, got {ugui_only:?}"
        );

        // Overlapping region is magenta (custom UI renders on top of uGUI).
        let overlap = px(&pixels, 110, 60);
        assert!(
            overlap[0] > 200 && overlap[2] > 200 && overlap[1] < 100,
            "expected magenta custom UI on top of uGUI, got {overlap:?}"
        );

        // VR transparent combined quad layer: outside is transparent, uGUI is green, custom UI is magenta on top.
        let quad = renderer
            .render_ui_combined_2d(&gpu, &ugui_state, &custom_ui, w, h)
            .unwrap();
        assert_eq!(px(&quad, 5, 5)[3], 0, "outside must remain transparent");
        let q_ugui = px(&quad, 45, 60);
        assert!(q_ugui[1] > 200 && q_ugui[3] > 240, "got {q_ugui:?}");
        let q_custom = px(&quad, 110, 60);
        assert!(
            q_custom[0] > 200 && q_custom[2] > 200 && q_custom[1] < 100 && q_custom[3] > 240,
            "expected custom UI on top in combined VR quad, got {q_custom:?}"
        );

        // Priority input routing: pointer on exposed uGUI hovers it, moving onto custom UI clears uGUI hover.
        assert!(!custom_ui.hit_test(45.0, 60.0));
        let (consumed, _) = gpu.ugui_pointer_move(&mut ugui_state, 45.0, 60.0);
        assert!(consumed);
        assert_eq!(ugui_state.hovered_node(), Some(0));

        assert!(custom_ui.hit_test(110.0, 60.0));
        ugui_state.clear_hover();
        assert_eq!(ugui_state.hovered_node(), None);
    }

    /// Terrain surface + trees: a five-layer splat (two passes, the second
    /// additive) tints the left half red-dominant and the right half
    /// green-dominant, and tree instances draw through instancing. Runs at
    /// Low (lite) and High (PBR) so both terrain shaders cover pixels.
    /// The skybox background draws at every tier (gradient, cubemap,
    /// six-sided and panoramic forms), behind geometry, and counts in
    /// the frame stats.
    #[cfg(feature = "world")]
    #[test]
    fn skybox_background_draws_pixels_at_low_tier() {
        use unity_render_core::model::Texture;
        use unity_render_core::world::{CubeTexture, Skybox, SkyboxKind};
        let Ok(renderer) = Renderer::new() else {
            return; // skip if no GPU adapter on CI
        };
        renderer.set_quality(QualityTier::Low);
        let camera = Camera {
            target: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            distance: 5.0,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 100.0,
            ..Default::default()
        };
        let px = |pixels: &[u8], x: usize, y: usize| -> [u8; 3] {
            let i = (y * 64 + x) * 4;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        };
        // Gradient: blue zenith, red ground, no geometry at all.
        let mut scene = RenderScene::default();
        scene.world.skybox = Some(Skybox {
            kind: SkyboxKind::Gradient,
            sky_color: [0.0, 0.0, 1.0, 1.0],
            horizon_color: [0.0, 1.0, 0.0, 1.0],
            ground_color: [1.0, 0.0, 0.0, 1.0],
            ..Default::default()
        });
        let gpu = renderer.upload(&scene).unwrap();
        assert!(gpu.has_skybox());
        let pixels = renderer.render(&gpu, &camera, 0.0, 64, 64).unwrap();
        assert_eq!(renderer.last_stats().skybox_draws, 1);
        let top = px(&pixels, 32, 2);
        let bottom = px(&pixels, 32, 61);
        assert!(top[2] > 120 && top[2] > top[0], "zenith blue, got {top:?}");
        assert!(
            bottom[0] > 120 && bottom[0] > bottom[2],
            "ground red, got {bottom:?}"
        );

        // Cubemap: the camera looks along -Z, so the centre pixel is the
        // -Z face (index 5); make every face a different solid colour.
        let face_colors: [[u8; 4]; 6] = [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [255, 255, 0, 255],
            [255, 0, 255, 255],
            [0, 255, 255, 255], // -Z: cyan
        ];
        let mut data = Vec::new();
        for color in face_colors {
            data.extend_from_slice(&color.repeat(16));
        }
        let mut scene = RenderScene::default();
        scene.world.cubemaps.push(CubeTexture {
            size: 4,
            data,
            srgb: true,
            name: "sky".into(),
        });
        scene.world.skybox = Some(Skybox {
            kind: SkyboxKind::Cubemap { cubemap: 0 },
            ..Default::default()
        });
        let gpu = renderer.upload(&scene).unwrap();
        let pixels = renderer.render(&gpu, &camera, 0.0, 64, 64).unwrap();
        let centre = px(&pixels, 32, 32);
        assert!(
            centre[1] > 180 && centre[2] > 180 && centre[0] < 80,
            "-Z face cyan, got {centre:?}"
        );

        // Six-sided: same centre expectation through the assembled cube
        // (back face = -Z = index 5).
        let solid = |rgba: [u8; 4]| Texture {
            width: 4,
            height: 4,
            data: rgba.repeat(16),
            name: String::new(),
            srgb: true,
        };
        let mut scene = RenderScene {
            textures: face_colors.iter().map(|c| solid(*c)).collect(),
            ..Default::default()
        };
        scene.world.skybox = Some(Skybox {
            kind: SkyboxKind::SixSided {
                faces: [Some(0), Some(1), Some(2), Some(3), Some(4), Some(5)],
            },
            ..Default::default()
        });
        let gpu = renderer.upload(&scene).unwrap();
        let pixels = renderer.render(&gpu, &camera, 0.0, 64, 64).unwrap();
        let centre = px(&pixels, 32, 32);
        assert!(
            centre[1] > 180 && centre[2] > 180 && centre[0] < 80,
            "six-sided back face cyan, got {centre:?}"
        );

        // Panoramic: top half blue, bottom half red in texture rows
        // (bottom-up upload: the first rows are the nadir).
        let mut pano = Vec::new();
        for y in 0..8 {
            for _x in 0..16 {
                pano.extend_from_slice(if y < 4 {
                    &[255, 0, 0, 255]
                } else {
                    &[0, 0, 255, 255]
                });
            }
        }
        let mut scene = RenderScene {
            textures: vec![Texture {
                width: 16,
                height: 8,
                data: pano,
                name: String::new(),
                srgb: true,
            }],
            ..Default::default()
        };
        scene.world.skybox = Some(Skybox {
            kind: SkyboxKind::Panoramic { texture: 0 },
            ..Default::default()
        });
        let gpu = renderer.upload(&scene).unwrap();
        let pixels = renderer.render(&gpu, &camera, 0.0, 64, 64).unwrap();
        let top = px(&pixels, 32, 2);
        let bottom = px(&pixels, 32, 61);
        assert!(top[2] > 120, "panoramic zenith blue, got {top:?}");
        assert!(bottom[0] > 120, "panoramic nadir red, got {bottom:?}");

        // Procedural: blue-grey zenith over a brown ground.
        let mut scene = RenderScene::default();
        scene.world.skybox = Some(Skybox {
            kind: SkyboxKind::Procedural,
            sky_color: [0.2, 0.4, 0.9, 1.0],
            ground_color: [0.5, 0.3, 0.1, 1.0],
            ..Default::default()
        });
        let gpu = renderer.upload(&scene).unwrap();
        let pixels = renderer.render(&gpu, &camera, 0.0, 64, 64).unwrap();
        let top = px(&pixels, 32, 2);
        let bottom = px(&pixels, 32, 61);
        assert!(top[2] > top[0], "procedural zenith blue, got {top:?}");
        assert!(
            bottom[0] > bottom[2],
            "procedural ground brown, got {bottom:?}"
        );
    }

    #[cfg(feature = "world")]
    #[test]
    fn terrain_splat_passes_and_trees_draw_pixels() {
        use unity_render_core::model::{SubMesh, Texture};
        use unity_render_core::world::{
            Terrain, TerrainHeightmap, TerrainLayer, TerrainTreeInstance, TerrainTreePart,
            TerrainTreePrototype,
        };
        let Ok(renderer) = Renderer::new() else {
            return; // skip if no GPU adapter on CI
        };
        let solid = |rgba: [u8; 4], srgb: bool| Texture {
            width: 4,
            height: 4,
            data: rgba.repeat(16),
            name: String::new(),
            srgb,
        };
        // Alpha maps: pass 1 splits left/right at half weight, pass 2 adds
        // half weight of the fifth layer everywhere.
        let mut alpha1 = Vec::new();
        for _y in 0..16 {
            for x in 0..16 {
                if x < 8 {
                    alpha1.extend_from_slice(&[128, 0, 0, 0]);
                } else {
                    alpha1.extend_from_slice(&[0, 128, 0, 0]);
                }
            }
        }
        let mut scene = RenderScene {
            name: "terrain".into(),
            materials: vec![Material {
                color: [0.1, 0.6, 0.1, 1.0],
                ..Default::default()
            }],
            textures: vec![
                solid([255, 0, 0, 255], true),     // 0 red layer
                solid([0, 255, 0, 255], true),     // 1 green layer
                solid([0, 0, 255, 255], true),     // 2 blue (unused weight)
                solid([255, 255, 255, 255], true), // 3 white (unused)
                solid([255, 255, 0, 255], true),   // 4 yellow fifth layer
                Texture {
                    width: 16,
                    height: 16,
                    data: alpha1,
                    name: String::new(),
                    srgb: false,
                }, // 5 alpha pass 1
                solid([128, 0, 0, 0], false),      // 6 alpha pass 2
            ],
            ..Default::default()
        };
        let layer = |diffuse: usize| TerrainLayer {
            diffuse: Some(diffuse),
            tile_size: [32.0, 32.0],
            ..Default::default()
        };
        // A cube as the tree prototype part.
        let cube = primitives::make_mesh(Primitive::Cube, 0, Mat4::identity());
        let tree_part = TerrainTreePart {
            vertex_data: cube.vertex_data.clone(),
            vertex_count: cube.vertex_count,
            indices: cube.indices.clone(),
            submeshes: vec![SubMesh {
                index_start: 0,
                index_count: cube.indices.len() as u32,
                material: 0,
            }],
            transform: Mat4::from_trs([0.0, 2.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0, 4.0, 1.0]),
            uv2: cube.uv2.clone(),
        };
        let resolution = 33u32;
        let mut heights = vec![0.2f32; (resolution * resolution) as usize];
        heights[(16 * resolution + 16) as usize] = 0.6;
        scene.world.terrains.push(Terrain {
            heightmap: TerrainHeightmap {
                resolution,
                scale: [1.0, 2.0, 1.0],
                heights,
            },
            layers: vec![layer(0), layer(1), layer(2), layer(3), layer(4)],
            alpha_maps: vec![5, 6],
            alphamap_resolution: 16,
            tree_prototypes: vec![TerrainTreePrototype {
                parts: vec![tree_part],
                bend_factor: 0.0,
                ..Default::default()
            }],
            trees: (0..6)
                .map(|i| TerrainTreeInstance {
                    position: [0.15 + 0.14 * i as f32, 0.0, 0.5],
                    rotation: 0.3 * i as f32,
                    width_scale: 1.0,
                    height_scale: 1.0,
                    color: [1.0; 4],
                    prototype: 0,
                })
                .collect(),
            ..Default::default()
        });
        let gpu = renderer.upload(&scene).unwrap();
        assert_eq!(gpu.terrain_count(), 1);
        assert_eq!(gpu.tree_instance_count(), 6);

        let camera = Camera {
            target: [16.0, 0.0, 16.0],
            yaw: 0.0,
            pitch: 0.9,
            distance: 42.0,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 500.0,
            ..Default::default()
        };
        let px = |pixels: &[u8], x: usize, y: usize| -> [u8; 3] {
            let i = (y * 128 + x) * 4;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        };
        for tier in [QualityTier::Low, QualityTier::High] {
            renderer.set_quality(tier);
            let pixels = renderer.render(&gpu, &camera, 0.0, 128, 128).unwrap();
            let stats = renderer.last_stats();
            assert!(stats.terrain_draws >= 2, "{tier}: two splat passes draw");
            assert_eq!(stats.tree_instances, 6, "{tier}: trees draw");
            // Left of centre is red+yellow (r > g), right is green+yellow
            // (g > r); both are well above the clear colour.
            let left = px(&pixels, 32, 84);
            let right = px(&pixels, 96, 84);
            assert!(
                left[0] > 60 && left[0] > left[1],
                "{tier}: left splat should be red-dominant, got {left:?}"
            );
            assert!(
                right[1] > 60 && right[1] > right[0],
                "{tier}: right splat should be green-dominant, got {right:?}"
            );
        }
    }
    /// Trees draw as meshes near, as billboards past the billboard
    /// distance (baked from the prototype mesh when no authored texture
    /// exists, authored texture when it does), and both through the
    /// cross-fade band.
    #[cfg(feature = "world")]
    #[test]
    fn tree_billboards_draw_past_the_billboard_distance() {
        use unity_render_core::model::{SubMesh, Texture};
        use unity_render_core::world::{
            Terrain, TerrainHeightmap, TerrainLayer, TerrainTreeInstance, TerrainTreePart,
            TerrainTreePrototype,
        };
        let Ok(renderer) = Renderer::new() else {
            return; // skip if no GPU adapter on CI
        };
        let solid = |rgba: [u8; 4]| Texture {
            width: 4,
            height: 4,
            data: rgba.repeat(16),
            name: String::new(),
            srgb: true,
        };
        let cube = primitives::make_mesh(Primitive::Cube, 0, Mat4::identity());
        let make_scene = |billboard_texture: Option<usize>, cross_fade: f32| {
            let mut scene = RenderScene {
                name: "tree billboards".into(),
                materials: vec![Material {
                    color: [0.0, 1.0, 0.0, 1.0],
                    ..Default::default()
                }],
                textures: vec![solid([255, 0, 0, 255]), solid([30, 30, 90, 255])],
                ..Default::default()
            };
            scene.world.terrains.push(Terrain {
                heightmap: TerrainHeightmap {
                    resolution: 17,
                    scale: [1.0, 1.0, 1.0],
                    heights: vec![0.0; 17 * 17],
                },
                layers: vec![TerrainLayer {
                    diffuse: Some(1),
                    tile_size: [16.0, 16.0],
                    ..Default::default()
                }],
                tree_prototypes: vec![TerrainTreePrototype {
                    parts: vec![TerrainTreePart {
                        vertex_data: cube.vertex_data.clone(),
                        vertex_count: cube.vertex_count,
                        indices: cube.indices.clone(),
                        submeshes: vec![SubMesh {
                            index_start: 0,
                            index_count: cube.indices.len() as u32,
                            material: 0,
                        }],
                        transform: Mat4::from_trs(
                            [0.0, 2.0, 0.0],
                            [0.0, 0.0, 0.0, 1.0],
                            [1.0, 4.0, 1.0],
                        ),
                        uv2: cube.uv2.clone(),
                    }],
                    billboard_texture,
                    ..Default::default()
                }],
                trees: (0..3)
                    .map(|i| TerrainTreeInstance {
                        position: [0.45 + 0.05 * i as f32, 0.0, 0.5],
                        rotation: 0.0,
                        width_scale: 1.0,
                        height_scale: 1.0,
                        color: [1.0; 4],
                        prototype: 0,
                    })
                    .collect(),
                tree_distance: 200.0,
                tree_billboard_distance: 10.0,
                tree_cross_fade_length: cross_fade,
                ..Default::default()
            });
            scene
        };
        let camera_at = |distance: f32| Camera {
            target: [8.0, 2.0, 8.0],
            yaw: 0.0,
            pitch: 0.0,
            distance,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 500.0,
            ..Default::default()
        };
        let count = |pixels: &[u8], pred: fn(&[u8; 4]) -> bool| {
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| pred(px))
                .count()
        };

        // Baked billboard: near trees are meshes, far trees billboards
        // carrying the prototype's green.
        renderer.set_quality(QualityTier::High);
        let gpu = renderer.upload(&make_scene(None, 0.0)).unwrap();
        renderer
            .render(&gpu, &camera_at(5.0), 0.0, 128, 128)
            .unwrap();
        let near = renderer.last_stats();
        assert_eq!(near.tree_instances, 3, "near trees draw as meshes");
        assert_eq!(near.tree_billboards, 0);
        let pixels = renderer
            .render(&gpu, &camera_at(30.0), 0.0, 128, 128)
            .unwrap();
        let far = renderer.last_stats();
        assert_eq!(far.tree_instances, 0, "far trees leave the mesh path");
        assert_eq!(far.tree_billboards, 3);
        let green = count(&pixels, |px| px[1] > 80 && px[1] > px[0].saturating_add(30));
        assert!(green > 20, "baked billboard pixels, got {green}");

        // Authored billboard texture wins over the bake: red impostors
        // for a green mesh.
        let gpu = renderer.upload(&make_scene(Some(0), 0.0)).unwrap();
        let pixels = renderer
            .render(&gpu, &camera_at(30.0), 0.0, 128, 128)
            .unwrap();
        assert_eq!(renderer.last_stats().tree_billboards, 3);
        let red = count(&pixels, |px| px[0] > 80 && px[0] > px[1].saturating_add(30));
        assert!(red > 20, "authored billboard pixels, got {red}");

        // Cross-fade band: mesh and billboard draw together.
        let gpu = renderer.upload(&make_scene(None, 20.0)).unwrap();
        renderer
            .render(&gpu, &camera_at(20.0), 0.0, 128, 128)
            .unwrap();
        let fade = renderer.last_stats();
        assert!(
            fade.tree_instances > 0 && fade.tree_billboards > 0,
            "cross-fade draws both, got mesh {} billboard {}",
            fade.tree_instances,
            fade.tree_billboards
        );
        renderer.set_quality(QualityTier::Low);
    }

    /// Terrain detail grass draws instanced crossed quads from the
    /// painted density grid, the quality tier thins it, and a mesh
    /// detail prototype instances its authored geometry.
    #[cfg(feature = "world")]
    #[test]
    fn terrain_detail_grass_draws_pixels_and_thins_by_tier() {
        use unity_render_core::model::{SubMesh, Texture};
        use unity_render_core::world::{
            Terrain, TerrainDetailInstance, TerrainDetailLayer, TerrainDetailPrototype,
            TerrainHeightmap, TerrainLayer, TerrainTreePart,
        };
        let Ok(renderer) = Renderer::new() else {
            return; // skip if no GPU adapter on CI
        };
        let solid = |rgba: [u8; 4]| Texture {
            width: 4,
            height: 4,
            data: rgba.repeat(16),
            name: String::new(),
            srgb: true,
        };
        let camera = Camera {
            target: [8.0, 0.0, 8.0],
            yaw: 0.0,
            pitch: 0.6,
            distance: 20.0,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 500.0,
            ..Default::default()
        };
        let flat_terrain = |detail_prototypes, detail_layers, detail_instances| Terrain {
            heightmap: TerrainHeightmap {
                resolution: 17,
                scale: [1.0, 1.0, 1.0],
                heights: vec![0.0; 17 * 17],
            },
            layers: vec![TerrainLayer {
                diffuse: Some(1),
                tile_size: [16.0, 16.0],
                ..Default::default()
            }],
            detail_prototypes,
            detail_layers,
            detail_instances,
            ..Default::default()
        };

        // Crossed-quad grass: an 8x8 density grid painted everywhere.
        let mut scene = RenderScene {
            name: "detail grass".into(),
            materials: vec![Material::default()],
            textures: vec![solid([0, 255, 0, 255]), solid([30, 30, 90, 255])],
            ..Default::default()
        };
        scene.world.terrains.push(flat_terrain(
            vec![TerrainDetailPrototype {
                texture: Some(0),
                min_width: 1.2,
                max_width: 1.2,
                min_height: 2.0,
                max_height: 2.0,
                healthy_color: [0.0, 1.0, 0.0, 1.0],
                dry_color: [0.0, 1.0, 0.0, 1.0],
                render_mode: 1,
                ..Default::default()
            }],
            vec![TerrainDetailLayer {
                prototype: 0,
                resolution: 8,
                densities: vec![4; 64],
            }],
            Vec::new(),
        ));
        let gpu = renderer.upload(&scene).unwrap();
        assert_eq!(gpu.detail_prototype_count(), 1);
        assert_eq!(gpu.detail_instance_count(), 256);

        renderer.set_quality(QualityTier::Low);
        renderer.render(&gpu, &camera, 0.0, 128, 128).unwrap();
        let low = renderer.last_stats();
        assert!(
            low.detail_instances > 0 && low.detail_instances <= 64,
            "Low thins to a quarter, got {}",
            low.detail_instances
        );
        renderer.set_quality(QualityTier::High);
        let pixels = renderer.render(&gpu, &camera, 0.0, 128, 128).unwrap();
        let high = renderer.last_stats();
        assert!(
            high.detail_instances > low.detail_instances,
            "High draws more ({}) than Low ({})",
            high.detail_instances,
            low.detail_instances
        );
        assert!(high.detail_draws >= 1);
        let green = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[1] > 100 && px[1] > px[0].saturating_add(30))
            .count();
        assert!(
            green > 100,
            "grass pixels should cover the centre, got {green}"
        );

        // Mesh detail: a magenta cube prototype placed explicitly.
        let cube = primitives::make_mesh(Primitive::Cube, 0, Mat4::identity());
        let mut scene = RenderScene {
            name: "detail mesh".into(),
            materials: vec![Material {
                color: [1.0, 0.0, 1.0, 1.0],
                ..Default::default()
            }],
            textures: vec![solid([0, 255, 0, 255]), solid([30, 30, 90, 255])],
            ..Default::default()
        };
        let instances: Vec<TerrainDetailInstance> = (0..9)
            .map(|i| TerrainDetailInstance {
                position: [
                    0.35 + 0.15 * (i % 3) as f32,
                    0.0,
                    0.35 + 0.15 * (i / 3) as f32,
                ],
                scale: 1.0,
                color: [1.0; 4],
                prototype: 0,
            })
            .collect();
        scene.world.terrains.push(flat_terrain(
            vec![TerrainDetailPrototype {
                use_prototype_mesh: true,
                min_width: 1.0,
                max_width: 1.0,
                min_height: 1.0,
                max_height: 1.0,
                render_mode: 2,
                parts: vec![TerrainTreePart {
                    vertex_data: cube.vertex_data.clone(),
                    vertex_count: cube.vertex_count,
                    indices: cube.indices.clone(),
                    submeshes: vec![SubMesh {
                        index_start: 0,
                        index_count: cube.indices.len() as u32,
                        material: 0,
                    }],
                    transform: Mat4::from_trs(
                        [0.0, 0.5, 0.0],
                        [0.0, 0.0, 0.0, 1.0],
                        [1.0, 1.0, 1.0],
                    ),
                    uv2: cube.uv2.clone(),
                }],
                ..Default::default()
            }],
            Vec::new(),
            instances,
        ));
        let gpu = renderer.upload(&scene).unwrap();
        assert_eq!(gpu.detail_instance_count(), 9);
        let pixels = renderer.render(&gpu, &camera, 0.0, 128, 128).unwrap();
        let stats = renderer.last_stats();
        assert_eq!(stats.detail_instances, 9);
        let magenta = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] > 80 && px[2] > 80 && px[1] < 80)
            .count();
        assert!(magenta > 20, "mesh detail pixels, got {magenta}");
        renderer.set_quality(QualityTier::Low);
    }

    /// ParticleSystems simulate deterministically at the frame time and
    /// draw as instanced billboards (alpha and additive), the quality tier
    /// caps the per-system count, a pinned particle time overrides the
    /// clock, and mesh mode instances the authored mesh.
    #[cfg(feature = "world")]
    #[test]
    fn particle_systems_draw_billboards_and_respect_the_tier_cap() {
        use unity_render_core::model::Texture;
        use unity_render_core::world::{
            MinMaxCurve, MinMaxGradient, ParticleBlend, ParticleBurst, ParticleMesh,
            ParticleRenderMode, ParticleSystem,
        };
        let Ok(renderer) = Renderer::new() else {
            return; // skip if no GPU adapter on CI
        };
        let camera = Camera {
            target: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            distance: 5.0,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 500.0,
            ..Default::default()
        };
        let burst_system = |blend: ParticleBlend, color: [f32; 4]| {
            let mut system = ParticleSystem {
                duration: 5.0,
                looping: false,
                start_lifetime: MinMaxCurve::constant(2.0),
                start_speed: MinMaxCurve::constant(0.0),
                start_size: MinMaxCurve::constant(1.0),
                start_color: MinMaxGradient::color(color),
                max_particles: 1000,
                seed: 7,
                blend,
                ..Default::default()
            };
            system.emission.rate_over_time = MinMaxCurve::constant(0.0);
            system.emission.bursts = vec![ParticleBurst {
                count: MinMaxCurve::constant(20.0),
                ..Default::default()
            }];
            system.shape.enabled = false;
            system
        };
        let centre = |pixels: &[u8]| -> [u8; 3] {
            let i = (32 * 64 + 32) * 4;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        };

        // Alpha-blended red burst at the origin: the centre pixel is red.
        let mut scene = RenderScene {
            name: "particles".into(),
            materials: vec![Material {
                color: [1.0; 4],
                surface: unity_render_core::model::Surface::Transparent,
                ..Default::default()
            }],
            ..Default::default()
        };
        scene
            .world
            .particles
            .push(burst_system(ParticleBlend::Alpha, [1.0, 0.0, 0.0, 0.8]));
        let gpu = renderer.upload(&scene).unwrap();
        assert_eq!(gpu.particle_system_count(), 1);
        let pixels = renderer.render(&gpu, &camera, 0.5, 64, 64).unwrap();
        let stats = renderer.last_stats();
        assert_eq!(stats.particle_draws, 1);
        assert_eq!(stats.particles, 20);
        let px = centre(&pixels);
        assert!(
            px[0] > 100 && px[0] > px[1] + 40,
            "centre should be red, got {px:?}"
        );

        // After the burst dies (non-looping, lifetime 2s) nothing draws;
        // pinning the particle time brings the same particles back.
        renderer.render(&gpu, &camera, 10.0, 64, 64).unwrap();
        assert_eq!(renderer.last_stats().particles, 0);
        gpu.set_particle_time(Some(0.5));
        let pinned = renderer.render(&gpu, &camera, 10.0, 64, 64).unwrap();
        assert_eq!(renderer.last_stats().particles, 20);
        assert_eq!(centre(&pinned), px, "pinned time is deterministic");
        gpu.set_particle_time(None);

        // Additive green over the dark clear colour: green dominates.
        let mut scene = RenderScene {
            name: "particles additive".into(),
            materials: vec![Material {
                color: [1.0; 4],
                surface: unity_render_core::model::Surface::Transparent,
                ..Default::default()
            }],
            ..Default::default()
        };
        scene
            .world
            .particles
            .push(burst_system(ParticleBlend::Additive, [0.0, 0.5, 0.0, 1.0]));
        let gpu = renderer.upload(&scene).unwrap();
        let pixels = renderer.render(&gpu, &camera, 0.5, 64, 64).unwrap();
        let px = centre(&pixels);
        assert!(
            px[1] > 100 && px[1] > px[0] + 40,
            "centre should be green, got {px:?}"
        );

        // The tier cap: a huge rate is bounded at Low, larger at High.
        let mut scene = RenderScene {
            name: "particles cap".into(),
            materials: vec![Material::default()],
            ..Default::default()
        };
        let mut system = burst_system(ParticleBlend::Alpha, [1.0; 4]);
        system.looping = true;
        system.max_particles = 100_000;
        system.emission.bursts.clear();
        system.emission.rate_over_time = MinMaxCurve::constant(100_000.0);
        scene.world.particles.push(system);
        let gpu = renderer.upload(&scene).unwrap();
        renderer.set_quality(QualityTier::Low);
        renderer.render(&gpu, &camera, 1.0, 64, 64).unwrap();
        let low = renderer.last_stats().particles;
        assert!(low > 0 && low <= 256, "Low caps at 256, got {low}");
        renderer.set_quality(QualityTier::High);
        renderer.render(&gpu, &camera, 1.0, 64, 64).unwrap();
        let high = renderer.last_stats().particles;
        assert!(high > low, "High draws more ({high}) than Low ({low})");
        renderer.set_quality(QualityTier::Low);

        // Mesh mode instances the authored mesh (a quad here), textured.
        let mut scene = RenderScene {
            name: "particles mesh".into(),
            materials: vec![Material {
                color: [1.0; 4],
                main_texture: Some(0),
                surface: unity_render_core::model::Surface::Transparent,
                ..Default::default()
            }],
            textures: vec![Texture {
                width: 4,
                height: 4,
                data: [0u8, 0, 255, 255].repeat(16),
                name: String::new(),
                srgb: true,
            }],
            ..Default::default()
        };
        let mut system = burst_system(ParticleBlend::Alpha, [1.0; 4]);
        system.render_mode = ParticleRenderMode::Mesh;
        system.texture = Some(0);
        system.mesh = Some(ParticleMesh {
            positions: vec![
                [-0.5, -0.5, 0.0],
                [0.5, -0.5, 0.0],
                [0.5, 0.5, 0.0],
                [-0.5, 0.5, 0.0],
            ],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            indices: vec![0, 1, 2, 0, 2, 3],
        });
        scene.world.particles.push(system);
        let gpu = renderer.upload(&scene).unwrap();
        let pixels = renderer.render(&gpu, &camera, 0.5, 64, 64).unwrap();
        assert_eq!(renderer.last_stats().particles, 20);
        let px = centre(&pixels);
        assert!(
            px[2] > 100 && px[2] > px[0] + 40,
            "centre should be blue, got {px:?}"
        );
    }

    /// Phase 4-1: an authored post-process profile blooms / tonemaps /
    /// vignettes at Medium/High, is completely off at Low, and a scene
    /// without one (or with an empty one) renders pixel-identically to the
    /// direct path.
    #[cfg(feature = "world")]
    #[test]
    fn post_process_blooms_tonemaps_and_vignettes_only_above_low() {
        use unity_render_core::world::{BloomSettings, PostProcess, Tonemapper, VignetteSettings};
        let Ok(renderer) = Renderer::new() else {
            return; // skip if no GPU adapter on CI
        };
        let camera = Camera {
            target: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            distance: 3.0,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 500.0,
            ..Default::default()
        };
        // One bright unlit cube: HDR red well above the bloom threshold.
        let bright_scene = |post: Option<PostProcess>| {
            let mut scene = primitive_grid_scene(1, Primitive::Cube);
            scene.meshes[0].transform = Mat4::identity();
            scene.materials[0].unlit = true;
            scene.materials[0].color = [3.0, 0.3, 0.3, 1.0];
            scene.world.post_process = post;
            scene
        };
        let render = |renderer: &Renderer, post: Option<PostProcess>| {
            let gpu = renderer.upload(&bright_scene(post)).unwrap();
            renderer.render(&gpu, &camera, 0.0, 64, 64).unwrap()
        };
        let mean =
            |pixels: &[u8]| pixels.iter().map(|&b| f64::from(b)).sum::<f64>() / pixels.len() as f64;
        let at = |pixels: &[u8], x: usize, y: usize| {
            let i = (y * 64 + x) * 4;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        };

        // No profile at High: the direct path, no post draws.
        renderer.set_quality(QualityTier::High);
        let base = render(&renderer, None);
        assert_eq!(renderer.last_stats().post_process_draws, 0);
        assert_eq!(
            at(&base, 32, 32)[0],
            255,
            "HDR red clips without tonemapping"
        );

        // An empty (ineffective) profile is pixel-identical to none.
        let empty = render(&renderer, Some(PostProcess::default()));
        assert_eq!(empty, base, "empty profile must not change a pixel");
        assert_eq!(renderer.last_stats().post_process_draws, 0);

        // Bloom: the frame brightens overall (halo around the cube) and
        // the chain + composite draws are recorded.
        let bloom = PostProcess {
            bloom: Some(BloomSettings {
                intensity: 1.0,
                threshold: 1.0,
                ..Default::default()
            }),
            ..Default::default()
        };
        let bloomed = render(&renderer, Some(bloom));
        assert!(
            mean(&bloomed) > mean(&base) + 1.0,
            "bloom brightens the frame: {} vs {}",
            mean(&bloomed),
            mean(&base)
        );
        assert!(renderer.last_stats().post_process_draws > 1);

        // The same profile at Low is pixel-identical to no profile at Low:
        // the reproduction path spends nothing on post-process there.
        renderer.set_quality(QualityTier::Low);
        let low_base = render(&renderer, None);
        let low_bloom = render(&renderer, Some(bloom));
        assert_eq!(low_bloom, low_base, "Low must ignore the profile entirely");
        assert_eq!(renderer.last_stats().post_process_draws, 0);

        // ACES tonemapping pulls the clipped red back under 255.
        renderer.set_quality(QualityTier::High);
        let aces = render(
            &renderer,
            Some(PostProcess {
                tonemapper: Tonemapper::Aces,
                ..Default::default()
            }),
        );
        assert!(
            at(&aces, 32, 32)[0] < 255,
            "ACES un-clips the centre: {:?}",
            at(&aces, 32, 32)
        );
        assert_eq!(
            renderer.last_stats().post_process_draws,
            1,
            "composite only"
        );

        // Vignette darkens the corners and leaves the centre alone.
        let vignette = render(
            &renderer,
            Some(PostProcess {
                vignette: Some(VignetteSettings {
                    intensity: 0.9,
                    smoothness: 0.5,
                    ..Default::default()
                }),
                ..Default::default()
            }),
        );
        assert!(
            at(&vignette, 2, 2)[0] < at(&base, 2, 2)[0],
            "corner darkens: {:?} vs {:?}",
            at(&vignette, 2, 2),
            at(&base, 2, 2)
        );
        assert!(
            (i32::from(at(&vignette, 32, 32)[0]) - i32::from(at(&base, 32, 32)[0])).abs() <= 2,
            "centre is untouched: {:?} vs {:?}",
            at(&vignette, 32, 32),
            at(&base, 32, 32)
        );

        // Medium runs the chain too, with its own (smaller) plan.
        renderer.set_quality(QualityTier::Medium);
        let medium = render(&renderer, Some(bloom));
        assert!(renderer.last_stats().post_process_draws > 1);
        assert!(mean(&medium) > mean(&base));
    }

    /// Phase 4-3: a planar mirror reflects the scene in front of it
    /// (oblique-clipped at the plane, so geometry behind it never
    /// leaks in), the tier gates the reflection, the runtime API adds
    /// and toggles mirrors, several mirrors recurse one level, and
    /// post-processing composites over the reflection exactly once.
    #[cfg(feature = "world")]
    #[test]
    fn planar_mirror_reflects_the_scene_in_front_of_it() {
        use unity_render_core::world::Mirror;
        let Ok(renderer) = Renderer::new() else {
            return; // skip if no GPU adapter on CI
        };
        // Eye at [0, 1, 4] looking at the mirror plane z = -2.
        let camera = Camera {
            target: [0.0, 1.0, -2.0],
            yaw: 0.0,
            pitch: 0.0,
            distance: 6.0,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 500.0,
            ..Default::default()
        };
        // A red cube in front of the mirror (right of centre) and a
        // green cube behind it (left). The red cube's reflection lands
        // near pixel (89, 64) of a 128x128 frame, clear of its direct
        // image at the right edge; the green cube would land near
        // (35, 64) if the oblique clipping let it through.
        let scene = |with_mirror: bool| {
            let mut scene = RenderScene {
                name: "mirror".into(),
                materials: vec![
                    Material {
                        color: [1.0, 0.0, 0.0, 1.0],
                        unlit: true,
                        ..Default::default()
                    },
                    Material {
                        color: [0.0, 1.0, 0.0, 1.0],
                        unlit: true,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            };
            let cube = |material: usize, pos: [f32; 3]| {
                primitives::make_mesh(
                    Primitive::Cube,
                    material,
                    Mat4::from_trs(pos, [0.0, 0.0, 0.0, 1.0], [0.8, 0.8, 0.8]),
                )
            };
            scene.meshes.push(cube(0, [1.3, 1.0, 0.0]));
            scene.meshes.push(cube(1, [-0.9, 1.0, -4.0]));
            if with_mirror {
                scene.world.mirrors.push(Mirror::new(
                    [0.0, 1.0, -2.0],
                    [0.0, 0.0, 1.0],
                    [3.0, 3.0],
                ));
            }
            scene
        };
        let at = |pixels: &[u8], x: usize, y: usize| {
            let i = (y * 128 + x) * 4;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        };
        let render = |renderer: &Renderer, scene: &RenderScene| {
            let gpu = renderer.upload(scene).unwrap();
            renderer.render(&gpu, &camera, 0.0, 128, 128).unwrap()
        };

        // Baseline without a mirror: nothing red at the reflection spot.
        renderer.set_quality(QualityTier::Medium);
        let bare = render(&renderer, &scene(false));
        assert!(
            at(&bare, 89, 64)[0] < 80,
            "no mirror, no reflection: {:?} centre {:?} right {:?}",
            at(&bare, 89, 64),
            at(&bare, 64, 64),
            at(&bare, 114, 64)
        );
        assert_eq!(renderer.last_stats().mirror_reflections, 0);
        assert_eq!(renderer.last_stats().mirror_quads, 0);

        // With the mirror at Medium: the red cube reflects, the green
        // cube behind the plane does not leak through.
        let mirrored = render(&renderer, &scene(true));
        let stats = renderer.last_stats();
        assert_eq!(stats.mirror_reflections, 1);
        assert_eq!(stats.mirror_quads, 1);
        assert!(
            at(&mirrored, 89, 64)[0] > 180,
            "red cube reflected: {:?}",
            at(&mirrored, 89, 64)
        );
        assert!(
            at(&mirrored, 35, 64)[1] < 80,
            "behind-mirror geometry clipped: {:?}",
            at(&mirrored, 35, 64)
        );

        // Low tier: no reflection pass, the surface is the dark fallback.
        renderer.set_quality(QualityTier::Low);
        let low = render(&renderer, &scene(true));
        assert_eq!(renderer.last_stats().mirror_reflections, 0);
        assert_eq!(renderer.last_stats().mirror_quads, 1);
        assert!(at(&low, 89, 64)[0] < 80, "Low shows no reflection");

        // A layer mask that excludes the world reflects only the clear
        // colour, but still renders (and counts) the pass.
        renderer.set_quality(QualityTier::Medium);
        let mut masked = scene(true);
        masked.world.mirrors[0].layer_mask = Mirror::LAYER_UI;
        let masked_px = render(&renderer, &masked);
        assert_eq!(renderer.last_stats().mirror_reflections, 1);
        assert!(at(&masked_px, 89, 64)[0] < 80, "world layer masked out");

        // Runtime API: add a mirror to a scene uploaded without one,
        // toggle it off (no surface at all) and back on.
        let gpu = renderer.upload(&scene(false)).unwrap();
        assert_eq!(gpu.mirror_count(), 0);
        let index = gpu.add_mirror(Mirror::new([0.0, 1.0, -2.0], [0.0, 0.0, 1.0], [3.0, 3.0]));
        let px = renderer.render(&gpu, &camera, 0.0, 128, 128).unwrap();
        assert!(at(&px, 89, 64)[0] > 180, "runtime-added mirror reflects");
        gpu.set_mirror_enabled(index, false);
        let px = renderer.render(&gpu, &camera, 0.0, 128, 128).unwrap();
        assert_eq!(renderer.last_stats().mirror_quads, 0);
        assert!(at(&px, 89, 64)[0] < 80, "disabled mirror draws nothing");
        gpu.set_mirror_enabled(index, true);
        renderer.set_mirrors_enabled(false);
        let px = renderer.render(&gpu, &camera, 0.0, 128, 128).unwrap();
        assert_eq!(renderer.last_stats().mirror_reflections, 0);
        assert_eq!(renderer.last_stats().mirror_quads, 1, "fallback surface");
        assert!(at(&px, 89, 64)[0] < 80, "mirrors off shows no reflection");
        renderer.set_mirrors_enabled(true);
        assert!(gpu.remove_mirror(index));
        assert_eq!(gpu.mirror_count(), 0);

        // Two mirrors: a preliminary round plus the one-level recursion
        // round is four reflection passes, and both surfaces draw.
        let mut two = scene(true);
        two.world
            .mirrors
            .push(Mirror::new([-2.5, 1.0, -2.0], [0.0, 0.0, 1.0], [1.5, 3.0]));
        let _ = render(&renderer, &two);
        assert_eq!(renderer.last_stats().mirror_reflections, 4);
        assert_eq!(renderer.last_stats().mirror_quads, 2);

        // Post-processing composites over the HDR reflection once: the
        // reflection is still there, tonemapped, with one composite.
        renderer.set_quality(QualityTier::High);
        let mut post = scene(true);
        post.world.post_process = Some(unity_render_core::world::PostProcess {
            tonemapper: unity_render_core::world::Tonemapper::Aces,
            ..Default::default()
        });
        let px = render(&renderer, &post);
        assert_eq!(renderer.last_stats().mirror_reflections, 1);
        assert_eq!(renderer.last_stats().post_process_draws, 1);
        assert!(
            at(&px, 89, 64)[0] > 100 && at(&px, 89, 64)[0] < 255,
            "reflection tonemapped once: {:?}",
            at(&px, 89, 64)
        );
    }
}
