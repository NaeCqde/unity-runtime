//! The renderer's shaders: both the PBR shader and the lightweight Blinn-Phong shader.
//!
//! Both shaders expose the same entry points (`vs_static`, `vs_skinned`, `fs`) and bind-group
//! layout so switching between [`ShaderMode::Pbr`] and [`ShaderMode::Lite`] at runtime requires
//! no re-upload of scene buffers or bind groups.
//!
//! # Which path renders what, and for which machine
//!
//! There are two rendering paths in this crate and they serve different hardware:
//!
//! - **The reproduction path** is the hand-written WGSL below (`sample.wgsl` as [`ShaderMode::Pbr`]
//!   and `sample_lite.wgsl` as [`ShaderMode::Lite`]). It approximates Unity's own shading with the
//!   renderer's own code, and it is the path meant for **low-spec machines**: it is built on the
//!   lite shader, every family except a PBR-capable surface shader is approximated with lite, and
//!   the heavy elements — extra lights, shadow maps, post-process — are gated by [`QualityTier`] and
//!   off by default at [`QualityTier::Low`].
//! - **The real-shader path** ([`crate::real_shaders`], the `real-shaders` feature) runs the
//!   asset's own shader: unity-asset extracts the SPIR-V program and naga transpiles it to
//!   WGSL — pure Rust, no C/C++ tool such as SPIRV-Cross. That path is for **machines with
//!   performance headroom**; a material with no SPIR-V program, or one whose conversion
//!   fails, falls back to the reproduction path above, per material.

/// Which fragment shading model the renderer uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ShaderMode {
    /// Metallic-roughness PBR (GGX specular, normal map, mask map, HDR emission, shadows).
    #[default]
    Pbr,
    /// Lightweight Lambert + Blinn-Phong (base texture, tint, shadows — lowest GPU/CPU cost).
    Lite,
}

impl ShaderMode {
    /// Parse a shader mode name from CLI flags or configuration.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "pbr" | "standard" | "full" => Some(Self::Pbr),
            "lite" | "light" | "fast" | "simple" | "basic" => Some(Self::Lite),
            _ => None,
        }
    }

    /// Canonical short name for display and logging.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pbr => "pbr",
            Self::Lite => "lite",
        }
    }

    /// Flip between PBR and Lite.
    pub fn toggled(self) -> Self {
        match self {
            Self::Pbr => Self::Lite,
            Self::Lite => Self::Pbr,
        }
    }
}

/// Whether the reproduction shader path is compiled in (the `reproduction`
/// feature, on by default). When off, [`PBR`], [`LITE`], [`TERRAIN`] and
/// [`TERRAIN_LITE`] are a minimal magenta stub with the same entry points, so
/// only the real-shader path draws real shading and anything falling back is
/// visibly unshaded instead of silently approximated.
pub const REPRODUCTION_ENABLED: bool = cfg!(feature = "reproduction");

/// Minimal stand-in for the reproduction mesh shaders when the `reproduction`
/// feature is off: same entry points and instance inputs, flat magenta out.
/// Only the first field of the globals uniform (`view_proj`) is declared; the
/// bound buffer is larger, which wgpu accepts.
#[cfg(not(feature = "reproduction"))]
const REPRODUCTION_STUB: &str = "
struct Globals { view_proj: mat4x4<f32> };
@group(0) @binding(0) var<uniform> globals: Globals;
struct InstanceIn {
    @location(6) model_0: vec4<f32>,
    @location(7) model_1: vec4<f32>,
    @location(8) model_2: vec4<f32>,
    @location(9) model_3: vec4<f32>,
};
struct VsOut { @builtin(position) clip: vec4<f32> };
fn stub_clip(position: vec3<f32>, inst: InstanceIn) -> VsOut {
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    var out: VsOut;
    out.clip = globals.view_proj * model * vec4<f32>(position, 1.0);
    return out;
}
@vertex fn vs_static(@location(0) position: vec3<f32>, inst: InstanceIn) -> VsOut {
    return stub_clip(position, inst);
}
@vertex fn vs_skinned(@location(0) position: vec3<f32>, inst: InstanceIn) -> VsOut {
    return stub_clip(position, inst);
}
@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0, 0.0, 1.0, 1.0); }
";

/// Minimal stand-in for the reproduction terrain shaders when the
/// `reproduction` feature is off (see [`REPRODUCTION_STUB`]).
#[cfg(all(feature = "world", not(feature = "reproduction")))]
const TERRAIN_STUB: &str = "
struct Globals { view_proj: mat4x4<f32> };
@group(0) @binding(0) var<uniform> globals: Globals;
struct InstanceIn {
    @location(6) model_0: vec4<f32>,
    @location(7) model_1: vec4<f32>,
    @location(8) model_2: vec4<f32>,
    @location(9) model_3: vec4<f32>,
};
struct VsOut { @builtin(position) clip: vec4<f32> };
@vertex fn vs_terrain(@location(0) position: vec3<f32>, inst: InstanceIn) -> VsOut {
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    var out: VsOut;
    out.clip = globals.view_proj * model * vec4<f32>(position, 1.0);
    return out;
}
@fragment fn fs_terrain() -> @location(0) vec4<f32> { return vec4<f32>(1.0, 0.0, 1.0, 1.0); }
";

/// The PBR shader source (`sample.wgsl`), or the magenta stub without the
/// `reproduction` feature.
#[cfg(feature = "reproduction")]
pub const PBR: &str = include_str!("sample.wgsl");
#[cfg(not(feature = "reproduction"))]
pub const PBR: &str = REPRODUCTION_STUB;

/// The lightweight Blinn-Phong shader source (`sample_lite.wgsl`), or the
/// magenta stub without the `reproduction` feature.
#[cfg(feature = "reproduction")]
pub const LITE: &str = include_str!("sample_lite.wgsl");
#[cfg(not(feature = "reproduction"))]
pub const LITE: &str = REPRODUCTION_STUB;

/// The foveated world composite shader (`foveate_composite.wgsl`).
#[cfg(feature = "vr")]
pub const FOVEATE_COMPOSITE: &str = include_str!("foveate_composite.wgsl");

/// The native-resolution 2D UI overlay shader (`ui_2d.wgsl`).
pub const UI_2D: &str = include_str!("ui_2d.wgsl");

/// The world-component ribbon/quad shader (`ribbon.wgsl`): LineRenderer and
/// TrailRenderer ribbons plus SpriteRenderer quads, evaluated per frame by
/// `unity-scene`. Only compiled with the `world` feature.
#[cfg(feature = "world")]
pub const RIBBON: &str = include_str!("ribbon.wgsl");

/// The terrain splat-blend PBR shader (`terrain.wgsl`): heightfield chunks
/// shaded from up to four layers per pass. Only compiled with the `world`
/// feature.
#[cfg(all(feature = "world", feature = "reproduction"))]
pub const TERRAIN: &str = include_str!("terrain.wgsl");
#[cfg(all(feature = "world", not(feature = "reproduction")))]
pub const TERRAIN: &str = TERRAIN_STUB;

/// The terrain splat-blend lite shader (`terrain_lite.wgsl`).
#[cfg(all(feature = "world", feature = "reproduction"))]
pub const TERRAIN_LITE: &str = include_str!("terrain_lite.wgsl");
#[cfg(all(feature = "world", not(feature = "reproduction")))]
pub const TERRAIN_LITE: &str = TERRAIN_STUB;

/// The post-processing shader (`post_process.wgsl`): bloom prefilter /
/// downsample / upsample plus the final composite (bloom add, exposure,
/// colour adjustments, tonemapping, vignette) over the linear HDR target.
/// Only compiled with the `world` feature.
#[cfg(feature = "world")]
pub const POST_PROCESS: &str = include_str!("post_process.wgsl");

/// Fullscreen triangle vertex entry point for post-processing.
#[cfg(feature = "world")]
pub const POST_VERTEX: &str = "vs_fullscreen";
/// Bloom soft-threshold prefilter entry point.
#[cfg(feature = "world")]
pub const POST_BLOOM_PREFILTER: &str = "fs_bloom_prefilter";
/// Bloom 13-tap downsample entry point.
#[cfg(feature = "world")]
pub const POST_BLOOM_DOWN: &str = "fs_bloom_down";
/// Bloom tent upsample entry point (additive blend).
#[cfg(feature = "world")]
pub const POST_BLOOM_UP: &str = "fs_bloom_up";
/// Final post-processing composite entry point.
#[cfg(feature = "world")]
pub const POST_COMPOSITE: &str = "fs_composite";

/// The planar mirror surface shader (`mirror.wgsl`): projective sampling
/// of the reflection texture. Only compiled with the `world` feature.
#[cfg(feature = "world")]
pub const MIRROR: &str = include_str!("mirror.wgsl");

/// Mirror surface vertex entry point.
#[cfg(feature = "world")]
pub const MIRROR_VERTEX: &str = "vs_mirror";
/// Mirror surface fragment entry point.
#[cfg(feature = "world")]
pub const MIRROR_FRAGMENT: &str = "fs_mirror";

/// The skybox background shader (`skybox.wgsl`): cubemap / panoramic /
/// procedural / gradient background, one fullscreen triangle. Only
/// compiled with the `world` feature.
#[cfg(feature = "world")]
pub const SKYBOX: &str = include_str!("skybox.wgsl");

/// The terrain foliage shader (`foliage.wgsl`): instanced detail grass
/// (camera-facing billboards, crossed quads and prototype meshes) and
/// far tree billboards, alpha-cutout with simple up-normal lighting and
/// fog. Only compiled with the `world` feature.
#[cfg(feature = "world")]
pub const FOLIAGE: &str = include_str!("foliage.wgsl");

/// The particle billboard/instanced-mesh shader (`particle.wgsl`):
/// `ParticleSystem` particles simulated by `unity-scene`. Only compiled
/// with the `world` feature.
#[cfg(feature = "world")]
pub const PARTICLE: &str = include_str!("particle.wgsl");

/// The terrain vertex entry point (shared by both terrain shaders).
#[cfg(feature = "world")]
pub const TERRAIN_VERTEX: &str = "vs_terrain";

/// The terrain fragment entry point (shared by both terrain shaders).
#[cfg(feature = "world")]
pub const TERRAIN_FRAGMENT: &str = "fs_terrain";

/// Legacy alias for the PBR shader source.
pub const SAMPLE: &str = PBR;

/// The vertex entry point for a mesh that is not skinned.
pub const STATIC_VERTEX: &str = "vs_static";

/// The vertex entry point for a mesh whose vertices carry bone indices and weights.
pub const SKINNED_VERTEX: &str = "vs_skinned";

/// The fragment entry point, shared by both vertex paths.
pub const FRAGMENT: &str = "fs";

/// Fullscreen triangle vertex entry point for foveated compositing.
#[cfg(feature = "vr")]
pub const FOVEATE_VERTEX: &str = "vs_fullscreen";

/// Foveated colour+depth composite fragment entry point.
#[cfg(feature = "vr")]
pub const FOVEATE_FRAGMENT: &str = "fs_composite";

/// 2D UI vertex entry point.
pub const UI_2D_VERTEX: &str = "vs_ui";

/// 2D UI fragment entry point.
pub const UI_2D_FRAGMENT: &str = "fs_ui";

/// The quality tier of the reproduction path: how much shading work one frame is allowed to spend.
///
/// The reproduction path (the hand-written WGSL shaders in this crate) is the path meant for
/// low-spec machines, so it defaults to [`QualityTier::Low`] and only spends more when a caller asks
/// for a higher tier or forces a shader mode explicitly. The real-shader path — unity-asset parsing
/// the asset's own shader and naga transpiling it to WGSL — is the path for machines with headroom;
/// see the module docs of this file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum QualityTier {
    /// Two extra lights, no shadow map at all (directional, spot or point), no lightmap sampling,
    /// no post-process, lite shading
    /// for every family.
    #[default]
    Low,
    /// Four extra lights, two 1024-texel shadow cascades, up to two spot and one point
    /// shadow map, and lightmap sampling on, still lite shading unless a mode is forced.
    Medium,
    /// All eight extra lights, four shadow cascades up to 2048 texels, up to four spot and
    /// two point shadow maps, and PBR shading allowed for PBR-capable surface shaders.
    High,
}

impl QualityTier {
    /// Parse a tier name from CLI flags or configuration (`low`, `medium`, `high`).
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "low" => Some(QualityTier::Low),
            "medium" | "mid" => Some(QualityTier::Medium),
            "high" => Some(QualityTier::High),
            _ => None,
        }
    }

    /// How many scene lights beyond the key light one frame may carry into the shader block.
    pub fn max_lights(self) -> usize {
        match self {
            QualityTier::Low => 2,
            QualityTier::Medium => 4,
            QualityTier::High => super::renderer::MAX_LIGHTS,
        }
    }

    /// Whether the shadow map is sampled at all. At [`QualityTier::Low`] the renderer writes the
    /// existing "shadows off" flag instead of recompiling anything, so the PCF branch costs nothing.
    pub fn shadows(self) -> bool {
        match self {
            QualityTier::Low => false,
            QualityTier::Medium | QualityTier::High => true,
        }
    }

    /// How many directional shadow cascades one frame renders and samples. Low renders
    /// none at all (the shadow pass is skipped, not just unsampled), Medium two and High
    /// four. The cascade textures are allocated at upload for the tier in effect then;
    /// raising the tier afterwards samples at most the allocated cascades until re-upload.
    pub fn shadow_cascades(self) -> usize {
        match self {
            QualityTier::Low => 0,
            QualityTier::Medium => 2,
            QualityTier::High => 4,
        }
    }

    /// The shadow-map resolution ceiling in texels per cascade. A light's own resolution
    /// setting (`m_Resolution` / `m_CustomResolution`) may ask for less, never for more
    /// than the tier allows, so a world authored for a desktop cannot force a low-spec
    /// machine into a 4096-texel cascade. Zero at Low, where no shadow map is rendered.
    pub fn shadow_resolution(self) -> u32 {
        match self {
            QualityTier::Low => 0,
            QualityTier::Medium => 1024,
            QualityTier::High => 2048,
        }
    }

    /// How many spot lights may carry a 2D shadow map in one frame. Zero at
    /// [`QualityTier::Low`] (no shadow pass runs for them at all), two at Medium and
    /// four at High; when more spot lights cast, the renderer assigns the slots per
    /// frame by priority (intensity and camera distance). The maps are allocated at
    /// upload for the tier in effect then, like the cascades.
    pub fn spot_shadow_lights(self) -> usize {
        match self {
            QualityTier::Low => 0,
            QualityTier::Medium => 2,
            QualityTier::High => 4,
        }
    }

    /// The spot shadow-map resolution ceiling in texels. A light's own resolution
    /// setting may ask for less, never for more than the tier allows. Zero at Low.
    pub fn spot_shadow_resolution(self) -> u32 {
        match self {
            QualityTier::Low => 0,
            QualityTier::Medium => 512,
            QualityTier::High => 1024,
        }
    }

    /// How many point lights may carry a six-face shadow map in one frame. A point
    /// shadow is six depth passes, so the cap is tighter than the spot cap: zero at
    /// [`QualityTier::Low`], one at Medium and two at High, assigned per frame by
    /// the same priority as the spot slots.
    pub fn point_shadow_lights(self) -> usize {
        match self {
            QualityTier::Low => 0,
            QualityTier::Medium => 1,
            QualityTier::High => 2,
        }
    }

    /// The point shadow-map resolution ceiling in texels per cube face. Faces stay
    /// at 512 even at High: six faces at 1024 would cost more memory than the whole
    /// directional cascade set. Zero at Low.
    pub fn point_shadow_resolution(self) -> u32 {
        match self {
            QualityTier::Low => 0,
            QualityTier::Medium | QualityTier::High => 512,
        }
    }

    /// Whether baked lightmaps are sampled. At [`QualityTier::Low`] the draw path binds the
    /// disabled lightmap group instead of a scene page, so the lite shader's baked-light branch
    /// costs nothing and a low-spec machine shades from the analytic lights alone — the same
    /// mechanism [`QualityTier::shadows`] uses.
    pub fn lightmaps(self) -> bool {
        match self {
            QualityTier::Low => false,
            QualityTier::Medium | QualityTier::High => true,
        }
    }

    /// Whether reflection-probe cubemaps and light-probe SH are sampled. At
    /// [`QualityTier::Low`] the draw path binds the disabled probe group and uploads the
    /// zero SH record, so the lite shader pays no cubemap fetch and no SH polynomial on a
    /// low-spec machine — the same mechanism [`QualityTier::lightmaps`] uses. Medium and
    /// High sample both probe kinds (the lite shader included: one cubemap fetch is cheap
    /// next to the lights it already evaluates).
    pub fn probes(self) -> bool {
        match self {
            QualityTier::Low => false,
            QualityTier::Medium | QualityTier::High => true,
        }
    }

    /// Whether post-process passes run (bloom, tonemapping, vignette over
    /// an HDR intermediate). At [`QualityTier::Low`] the reproduction path
    /// spends nothing on them: a world that authored a profile renders
    /// through the direct path exactly as if it had not. Medium and High
    /// run the passes, capped by [`QualityTier::bloom_levels`] and
    /// [`QualityTier::bloom_divisor`].
    pub fn post_process(self) -> bool {
        match self {
            QualityTier::Low => false,
            QualityTier::Medium | QualityTier::High => true,
        }
    }

    /// The most bloom mip levels one frame may build. The authored
    /// diffusion asks for a count; this caps it. Zero at Low, where no
    /// post-process runs at all.
    pub fn bloom_levels(self) -> usize {
        match self {
            QualityTier::Low => 0,
            QualityTier::Medium => 4,
            QualityTier::High => 6,
        }
    }

    /// The divisor of the first bloom mip relative to the frame: Medium
    /// starts the chain at quarter resolution, High at half. (An authored
    /// `fastMode` bloom starts at quarter resolution at any tier.)
    pub fn bloom_divisor(self) -> u32 {
        match self {
            QualityTier::Low | QualityTier::Medium => 4,
            QualityTier::High => 2,
        }
    }

    /// The heightmap resolution ceiling a terrain mesh is sampled at on
    /// upload: the heightfield is rebuilt from the height samples at the
    /// largest power-of-two step fitting this cap, so a 1025-sample world
    /// costs a low-spec machine a 129-sample mesh. Like the shadow
    /// cascades, the mesh is built for the tier in effect at upload;
    /// raising the tier afterwards needs a re-upload to gain resolution.
    pub fn terrain_max_resolution(self) -> u32 {
        match self {
            QualityTier::Low => 129,
            QualityTier::Medium => 257,
            QualityTier::High => 1025,
        }
    }

    /// The per-system particle cap: how many particles of one
    /// `ParticleSystem` a frame may simulate and draw. Low is strict — a
    /// world authored with 10k-particle systems still costs a low-spec
    /// machine only a few hundred billboards per system. The system's own
    /// authored cap applies too; the smaller wins.
    pub fn max_particles(self) -> usize {
        match self {
            QualityTier::Low => 256,
            QualityTier::Medium => 2000,
            QualityTier::High => 10000,
        }
    }

    /// The planar-mirror reflection resolution ceiling (texture width in
    /// texels; the height follows the frame aspect), and the default for
    /// a mirror that asks for none. Zero at Low: a mirror is a whole
    /// extra scene draw, exactly the kind of cost the Low tier exists to
    /// refuse, so the surface falls back to a dark tint there. Medium
    /// reflects at 512, High at 1024; an authored resolution may ask for
    /// less, never more than the ceiling.
    pub fn mirror_resolution(self) -> u32 {
        match self {
            QualityTier::Low => 0,
            QualityTier::Medium => 512,
            QualityTier::High => 1024,
        }
    }

    /// How many mirrors one frame may render reflections for (the nearest
    /// ones win; the rest draw the fallback surface). Each is a full
    /// scene draw plus its shadow cascades, so the cap is small even at
    /// High. Zero at Low, matching [`QualityTier::mirror_resolution`].
    pub fn max_mirrors(self) -> usize {
        match self {
            QualityTier::Low => 0,
            QualityTier::Medium => 2,
            QualityTier::High => 4,
        }
    }

    /// The fraction of painted terrain detail (grass) instances a frame
    /// may draw. Detail instances carry a stable random threshold, so
    /// thinning keeps an even spatial spread instead of a corner of the
    /// terrain. Low keeps a quarter, Medium three fifths, High all.
    pub fn detail_density_scale(self) -> f32 {
        match self {
            QualityTier::Low => 0.25,
            QualityTier::Medium => 0.6,
            QualityTier::High => 1.0,
        }
    }

    /// The scale applied to a terrain's authored detail draw distance.
    /// Grass is dense and small, so it is the first thing a low-spec
    /// machine should stop drawing far away.
    pub fn detail_distance_scale(self) -> f32 {
        match self {
            QualityTier::Low => 0.4,
            QualityTier::Medium => 0.7,
            QualityTier::High => 1.0,
        }
    }

    /// The most terrain detail instances one frame may draw across all
    /// terrains. This bounds the per-frame instance upload even when a
    /// world painted millions of grass tufts.
    pub fn max_detail_instances(self) -> usize {
        match self {
            QualityTier::Low => 4_000,
            QualityTier::Medium => 20_000,
            QualityTier::High => 60_000,
        }
    }

    /// The scale applied to a terrain's authored tree billboard distance:
    /// lower tiers swap full tree meshes for billboards sooner. A terrain
    /// that authored no billboard distance keeps mesh trees at every
    /// tier.
    pub fn tree_billboard_distance_scale(self) -> f32 {
        match self {
            QualityTier::Low => 0.5,
            QualityTier::Medium => 0.75,
            QualityTier::High => 1.0,
        }
    }

    /// The fragment shader this tier reproduces with by default: lite at Low and Medium, PBR at High.
    pub fn default_shader_mode(self) -> ShaderMode {
        match self {
            QualityTier::Low | QualityTier::Medium => ShaderMode::Lite,
            QualityTier::High => ShaderMode::Pbr,
        }
    }
}

impl std::fmt::Display for QualityTier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            QualityTier::Low => "low",
            QualityTier::Medium => "medium",
            QualityTier::High => "high",
        };
        f.write_str(name)
    }
}

#[cfg(test)]
mod quality_tier_tests {
    use super::{QualityTier, ShaderMode};

    #[test]
    fn the_tier_table_is_the_documented_one() {
        assert_eq!(QualityTier::default(), QualityTier::Low);
        assert_eq!(QualityTier::Low.max_lights(), 2);
        assert_eq!(QualityTier::Medium.max_lights(), 4);
        assert_eq!(QualityTier::High.max_lights(), 8);
        assert!(!QualityTier::Low.shadows());
        assert!(QualityTier::Medium.shadows());
        assert!(QualityTier::High.shadows());
        assert_eq!(QualityTier::Low.shadow_cascades(), 0);
        assert_eq!(QualityTier::Medium.shadow_cascades(), 2);
        assert_eq!(QualityTier::High.shadow_cascades(), 4);
        assert_eq!(QualityTier::Low.shadow_resolution(), 0);
        assert_eq!(QualityTier::Medium.shadow_resolution(), 1024);
        assert_eq!(QualityTier::High.shadow_resolution(), 2048);
        assert_eq!(QualityTier::Low.spot_shadow_lights(), 0);
        assert_eq!(QualityTier::Medium.spot_shadow_lights(), 2);
        assert_eq!(QualityTier::High.spot_shadow_lights(), 4);
        assert_eq!(QualityTier::Low.spot_shadow_resolution(), 0);
        assert_eq!(QualityTier::Medium.spot_shadow_resolution(), 512);
        assert_eq!(QualityTier::High.spot_shadow_resolution(), 1024);
        assert_eq!(QualityTier::Low.point_shadow_lights(), 0);
        assert_eq!(QualityTier::Medium.point_shadow_lights(), 1);
        assert_eq!(QualityTier::High.point_shadow_lights(), 2);
        assert_eq!(QualityTier::Low.point_shadow_resolution(), 0);
        assert_eq!(QualityTier::Medium.point_shadow_resolution(), 512);
        assert_eq!(QualityTier::High.point_shadow_resolution(), 512);
        assert!(!QualityTier::Low.probes());
        assert!(QualityTier::Medium.probes());
        assert!(QualityTier::High.probes());
        assert!(!QualityTier::Low.lightmaps());
        assert!(QualityTier::Medium.lightmaps());
        assert!(QualityTier::High.lightmaps());
        assert!(!QualityTier::Low.post_process());
        assert!(QualityTier::Medium.post_process());
        assert!(QualityTier::High.post_process());
        assert_eq!(QualityTier::Low.bloom_levels(), 0);
        assert_eq!(QualityTier::Medium.bloom_levels(), 4);
        assert_eq!(QualityTier::High.bloom_levels(), 6);
        assert_eq!(QualityTier::Medium.bloom_divisor(), 4);
        assert_eq!(QualityTier::High.bloom_divisor(), 2);
        assert_eq!(QualityTier::Low.default_shader_mode(), ShaderMode::Lite);
        assert_eq!(QualityTier::Medium.default_shader_mode(), ShaderMode::Lite);
        assert_eq!(QualityTier::High.default_shader_mode(), ShaderMode::Pbr);
        assert_eq!(QualityTier::Low.terrain_max_resolution(), 129);
        assert_eq!(QualityTier::Medium.terrain_max_resolution(), 257);
        assert_eq!(QualityTier::High.terrain_max_resolution(), 1025);
        assert_eq!(QualityTier::Low.max_particles(), 256);
        assert_eq!(QualityTier::Medium.max_particles(), 2000);
        assert_eq!(QualityTier::High.max_particles(), 10000);
        assert_eq!(QualityTier::Low.mirror_resolution(), 0);
        assert_eq!(QualityTier::Medium.mirror_resolution(), 512);
        assert_eq!(QualityTier::High.mirror_resolution(), 1024);
        assert_eq!(QualityTier::Low.max_mirrors(), 0);
        assert_eq!(QualityTier::Medium.max_mirrors(), 2);
        assert_eq!(QualityTier::High.max_mirrors(), 4);
        assert_eq!(QualityTier::Low.detail_density_scale(), 0.25);
        assert_eq!(QualityTier::Medium.detail_density_scale(), 0.6);
        assert_eq!(QualityTier::High.detail_density_scale(), 1.0);
        assert_eq!(QualityTier::Low.detail_distance_scale(), 0.4);
        assert_eq!(QualityTier::Medium.detail_distance_scale(), 0.7);
        assert_eq!(QualityTier::High.detail_distance_scale(), 1.0);
        assert_eq!(QualityTier::Low.max_detail_instances(), 4_000);
        assert_eq!(QualityTier::Medium.max_detail_instances(), 20_000);
        assert_eq!(QualityTier::High.max_detail_instances(), 60_000);
        assert_eq!(QualityTier::Low.tree_billboard_distance_scale(), 0.5);
        assert_eq!(QualityTier::Medium.tree_billboard_distance_scale(), 0.75);
        assert_eq!(QualityTier::High.tree_billboard_distance_scale(), 1.0);
    }

    #[test]
    fn names_parse_and_display_round_trip() {
        assert_eq!(QualityTier::from_name("low"), Some(QualityTier::Low));
        assert_eq!(QualityTier::from_name("MEDIUM"), Some(QualityTier::Medium));
        assert_eq!(QualityTier::from_name(" mid "), Some(QualityTier::Medium));
        assert_eq!(QualityTier::from_name("high"), Some(QualityTier::High));
        assert_eq!(QualityTier::from_name("ultra"), None);
        assert_eq!(QualityTier::Low.to_string(), "low");
        assert_eq!(QualityTier::High.to_string(), "high");
    }
}
