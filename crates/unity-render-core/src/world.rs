//! The scene-wide lighting and atmosphere a Unity world carries with it: the light list, the fog,
//! the ambient gradient and the skybox material index.
//!
//! Everything here is extracted by [`crate::load`] from the bundle's `Light` components, its single
//! `RenderSettings` object, its single `LightmapSettings` object and its reflection / light
//! probes, and consumed by the renderer
//! to shade meshes beyond the one directional key light it has always used. The whole module sits
//! behind the crate's `world` feature so a build that only draws avatars never pays for it.

/// How a light falls off over distance and direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LightKind {
    /// A cone of light aimed along its forward axis.
    Spot,
    /// Parallel rays from infinitely far away; position is ignored except for shadows.
    #[default]
    Directional,
    /// Radiates equally in every direction from its position.
    Point,
    /// An emissive rectangle; treated as a point light by this renderer until area lights land.
    Rectangle,
}

impl LightKind {
    /// Map Unity's serialized `m_Type` value onto this enum; unknown values become directional so a
    /// newer Unity version degrades to "some light" rather than to nothing.
    pub fn from_unity(value: i32) -> LightKind {
        use unity_asset_model::classes::light::light_type;
        match value {
            light_type::SPOT => LightKind::Spot,
            light_type::DIRECTIONAL => LightKind::Directional,
            light_type::POINT => LightKind::Point,
            light_type::RECTANGLE => LightKind::Rectangle,
            _ => LightKind::Directional,
        }
    }

    /// Whether this kind aims along a forward axis (spot lights do; the others radiate or shine in
    /// parallel).
    pub fn is_spot(&self) -> bool {
        matches!(self, LightKind::Spot)
    }

    /// Whether this kind emits from a position (point and spot do; directional does not).
    pub fn is_positional(&self) -> bool {
        matches!(self, LightKind::Point | LightKind::Spot)
    }
}

/// Whether a light renders a shadow map, and how the comparison is filtered
/// (Unity `m_Shadows.m_Type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShadowType {
    /// No shadow map for this light.
    #[default]
    None,
    /// Hard shadows: one depth comparison per fragment.
    Hard,
    /// Soft shadows: PCF over neighbouring texels.
    Soft,
}

impl ShadowType {
    /// Map Unity's serialized `m_Shadows.m_Type`; unknown values become [`ShadowType::None`]
    /// so a newer Unity version degrades to unshadowed rather than to a wrong filter.
    pub fn from_unity(value: i32) -> ShadowType {
        use unity_asset_model::classes::light::shadow_type;
        match value {
            shadow_type::HARD => ShadowType::Hard,
            shadow_type::SOFT => ShadowType::Soft,
            _ => ShadowType::None,
        }
    }

    /// Whether this light renders a shadow map at all.
    pub fn casts(self) -> bool {
        !matches!(self, ShadowType::None)
    }

    /// Whether the shadow comparison is PCF-filtered.
    pub fn is_soft(self) -> bool {
        matches!(self, ShadowType::Soft)
    }
}

/// How a light's contribution was baked (Unity `m_Lightmapping`, `LightmapBakeType`).
///
/// This is the double-lighting switch: a [`LightBakeMode::Baked`] light's direct light is
/// already inside the lightmaps, so adding it analytically at runtime would light the
/// scene twice. A [`LightBakeMode::Mixed`] light keeps realtime direct light and shadows
/// (its indirect light is baked), and a [`LightBakeMode::Realtime`] light is not baked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LightBakeMode {
    /// Nothing baked; the light is evaluated every frame.
    #[default]
    Realtime,
    /// Baked indirect light, realtime direct light and shadows.
    Mixed,
    /// Direct and indirect light both baked into the lightmaps.
    Baked,
}

impl LightBakeMode {
    /// Map Unity's serialized `m_Lightmapping`; a missing field (older Unity) or an unknown
    /// value is realtime, which is the pre-lightmapping behaviour.
    pub fn from_unity(value: Option<i32>) -> LightBakeMode {
        use unity_asset_model::classes::light::lightmapping;
        match value {
            Some(lightmapping::MIXED) => LightBakeMode::Mixed,
            Some(lightmapping::BAKED) => LightBakeMode::Baked,
            _ => LightBakeMode::Realtime,
        }
    }

    /// Whether the light still contributes analytic direct light at runtime.
    pub fn contributes_direct(self) -> bool {
        !matches!(self, LightBakeMode::Baked)
    }

    /// Whether the light is fully baked (direct light already in the lightmaps).
    pub fn is_baked(self) -> bool {
        matches!(self, LightBakeMode::Baked)
    }

    /// Whether the light is mixed (baked indirect, realtime direct/shadows, shadow mask).
    pub fn is_mixed(self) -> bool {
        matches!(self, LightBakeMode::Mixed)
    }
}

/// One light's shadow configuration (Unity `m_Shadows` plus the soft-shadow radius/angle).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightShadowSettings {
    /// Hard, soft or no shadows.
    pub shadow_type: ShadowType,
    /// `m_Resolution`: -1 inherits from quality settings, 0..=3 are the presets.
    pub resolution: i32,
    /// `m_CustomResolution`: a positive value overrides [`Self::resolution`] in texels.
    pub custom_resolution: i32,
    /// `m_Strength`: shadow darkness multiplier, 0 (invisible) to 1 (full).
    pub strength: f32,
    /// `m_Bias`: depth bias against shadow acne.
    pub bias: f32,
    /// `m_NormalBias`: receiver offset along its normal, in shadow texels.
    pub normal_bias: f32,
    /// `m_NearPlane`: near plane of the shadow camera.
    pub near_plane: f32,
    /// `m_ShadowRadius` (point/spot soft shadows); carried, not sampled yet.
    pub radius: f32,
    /// `m_ShadowAngle` (directional soft shadows); carried, not sampled yet.
    pub angle: f32,
}

impl Default for LightShadowSettings {
    /// Unity's defaults for a light that was never given shadow settings.
    fn default() -> LightShadowSettings {
        LightShadowSettings {
            shadow_type: ShadowType::None,
            resolution: -1,
            custom_resolution: -1,
            strength: 1.0,
            bias: 0.05,
            normal_bias: 0.4,
            near_plane: 0.2,
            radius: 0.0,
            angle: 0.0,
        }
    }
}

impl LightShadowSettings {
    /// Whether this light actually darkens anything: a shadow type and non-zero strength.
    pub fn casts(&self) -> bool {
        self.shadow_type.casts() && self.strength > 0.0
    }

    /// The texel size this light asks for before the renderer's quality ceiling applies:
    /// the custom resolution when positive, else the preset, else `None` for "inherit".
    pub fn requested_resolution(&self) -> Option<u32> {
        use unity_asset_model::classes::light::shadow_resolution;
        if self.custom_resolution > 0 {
            return Some((self.custom_resolution as u32).clamp(64, 8192));
        }
        match self.resolution {
            shadow_resolution::LOW => Some(512),
            shadow_resolution::MEDIUM => Some(1024),
            shadow_resolution::HIGH => Some(2048),
            shadow_resolution::VERY_HIGH => Some(4096),
            _ => None,
        }
    }
}

/// One light found on a GameObject in the bundle.
#[derive(Debug, Clone, PartialEq)]
pub struct Light {
    /// How the light falls off.
    pub kind: LightKind,
    /// Linear colour and alpha; intensity is applied separately by the renderer.
    pub color: [f32; 4],
    /// Unity's `m_Intensity` multiplier on [`Light::color`].
    pub intensity: f32,
    /// Unity's `m_Range`; zero means unlimited for point and spot lights.
    pub range: f32,
    /// Full cone angle in degrees (`m_SpotAngle`).
    pub spot_angle_deg: f32,
    /// Inner cone angle in degrees (`m_InnerSpotAngle`) where full intensity is kept.
    pub inner_spot_angle_deg: f32,
    /// World-space position of the light's transform origin.
    pub position: [f32; 3],
    /// World-space rotation as a quaternion, so a spot light knows where it points.
    pub rotation: [f32; 4],
    /// The light's shadow configuration (`m_Shadows`).
    pub shadow: LightShadowSettings,
    /// How the light was baked (`m_Lightmapping`); a fully baked light contributes no
    /// analytic direct light at runtime.
    pub bake_mode: LightBakeMode,
}

impl Light {
    /// The direction the light shines along: its rotation applied to Unity's +Z forward.
    pub fn forward(&self) -> [f32; 3] {
        crate::math::normalize(crate::math::quat_rotate(self.rotation, [0.0, 0.0, 1.0]))
    }

    /// Whether this light renders a shadow map (type set and strength non-zero).
    pub fn casts_shadows(&self) -> bool {
        self.shadow.casts()
    }

    /// Whether this light contributes analytic direct light at runtime (not fully baked).
    pub fn contributes_direct(&self) -> bool {
        self.bake_mode.contributes_direct()
    }
}

/// The fog configuration of the scene's single `RenderSettings`.
#[derive(Debug, Clone, PartialEq)]
pub struct Fog {
    /// Whether fog is enabled at all (`m_Fog`).
    pub enabled: bool,
    /// Which falloff curve Unity uses (`m_FogMode`).
    pub mode: FogMode,
    /// Colour fog approaches at full density (`m_FogColor`).
    pub color: [f32; 4],
    /// Density for the exponential modes (`m_FogDensity`).
    pub density: f32,
    /// Near distance for linear fog (`m_LinearFogStart`).
    pub linear_start: f32,
    /// Far distance for linear fog (`m_LinearFogEnd`).
    pub linear_end: f32,
}

impl Default for Fog {
    fn default() -> Fog {
        Fog {
            enabled: false,
            mode: FogMode::None,
            color: [0.5, 0.5, 0.5, 1.0],
            density: 0.01,
            linear_start: 0.0,
            linear_end: 300.0,
        }
    }
}

/// The Unity `FogMode` values mapped onto a closed enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FogMode {
    /// No fog.
    #[default]
    None,
    /// Linear between [`Fog::linear_start`] and [`Fog::linear_end`].
    Linear,
    /// Exponential in squared distance over [`Fog::density`].
    Exponential,
    /// Exponential over [`Fog::density`].
    Exponential2,
}

impl FogMode {
    /// Map Unity's serialized `m_FogMode`; unknown values become [`FogMode::None`].
    pub fn from_unity(value: i32) -> FogMode {
        use unity_asset_model::classes::render_settings::fog_mode;
        match value {
            fog_mode::NONE => FogMode::None,
            fog_mode::LINEAR => FogMode::Linear,
            fog_mode::EXPONENTIAL => FogMode::Exponential,
            fog_mode::EXPONENTIAL2 => FogMode::Exponential2,
            _ => FogMode::None,
        }
    }
}

/// The ambient light configuration of the scene's single `RenderSettings`.
#[derive(Debug, Clone, PartialEq)]
pub struct Ambient {
    /// Upward-facing contribution (`m_AmbientSkyColor`).
    pub sky_color: [f32; 4],
    /// Horizon-facing contribution (`m_AmbientEquatorColor`).
    pub equator_color: [f32; 4],
    /// Downward-facing contribution (`m_AmbientGroundColor`).
    pub ground_color: [f32; 4],
    /// Multiplier on whichever source is active (`m_AmbientIntensity`).
    pub intensity: f32,
    /// Where the ambient light comes from (`m_AmbientMode`).
    pub mode: AmbientMode,
}

impl Default for Ambient {
    fn default() -> Ambient {
        Ambient {
            sky_color: [0.2, 0.2, 0.25, 1.0],
            equator_color: [0.2, 0.2, 0.2, 1.0],
            ground_color: [0.15, 0.15, 0.15, 1.0],
            intensity: 1.0,
            mode: AmbientMode::Flat,
        }
    }
}

/// The Unity `AmbientMode` values mapped onto a closed enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AmbientMode {
    /// Taken from the skybox material.
    Skybox,
    /// Tracked from the skybox over time; treated as [`AmbientMode::Skybox`] here.
    TrackedSkybox,
    /// Flat gradient built from the three colours above.
    #[default]
    Flat,
    /// A custom procedural sky; treated as flat until procedural skies land.
    Custom,
}

impl AmbientMode {
    /// Map Unity's serialized `m_AmbientMode`; unknown values become [`AmbientMode::Flat`].
    pub fn from_unity(value: i32) -> AmbientMode {
        use unity_asset_model::classes::render_settings::ambient_mode;
        match value {
            ambient_mode::SKYBOX => AmbientMode::Skybox,
            ambient_mode::TRACKED_SKYBOX => AmbientMode::TrackedSkybox,
            ambient_mode::FLAT => AmbientMode::Flat,
            ambient_mode::CUSTOM => AmbientMode::Custom,
            _ => AmbientMode::Flat,
        }
    }
}

/// How the scene's lightmaps were baked (`LightmapSettings.m_LightmapsMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LightmapMode {
    /// Colour only: the lightmap holds baked irradiance with no direction information.
    #[default]
    NonDirectional,
    /// Colour plus a dominant-direction texture per lightmap, so baked light still reacts to
    /// the surface normal.
    CombinedDirectional,
}

impl LightmapMode {
    /// Map Unity's serialized `m_LightmapsMode`; unknown values become
    /// [`LightmapMode::NonDirectional`] so a newer bake mode degrades to plain baked colour.
    pub fn from_unity(value: i32) -> LightmapMode {
        use unity_asset_model::classes::lightmap_settings::lightmaps_mode;
        match value {
            lightmaps_mode::COMBINED_DIRECTIONAL => LightmapMode::CombinedDirectional,
            _ => LightmapMode::NonDirectional,
        }
    }

    /// Whether lightmaps in this mode carry a dominant-direction texture worth sampling.
    pub fn is_directional(&self) -> bool {
        matches!(self, LightmapMode::CombinedDirectional)
    }
}

/// One baked lightmap atlas page: indices into [`crate::RenderScene::textures`].
///
/// A mesh selects a page through its [`crate::model::LightmapAssignment`]; the page order here is
/// the bundle's `m_Lightmaps` order, preserved even when a page's texture failed to decode (its
/// slot is then `None` and meshes assigned to it fall back to ordinary lighting).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Lightmap {
    /// The baked irradiance texture (`m_LightmapColor`).
    pub color_texture: Option<usize>,
    /// The dominant-direction texture (`m_LightmapDir`), in
    /// [`LightmapMode::CombinedDirectional`] scenes.
    pub direction_texture: Option<usize>,
    /// The baked shadow-mask texture (`m_ShadowMask`): per-texel occlusion of the mixed
    /// directional light, sampled in place of the realtime cascade for lightmapped
    /// (static) receivers.
    pub shadow_mask_texture: Option<usize>,
}

impl Lightmap {
    /// Whether this page can actually shade a mesh (its colour texture decoded).
    pub fn is_usable(&self) -> bool {
        self.color_texture.is_some()
    }
}

/// One decoded cubemap: six square RGBA8 faces (`+X, -X, +Y, -Y, +Z, -Z`, Unity's face order)
/// concatenated in [`CubeTexture::data`], each face `size * size * 4` bytes, rows bottom-up as
/// Unity stores them (the same orientation the 2D texture path uploads).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CubeTexture {
    /// One face's width and height in texels.
    pub size: u32,
    /// The six faces' RGBA8 pixels, concatenated in face order.
    pub data: Vec<u8>,
    /// Whether the pixels are sRGB colour (a reflection capture) or linear data.
    pub srgb: bool,
    /// The cubemap name, for debugging.
    pub name: String,
}

impl CubeTexture {
    /// Whether all six faces are present at the declared size.
    pub fn is_usable(&self) -> bool {
        self.size > 0 && self.data.len() >= (self.size as usize) * (self.size as usize) * 4 * 6
    }

    /// One face's RGBA8 pixels (`face` 0..6 in `+X, -X, +Y, -Y, +Z, -Z` order).
    pub fn face(&self, face: usize) -> Option<&[u8]> {
        let bytes = (self.size as usize) * (self.size as usize) * 4;
        self.data.get(face * bytes..(face + 1) * bytes)
    }
}

/// One reflection probe: an influence box plus the cubemap captured inside it.
///
/// The renderer selects, per object, the usable probe whose box contains the object (highest
/// [`ReflectionProbe::importance`] first, then the smallest box), and samples its cubemap for
/// environment reflections, with box projection when the probe asks for it. Selection itself
/// is evaluation and lives in `unity-scene`; this is only the data.
#[derive(Debug, Clone, PartialEq)]
pub struct ReflectionProbe {
    /// World-space position of the probe's transform origin (the capture point).
    pub position: [f32; 3],
    /// Full size of the influence box (`m_BoxSize`).
    pub box_size: [f32; 3],
    /// Offset of the influence box centre from [`ReflectionProbe::position`] (`m_BoxOffset`).
    pub box_offset: [f32; 3],
    /// `m_Importance`: higher wins where boxes overlap.
    pub importance: i32,
    /// `m_Intensity`: multiplier on the captured cubemap.
    pub intensity: f32,
    /// `m_BlendDistance`: how far outside the box the probe still blends in.
    pub blend_distance: f32,
    /// `m_BoxProjection`: project reflections onto the box (parallax correction).
    pub box_projection: bool,
    /// Index into [`WorldLights::cubemaps`]; `None` when the cubemap was missing or failed
    /// to decode, in which case the probe cannot shade anything.
    pub cubemap: Option<usize>,
}

impl Default for ReflectionProbe {
    fn default() -> ReflectionProbe {
        ReflectionProbe {
            position: [0.0; 3],
            box_size: [10.0; 3],
            box_offset: [0.0; 3],
            importance: 0,
            intensity: 1.0,
            blend_distance: 0.0,
            box_projection: false,
            cubemap: None,
        }
    }
}

impl ReflectionProbe {
    /// The influence box centre in world space.
    pub fn box_center(&self) -> [f32; 3] {
        [
            self.position[0] + self.box_offset[0],
            self.position[1] + self.box_offset[1],
            self.position[2] + self.box_offset[2],
        ]
    }

    /// The influence box's minimum corner.
    pub fn box_min(&self) -> [f32; 3] {
        let c = self.box_center();
        [
            c[0] - self.box_size[0].abs() * 0.5,
            c[1] - self.box_size[1].abs() * 0.5,
            c[2] - self.box_size[2].abs() * 0.5,
        ]
    }

    /// The influence box's maximum corner.
    pub fn box_max(&self) -> [f32; 3] {
        let c = self.box_center();
        [
            c[0] + self.box_size[0].abs() * 0.5,
            c[1] + self.box_size[1].abs() * 0.5,
            c[2] + self.box_size[2].abs() * 0.5,
        ]
    }

    /// Whether `point` lies inside the influence box.
    pub fn contains(&self, point: [f32; 3]) -> bool {
        let min = self.box_min();
        let max = self.box_max();
        (0..3).all(|k| point[k] >= min[k] && point[k] <= max[k])
    }

    /// Distance from `point` to the influence box surface; 0 inside the box.
    pub fn distance_to_box(&self, point: [f32; 3]) -> f32 {
        let min = self.box_min();
        let max = self.box_max();
        let mut sum = 0.0f32;
        for k in 0..3 {
            let d = (min[k] - point[k]).max(point[k] - max[k]).max(0.0);
            sum += d * d;
        }
        sum.sqrt()
    }

    /// The influence box volume, for preferring the most local probe where boxes overlap.
    pub fn box_volume(&self) -> f32 {
        self.box_size[0].abs() * self.box_size[1].abs() * self.box_size[2].abs()
    }

    /// Whether this probe can shade anything: it has a decoded cubemap in `cubemaps`.
    pub fn is_usable(&self, cubemaps: &[CubeTexture]) -> bool {
        self.cubemap
            .and_then(|i| cubemaps.get(i))
            .is_some_and(CubeTexture::is_usable)
    }
}

/// The scene's baked light probes: positions with second-order spherical-harmonics
/// coefficients, plus the tetrahedralization over the positions.
///
/// Dynamic objects (no lightmap assignment) take their indirect light from these: evaluation
/// interpolates the coefficients at the object's position (barycentrically inside a
/// tetrahedron, nearest probe outside the hull) and evaluates the SH for the surface normal.
/// That evaluation lives in `unity-scene`; this is only the data.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LightProbes {
    /// World-space probe positions.
    pub positions: Vec<[f32; 3]>,
    /// One 27-coefficient SH record per position (channel-major, Unity's
    /// `SphericalHarmonicsL2` order: L0, L1 y/z/x, L2 xy/yz/3z²−1/xz/x²−y² per channel).
    pub coefficients: Vec<[f32; 27]>,
    /// Interpolation cells: four indices into [`LightProbes::positions`] each. Empty when
    /// the bundle carried no tetrahedralization (evaluation falls back to nearest probe).
    pub tetrahedra: Vec<[u32; 4]>,
}

impl LightProbes {
    /// Whether the data can shade anything: at least one position with a coefficient.
    pub fn is_usable(&self) -> bool {
        !self.positions.is_empty() && self.coefficients.len() >= self.positions.len()
    }

    /// How many probes carry both a position and coefficients.
    pub fn len(&self) -> usize {
        self.positions.len().min(self.coefficients.len())
    }

    /// Whether there are no usable probes.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Everything non-mesh the scene carries: lights, fog, ambient, the skybox material index into
/// [`crate::RenderScene::materials`], the baked lightmap pages and the reflection / light probes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WorldLights {
    /// Every enabled light in the bundle, in table order.
    pub lights: Vec<Light>,
    /// Index of the skybox material in [`crate::RenderScene::materials`], when the settings named one.
    pub skybox_material: Option<usize>,
    /// The scene fog.
    pub fog: Fog,
    /// The scene ambient light.
    pub ambient: Ambient,
    /// The baked lightmap atlas pages, in `m_LightmapIndex` order.
    pub lightmaps: Vec<Lightmap>,
    /// How those pages were baked.
    pub lightmap_mode: LightmapMode,
    /// Every enabled reflection probe in the bundle, in table order.
    pub reflection_probes: Vec<ReflectionProbe>,
    /// The decoded cubemaps the reflection probes sample, indexed by
    /// [`ReflectionProbe::cubemap`].
    pub cubemaps: Vec<CubeTexture>,
    /// The baked light probes for dynamic objects.
    pub light_probes: LightProbes,
    /// Authored `LODGroup`s; meshes name theirs through
    /// [`crate::model::LodAssignment`].
    pub lod_groups: Vec<LodGroup>,
    /// `LineRenderer`s.
    pub lines: Vec<Line>,
    /// `TrailRenderer`s (settings only; history is runtime state).
    pub trails: Vec<Trail>,
    /// `SpriteRenderer`s.
    pub sprites: Vec<Sprite>,
    /// `Terrain`s (heightmap surface, splat layers, trees).
    pub terrains: Vec<Terrain>,
}

impl WorldLights {
    /// Whether any light in the scene would change the shading at all.
    pub fn has_lights(&self) -> bool {
        !self.lights.is_empty()
    }

    /// The first directional light, which is what a renderer with a single key light uses; `None` when
    /// the scene has none.
    pub fn main_directional(&self) -> Option<&Light> {
        self.lights
            .iter()
            .find(|l| l.kind == LightKind::Directional)
    }

    /// Whether the scene carries any directional light at all, baked or not. A renderer
    /// uses this to tell "a world whose sun is baked" (no analytic key light) apart from
    /// "an avatar with no lights" (the viewer's fallback key light applies).
    pub fn has_directional(&self) -> bool {
        self.main_directional().is_some()
    }

    /// The directional light a renderer with one shadow map should treat as its key light:
    /// the first shadow-casting directional that still contributes direct light, else the
    /// first contributing directional. Fully baked directionals are never chosen — their
    /// direct light and shadows are already in the lightmaps, so choosing one would
    /// double-light the scene. `None` when every directional is baked or there is none.
    pub fn key_directional(&self) -> Option<&Light> {
        let contributing = self
            .lights
            .iter()
            .filter(|l| l.kind == LightKind::Directional && l.contributes_direct());
        contributing
            .clone()
            .find(|l| l.casts_shadows())
            .or_else(|| contributing.clone().next())
    }

    /// Whether the scene carries any line/trail/sprite/terrain component to draw.
    pub fn has_components(&self) -> bool {
        !self.lines.is_empty()
            || !self.trails.is_empty()
            || !self.sprites.is_empty()
            || !self.terrains.is_empty()
    }

    /// Whether any terrain surface can draw.
    pub fn has_terrains(&self) -> bool {
        self.terrains.iter().any(Terrain::is_usable)
    }

    /// Whether any lightmap page can shade a mesh.
    pub fn has_lightmaps(&self) -> bool {
        self.lightmaps.iter().any(Lightmap::is_usable)
    }

    /// The lightmap page at `index`, when it exists and is usable.
    pub fn lightmap(&self, index: usize) -> Option<&Lightmap> {
        self.lightmaps.get(index).filter(|l| l.is_usable())
    }

    /// Whether any reflection probe has a decoded cubemap to sample.
    pub fn has_reflection_probes(&self) -> bool {
        self.reflection_probes
            .iter()
            .any(|p| p.is_usable(&self.cubemaps))
    }

    /// Whether the scene carries baked light probes for dynamic objects.
    pub fn has_light_probes(&self) -> bool {
        self.light_probes.is_usable()
    }
}

/// A width curve over `0..=1`: `(time, value, in_slope, out_slope)` keys, the
/// render-scene form of Unity's serialized `AnimationCurve`. Evaluation is the
/// same cubic Hermite the asset layer performs; it is duplicated here in plain
/// arrays so the scene model carries no asset-layer types.
#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    /// Keyframes in time order.
    pub keys: Vec<[f32; 4]>,
}

impl Default for Curve {
    fn default() -> Curve {
        Curve::constant(1.0)
    }
}

impl Curve {
    /// A curve holding `value` across the whole range.
    pub fn constant(value: f32) -> Curve {
        Curve {
            keys: vec![[0.0, value, 0.0, 0.0], [1.0, value, 0.0, 0.0]],
        }
    }

    /// Evaluate at `t`, clamped to the key range (width curves are only ever
    /// sampled inside `0..=1`).
    pub fn evaluate(&self, t: f32) -> f32 {
        let (first, last) = match (self.keys.first(), self.keys.last()) {
            (Some(f), Some(l)) => (*f, *l),
            _ => return 0.0,
        };
        if self.keys.len() == 1 || t <= first[0] {
            return first[1];
        }
        if t >= last[0] {
            return last[1];
        }
        let mut seg = 0;
        while seg + 1 < self.keys.len() && self.keys[seg + 1][0] < t {
            seg += 1;
        }
        let (a, b) = (self.keys[seg], self.keys[seg + 1]);
        let dt = b[0] - a[0];
        if dt <= 0.0 {
            return b[1];
        }
        if !a[3].is_finite() || !b[2].is_finite() {
            return a[1];
        }
        let u = (t - a[0]) / dt;
        let u2 = u * u;
        let u3 = u2 * u;
        (2.0 * u3 - 3.0 * u2 + 1.0) * a[1]
            + (u3 - 2.0 * u2 + u) * dt * a[3]
            + (-2.0 * u3 + 3.0 * u2) * b[1]
            + (u3 - u2) * dt * b[2]
    }
}

/// A colour gradient over `0..=1`, the render-scene form of Unity's serialized
/// `Gradient`: colour and alpha keys interpolate independently.
#[derive(Debug, Clone, PartialEq)]
pub struct Gradient {
    /// `(time, rgb)` colour keys.
    pub color_keys: Vec<(f32, [f32; 3])>,
    /// `(time, alpha)` keys.
    pub alpha_keys: Vec<(f32, f32)>,
    /// Stepped (`GradientMode.Fixed`) instead of blended.
    pub fixed: bool,
}

impl Default for Gradient {
    fn default() -> Gradient {
        Gradient {
            color_keys: vec![(0.0, [1.0; 3]), (1.0, [1.0; 3])],
            alpha_keys: vec![(0.0, 1.0), (1.0, 1.0)],
            fixed: false,
        }
    }
}

impl Gradient {
    /// Evaluate at `t` (clamped to `0..=1`) as RGBA.
    pub fn evaluate(&self, t: f32) -> [f32; 4] {
        let t = t.clamp(0.0, 1.0);
        let rgb = sample_gradient_keys(&self.color_keys, t, self.fixed);
        let a = sample_gradient_keys(
            &self
                .alpha_keys
                .iter()
                .map(|(time, a)| (*time, [*a, 0.0, 0.0]))
                .collect::<Vec<_>>(),
            t,
            self.fixed,
        );
        [rgb[0], rgb[1], rgb[2], a[0]]
    }
}

fn sample_gradient_keys(keys: &[(f32, [f32; 3])], t: f32, fixed: bool) -> [f32; 3] {
    let (first, last) = match (keys.first(), keys.last()) {
        (Some(f), Some(l)) => (*f, *l),
        _ => return [1.0; 3],
    };
    if keys.len() == 1 || t <= first.0 {
        return first.1;
    }
    if t >= last.0 {
        return last.1;
    }
    let mut seg = 0;
    while seg + 1 < keys.len() && keys[seg + 1].0 < t {
        seg += 1;
    }
    let (a, b) = (keys[seg], keys[seg + 1]);
    if fixed {
        return a.1;
    }
    let span = b.0 - a.0;
    let u = if span > 0.0 { (t - a.0) / span } else { 1.0 };
    [
        a.1[0] + (b.1[0] - a.1[0]) * u,
        a.1[1] + (b.1[1] - a.1[1]) * u,
        a.1[2] + (b.1[2] - a.1[2]) * u,
    ]
}

/// How a [`LodGroup`] switches levels (Unity `LODFadeMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LodFadeMode {
    /// Instant switch.
    #[default]
    None,
    /// Adjacent levels cross-fade (dithered for opaque surfaces).
    CrossFade,
    /// SpeedTree cross-fade; rendered as [`Self::CrossFade`] here.
    SpeedTree,
}

impl LodFadeMode {
    /// Map Unity's serialized `m_FadeMode`.
    pub fn from_unity(value: i32) -> LodFadeMode {
        use unity_asset_model::classes::lod_group::fade_mode;
        match value {
            fade_mode::CROSS_FADE => LodFadeMode::CrossFade,
            fade_mode::SPEED_TREE => LodFadeMode::SpeedTree,
            _ => LodFadeMode::None,
        }
    }

    /// Whether levels blend instead of switching instantly.
    pub fn cross_fades(self) -> bool {
        matches!(self, LodFadeMode::CrossFade | LodFadeMode::SpeedTree)
    }
}

/// One level of a [`LodGroup`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LodLevel {
    /// The level is chosen while the group's screen-height fraction is at
    /// least this (the last level's value is the cull threshold).
    pub screen_relative_height: f32,
    /// Cross-fade band as a fraction of the transition height.
    pub fade_transition_width: f32,
}

/// A `LODGroup`: authored levels of detail over meshes tagged with
/// [`crate::model::LodAssignment`]. The renderer asks `unity-scene` which level
/// a camera sees and draws only that level's meshes; this is only the data.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LodGroup {
    /// World-space reference point screen height is measured from.
    pub center: [f32; 3],
    /// World-space radius of the group (half its size, or the member bounds).
    pub radius: f32,
    /// Levels, highest detail first.
    pub levels: Vec<LodLevel>,
    /// How levels switch.
    pub fade_mode: LodFadeMode,
    /// `m_AnimateCrossFading` (time-based fade; the renderer fades by screen
    /// height, which is the same band without the clock).
    pub animate_cross_fading: bool,
}

/// Ribbon alignment (Unity `LineAlignment`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RibbonAlignment {
    /// Face the camera.
    #[default]
    View,
    /// Lie in the transform's XY plane.
    TransformZ,
    /// Built in local space (rendered as [`Self::TransformZ`]).
    Local,
}

impl RibbonAlignment {
    /// Map Unity's serialized `alignment`.
    pub fn from_unity(value: i32) -> RibbonAlignment {
        use unity_asset_model::classes::ribbon::line_alignment;
        match value {
            line_alignment::TRANSFORM_Z => RibbonAlignment::TransformZ,
            line_alignment::LOCAL => RibbonAlignment::Local,
            _ => RibbonAlignment::View,
        }
    }
}

/// Ribbon texture mapping (Unity `LineTextureMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RibbonTextureMode {
    /// `u` runs `0..=1` along the whole ribbon.
    #[default]
    Stretch,
    /// `u` repeats by length.
    Tile,
    /// `u` distributed evenly per segment.
    DistributePerSegment,
    /// The texture repeats on every segment.
    RepeatPerSegment,
    /// `u` by length, stable under edits (rendered as [`Self::Tile`]).
    Static,
}

impl RibbonTextureMode {
    /// Map Unity's serialized `textureMode`.
    pub fn from_unity(value: i32) -> RibbonTextureMode {
        use unity_asset_model::classes::ribbon::line_texture_mode;
        match value {
            line_texture_mode::TILE => RibbonTextureMode::Tile,
            line_texture_mode::DISTRIBUTE_PER_SEGMENT => RibbonTextureMode::DistributePerSegment,
            line_texture_mode::REPEAT_PER_SEGMENT => RibbonTextureMode::RepeatPerSegment,
            line_texture_mode::STATIC => RibbonTextureMode::Static,
            _ => RibbonTextureMode::Stretch,
        }
    }
}

/// A `LineRenderer`: a ribbon through fixed points. Evaluation (the
/// camera-facing geometry) lives in `unity-scene`; this is the data.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// The points, world-space when `use_world_space`, else transform-local.
    pub positions: Vec<[f32; 3]>,
    /// Whether `positions` are already world-space.
    pub use_world_space: bool,
    /// Connect the last point back to the first.
    pub loop_: bool,
    /// Width along the line.
    pub width_curve: Curve,
    /// Overall width multiplier.
    pub width_multiplier: f32,
    /// Vertex colour along the line.
    pub gradient: Gradient,
    /// Ribbon alignment.
    pub alignment: RibbonAlignment,
    /// Texture mapping.
    pub texture_mode: RibbonTextureMode,
    /// Texture scale (`u` repeat factor, `v` scale).
    pub texture_scale: [f32; 2],
    /// Corner smoothing vertices (approximated by miter joins).
    pub num_corner_vertices: i32,
    /// End-cap vertices (approximated by extending the ends).
    pub num_cap_vertices: i32,
    /// Index into [`crate::RenderScene::materials`].
    pub material: usize,
    /// Material tint, multiplied into the vertex colour at evaluation.
    pub tint: [f32; 4],
    /// Local-to-world matrix of the owning transform.
    pub transform: crate::math::Mat4,
}

impl Default for Line {
    fn default() -> Line {
        Line {
            positions: Vec::new(),
            use_world_space: true,
            loop_: false,
            width_curve: Curve::default(),
            width_multiplier: 1.0,
            gradient: Gradient::default(),
            alignment: RibbonAlignment::default(),
            texture_mode: RibbonTextureMode::default(),
            texture_scale: [1.0, 1.0],
            num_corner_vertices: 0,
            num_cap_vertices: 0,
            material: 0,
            tint: [1.0; 4],
            transform: crate::math::Mat4::identity(),
        }
    }
}

/// One recorded point of a trail's history, supplied by the caller at runtime
/// (a loaded scene starts with none: a static world has no motion history).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrailPoint {
    /// World-space position when recorded.
    pub position: [f32; 3],
    /// Age in seconds (0 at the head/emitter, growing toward the tail).
    pub age: f32,
}

/// A `TrailRenderer`: ribbon settings plus the emitter transform. The history
/// itself is runtime state the renderer is fed (`set_trail_history`), so a
/// freshly loaded trail draws nothing until points are supplied.
#[derive(Debug, Clone, PartialEq)]
pub struct Trail {
    /// How long a point lives, in seconds.
    pub time: f32,
    /// A new point is recorded only after moving this far.
    pub min_vertex_distance: f32,
    /// Whether the emitter records new points.
    pub emitting: bool,
    /// Width from head to tail.
    pub width_curve: Curve,
    /// Overall width multiplier.
    pub width_multiplier: f32,
    /// Vertex colour from head to tail.
    pub gradient: Gradient,
    /// Ribbon alignment.
    pub alignment: RibbonAlignment,
    /// Texture mapping.
    pub texture_mode: RibbonTextureMode,
    /// Texture scale.
    pub texture_scale: [f32; 2],
    /// Corner smoothing vertices (approximated by miter joins).
    pub num_corner_vertices: i32,
    /// End-cap vertices (approximated by extending the ends).
    pub num_cap_vertices: i32,
    /// Index into [`crate::RenderScene::materials`].
    pub material: usize,
    /// Material tint, multiplied into the vertex colour at evaluation.
    pub tint: [f32; 4],
    /// Local-to-world matrix of the emitter transform (its translation is the
    /// head position a caller seeds history from).
    pub transform: crate::math::Mat4,
}

impl Default for Trail {
    fn default() -> Trail {
        Trail {
            time: 5.0,
            min_vertex_distance: 0.1,
            emitting: true,
            width_curve: Curve::default(),
            width_multiplier: 1.0,
            gradient: Gradient::default(),
            alignment: RibbonAlignment::default(),
            texture_mode: RibbonTextureMode::default(),
            texture_scale: [1.0, 1.0],
            num_corner_vertices: 0,
            num_cap_vertices: 0,
            material: 0,
            tint: [1.0; 4],
            transform: crate::math::Mat4::identity(),
        }
    }
}

/// Sprite draw mode (Unity `SpriteDrawMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpriteDrawMode {
    /// Scale with the transform at the sprite's own size.
    #[default]
    Simple,
    /// 9-slice to [`Sprite::size`].
    Sliced,
    /// Tile to [`Sprite::size`].
    Tiled,
}

impl SpriteDrawMode {
    /// Map Unity's serialized `m_DrawMode`.
    pub fn from_unity(value: i32) -> SpriteDrawMode {
        use unity_asset_model::classes::sprite_renderer::draw_mode;
        match value {
            draw_mode::SLICED => SpriteDrawMode::Sliced,
            draw_mode::TILED => SpriteDrawMode::Tiled,
            _ => SpriteDrawMode::Simple,
        }
    }
}

/// A `SpriteRenderer`: a sprite quad in the transform's XY plane.
#[derive(Debug, Clone, PartialEq)]
pub struct Sprite {
    /// Local-to-world matrix (the quad faces local +Z, as Unity orients it).
    pub transform: crate::math::Mat4,
    /// Tint (`m_Color` times the material tint).
    pub color: [f32; 4],
    /// Mirror horizontally.
    pub flip_x: bool,
    /// Mirror vertically.
    pub flip_y: bool,
    /// Draw mode.
    pub draw_mode: SpriteDrawMode,
    /// World size for sliced/tiled modes.
    pub size: [f32; 2],
    /// Adaptive tiling threshold.
    pub adaptive_mode_threshold: f32,
    /// Sorting order within the transparent pass.
    pub sorting_order: i32,
    /// Index into [`crate::RenderScene::textures`], when decoded.
    pub texture: Option<usize>,
    /// UV bounds inside the texture (bottom-left origin, as Unity stores them).
    pub uv_min: [f32; 2],
    pub uv_max: [f32; 2],
    /// The sprite's size in world units (pixels / pixels-per-unit).
    pub sprite_size: [f32; 2],
    /// Normalized pivot.
    pub pivot: [f32; 2],
    /// 9-slice border in world units `[left, bottom, right, top]`.
    pub border: [f32; 4],
    /// Index into [`crate::RenderScene::materials`].
    pub material: usize,
}

impl Default for Sprite {
    fn default() -> Sprite {
        Sprite {
            transform: crate::math::Mat4::identity(),
            color: [1.0; 4],
            flip_x: false,
            flip_y: false,
            draw_mode: SpriteDrawMode::default(),
            size: [1.0, 1.0],
            adaptive_mode_threshold: 0.5,
            sorting_order: 0,
            texture: None,
            uv_min: [0.0, 0.0],
            uv_max: [1.0, 1.0],
            sprite_size: [1.0, 1.0],
            pivot: [0.5, 0.5],
            border: [0.0; 4],
            material: 0,
        }
    }
}

/// One splat layer of a [`Terrain`]: the textures and surface parameters one
/// alpha-map channel blends in. Texture indices are into
/// [`crate::RenderScene::textures`]; a missing texture is the renderer's
/// flat fallback (white diffuse, flat normal, white mask).
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainLayer {
    /// Diffuse (base colour) texture.
    pub diffuse: Option<usize>,
    /// Normal map.
    pub normal: Option<usize>,
    /// Mask map (R metallic, G occlusion, B height, A smoothness).
    pub mask: Option<usize>,
    /// World units one texture repeat covers (`m_TileSize`).
    pub tile_size: [f32; 2],
    /// Texture offset in repeats (`m_TileOffset`).
    pub tile_offset: [f32; 2],
    /// Specular colour (`m_Specular`), the dielectric F0 of the layer.
    pub specular: [f32; 4],
    /// Smoothness factor.
    pub smoothness: f32,
    /// Metallic factor.
    pub metallic: f32,
    /// Normal-map strength.
    pub normal_scale: f32,
}

impl Default for TerrainLayer {
    fn default() -> TerrainLayer {
        TerrainLayer {
            diffuse: None,
            normal: None,
            mask: None,
            tile_size: [15.0, 15.0],
            tile_offset: [0.0, 0.0],
            specular: [0.04, 0.04, 0.04, 1.0],
            smoothness: 0.0,
            metallic: 0.0,
            normal_scale: 1.0,
        }
    }
}

/// The height samples of a [`Terrain`]: a square grid, normalised to
/// `0..=1`, row-major with `x` varying fastest (row 0 is the `z = 0` edge).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TerrainHeightmap {
    /// Samples per side.
    pub resolution: u32,
    /// `x`/`z`: world size of one sample step; `y`: the whole height range.
    pub scale: [f32; 3],
    /// `resolution * resolution` normalised samples.
    pub heights: Vec<f32>,
}

impl TerrainHeightmap {
    /// Whether the grid can build a mesh (at least 2x2, fully populated).
    pub fn is_usable(&self) -> bool {
        self.resolution >= 2
            && self.heights.len() == (self.resolution as usize) * (self.resolution as usize)
    }

    /// The terrain's world size `(width, height range, length)`.
    pub fn size(&self) -> [f32; 3] {
        let steps = self.resolution.saturating_sub(1) as f32;
        [self.scale[0] * steps, self.scale[1], self.scale[2] * steps]
    }

    /// The normalised height at grid sample `(x, z)`, clamped to the grid.
    pub fn sample(&self, x: i32, z: i32) -> f32 {
        if self.resolution == 0 {
            return 0.0;
        }
        let res = self.resolution as i32;
        let x = x.clamp(0, res - 1) as usize;
        let z = z.clamp(0, res - 1) as usize;
        self.heights
            .get(z * self.resolution as usize + x)
            .copied()
            .unwrap_or(0.0)
    }

    /// The normalised height at normalised terrain coordinates `(u, v)`,
    /// bilinearly interpolated and clamped to the terrain.
    pub fn sample_uv(&self, u: f32, v: f32) -> f32 {
        if self.resolution < 2 {
            return self.sample(0, 0);
        }
        let steps = (self.resolution - 1) as f32;
        let x = (u.clamp(0.0, 1.0) * steps).min(steps);
        let z = (v.clamp(0.0, 1.0) * steps).min(steps);
        let (x0, z0) = (x.floor() as i32, z.floor() as i32);
        let (fx, fz) = (x - x0 as f32, z - z0 as f32);
        let a = self.sample(x0, z0);
        let b = self.sample(x0 + 1, z0);
        let c = self.sample(x0, z0 + 1);
        let d = self.sample(x0 + 1, z0 + 1);
        (a * (1.0 - fx) + b * fx) * (1.0 - fz) + (c * (1.0 - fx) + d * fx) * fz
    }
}

/// One drawable part of a tree prototype: a mesh of the prototype prefab,
/// in the prefab root's local space. The vertex stream is the render
/// scene's usual interleaved `position, normal, tangent, uv` (11 floats).
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainTreePart {
    /// Interleaved vertex stream (11 floats per vertex).
    pub vertex_data: Vec<f32>,
    /// Vertex count.
    pub vertex_count: u32,
    /// Index buffer.
    pub indices: Vec<u32>,
    /// Material slots (indices into [`crate::RenderScene::materials`]).
    pub submeshes: Vec<crate::model::SubMesh>,
    /// The part's transform inside the prototype prefab.
    pub transform: crate::math::Mat4,
    /// Second UV set, empty when the mesh has none.
    pub uv2: Vec<[f32; 2]>,
}

/// One tree prototype: the prefab parts every instance of this kind draws.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TerrainTreePrototype {
    /// The prefab's drawable parts (highest LOD level only, when the prefab
    /// carries an `LODGroup`).
    pub parts: Vec<TerrainTreePart>,
    /// Wind bend amount (`m_BendFactor`; not evaluated yet).
    pub bend_factor: f32,
}

impl TerrainTreePrototype {
    /// Whether any part can draw.
    pub fn is_usable(&self) -> bool {
        self.parts
            .iter()
            .any(|p| p.vertex_count > 0 && !p.indices.is_empty())
    }
}

/// One placed tree.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainTreeInstance {
    /// Normalised terrain coordinates (`x`/`z` across the terrain, `y` the
    /// normalised height there).
    pub position: [f32; 3],
    /// Yaw in radians.
    pub rotation: f32,
    /// Width (x/z) scale.
    pub width_scale: f32,
    /// Height (y) scale.
    pub height_scale: f32,
    /// Instance colour.
    pub color: [f32; 4],
    /// Index into [`Terrain::tree_prototypes`].
    pub prototype: usize,
}

impl Default for TerrainTreeInstance {
    fn default() -> TerrainTreeInstance {
        TerrainTreeInstance {
            position: [0.0; 3],
            rotation: 0.0,
            width_scale: 1.0,
            height_scale: 1.0,
            color: [1.0; 4],
            prototype: 0,
        }
    }
}

/// One detail (grass) prototype, parsed but not yet evaluated: the painted
/// patch data stays in the asset layer until grass rendering lands, so this
/// is the definition a future evaluator will consume.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainDetailPrototype {
    /// Grass texture index into [`crate::RenderScene::textures`].
    pub texture: Option<usize>,
    /// Whether the prototype is a mesh prefab instead of a texture.
    pub use_prototype_mesh: bool,
    /// Size ranges (`m_MinWidth` etc.).
    pub min_width: f32,
    /// See `min_width`.
    pub max_width: f32,
    /// See `min_width`.
    pub min_height: f32,
    /// See `min_width`.
    pub max_height: f32,
    /// Healthy / dry colours.
    pub healthy_color: [f32; 4],
    /// See `healthy_color`.
    pub dry_color: [f32; 4],
    /// Unity `DetailRenderMode` (0 billboard, 1 grass, 2 vertex-lit mesh).
    pub render_mode: i32,
}

impl Default for TerrainDetailPrototype {
    fn default() -> TerrainDetailPrototype {
        TerrainDetailPrototype {
            texture: None,
            use_prototype_mesh: false,
            min_width: 1.0,
            max_width: 2.0,
            min_height: 1.0,
            max_height: 2.0,
            healthy_color: [1.0; 4],
            dry_color: [1.0; 4],
            render_mode: 0,
        }
    }
}

/// A `Terrain`: a heightmap surface with splat-blended layers, instanced
/// trees and (parsed-only) detail prototypes. Evaluation (mesh generation,
/// tree placement) lives in `unity-scene`; this is only the data.
#[derive(Debug, Clone, PartialEq)]
pub struct Terrain {
    /// Local-to-world matrix of the terrain's transform. The heightmap
    /// surface spans local `(0, 0, 0)` to [`TerrainHeightmap::size`].
    pub transform: crate::math::Mat4,
    /// The height grid.
    pub heightmap: TerrainHeightmap,
    /// Splat layers, in alpha-channel order.
    pub layers: Vec<TerrainLayer>,
    /// Alpha (splat) map texture indices, one RGBA texture per four layers.
    pub alpha_maps: Vec<usize>,
    /// Alpha-map resolution in texels (0 when unknown).
    pub alphamap_resolution: u32,
    /// Tree prototypes instances reference.
    pub tree_prototypes: Vec<TerrainTreePrototype>,
    /// Placed trees.
    pub trees: Vec<TerrainTreeInstance>,
    /// Detail prototypes (parsed only; grass is not drawn yet).
    pub detail_prototypes: Vec<TerrainDetailPrototype>,
    /// `m_DrawHeightmap`.
    pub draw_heightmap: bool,
    /// `m_DrawTreesAndFoliage`.
    pub draw_trees: bool,
    /// Whether the terrain casts into the shadow map.
    pub casts_shadow: bool,
    /// Trees draw within this distance (`m_TreeDistance`; 0 = unlimited).
    pub tree_distance: f32,
    /// Past this distance Unity swaps trees for billboards
    /// (`m_TreeBillboardDistance`); billboards are not drawn yet, the mesh
    /// keeps drawing until `tree_distance`.
    pub tree_billboard_distance: f32,
    /// Detail draw distance (`m_DetailObjectDistance`).
    pub detail_distance: f32,
    /// Basemap distance (`m_SplatMapDistance`); the basemap itself is
    /// generated by Unity at runtime and is not in the bundle, so the splat
    /// blend draws at every distance.
    pub basemap_distance: f32,
    /// The baked-lightmap page this terrain samples, when lightmapped.
    pub lightmap: Option<crate::model::LightmapAssignment>,
    /// The custom material template's index, when the terrain named one
    /// (kept for information; the splat shader draws the surface).
    pub material: Option<usize>,
}

impl Default for Terrain {
    fn default() -> Terrain {
        Terrain {
            transform: crate::math::Mat4::identity(),
            heightmap: TerrainHeightmap::default(),
            layers: Vec::new(),
            alpha_maps: Vec::new(),
            alphamap_resolution: 0,
            tree_prototypes: Vec::new(),
            trees: Vec::new(),
            detail_prototypes: Vec::new(),
            draw_heightmap: true,
            draw_trees: true,
            casts_shadow: true,
            tree_distance: 0.0,
            tree_billboard_distance: 0.0,
            detail_distance: 0.0,
            basemap_distance: 0.0,
            lightmap: None,
            material: None,
        }
    }
}

impl Terrain {
    /// Whether the heightmap surface can draw.
    pub fn is_usable(&self) -> bool {
        self.draw_heightmap && self.heightmap.is_usable()
    }

    /// How many splat passes the surface needs (four layers per pass, at
    /// least one so an unlayered terrain still draws its shape).
    pub fn splat_passes(&self) -> usize {
        self.layers.len().div_ceil(4).max(1)
    }

    /// The world-space axis-aligned bounds of the heightmap surface.
    pub fn world_bounds(&self) -> ([f32; 3], [f32; 3]) {
        let size = self.heightmap.size();
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for corner in 0..8 {
            let local = [
                if corner & 1 == 0 { 0.0 } else { size[0] },
                if corner & 2 == 0 { 0.0 } else { size[1] },
                if corner & 4 == 0 { 0.0 } else { size[2] },
            ];
            let world = self.transform.transform_point(local);
            for k in 0..3 {
                min[k] = min[k].min(world[k]);
                max[k] = max[k].max(world[k]);
            }
        }
        (min, max)
    }

    /// The local-space position of normalised terrain coordinates
    /// `(u, v)` on the surface.
    pub fn local_position(&self, u: f32, v: f32) -> [f32; 3] {
        let size = self.heightmap.size();
        [
            u.clamp(0.0, 1.0) * size[0],
            self.heightmap.sample_uv(u, v) * size[1],
            v.clamp(0.0, 1.0) * size[2],
        ]
    }
}

#[cfg(test)]
mod terrain_tests {
    use super::{Terrain, TerrainHeightmap, TerrainLayer};

    fn heightmap() -> TerrainHeightmap {
        TerrainHeightmap {
            resolution: 3,
            scale: [2.0, 10.0, 3.0],
            heights: vec![0.0, 0.5, 1.0, 0.5, 1.0, 0.5, 1.0, 0.5, 0.0],
        }
    }

    #[test]
    fn heightmap_size_sampling_and_usability() {
        let map = heightmap();
        assert!(map.is_usable());
        assert_eq!(map.size(), [4.0, 10.0, 6.0]);
        assert_eq!(map.sample(1, 1), 1.0);
        assert_eq!(map.sample(-9, 99), 1.0, "clamped to the corner");
        assert_eq!(map.sample_uv(0.5, 0.5), 1.0);
        assert_eq!(map.sample_uv(0.25, 0.0), 0.25, "bilinear between samples");
        assert!(!TerrainHeightmap::default().is_usable());
        let mut truncated = heightmap();
        truncated.heights.pop();
        assert!(!truncated.is_usable());
    }

    #[test]
    fn terrain_passes_bounds_and_surface_position() {
        let mut terrain = Terrain {
            heightmap: heightmap(),
            ..Default::default()
        };
        assert!(terrain.is_usable());
        assert_eq!(terrain.splat_passes(), 1, "no layers still draws once");
        terrain.layers = vec![TerrainLayer::default(); 9];
        assert_eq!(terrain.splat_passes(), 3, "four layers per pass");
        assert_eq!(terrain.world_bounds(), ([0.0, 0.0, 0.0], [4.0, 10.0, 6.0]));
        assert_eq!(terrain.local_position(0.5, 0.5), [2.0, 10.0, 3.0]);
        terrain.draw_heightmap = false;
        assert!(!terrain.is_usable());
    }
}

#[cfg(test)]
mod lightmap_tests {
    use super::{
        Light, LightBakeMode, LightKind, LightShadowSettings, Lightmap, LightmapMode, ShadowType,
        WorldLights,
    };

    fn directional(bake_mode: LightBakeMode, shadow_type: ShadowType) -> Light {
        Light {
            kind: LightKind::Directional,
            color: [1.0, 1.0, 1.0, 1.0],
            intensity: 1.0,
            range: 0.0,
            spot_angle_deg: 0.0,
            inner_spot_angle_deg: 0.0,
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            shadow: LightShadowSettings {
                shadow_type,
                ..Default::default()
            },
            bake_mode,
        }
    }

    #[test]
    fn bake_modes_map_from_unity_and_only_baked_drops_direct_light() {
        assert_eq!(
            LightBakeMode::from_unity(Some(1)),
            LightBakeMode::Mixed,
            "m_Lightmapping 1 is mixed"
        );
        assert_eq!(LightBakeMode::from_unity(Some(2)), LightBakeMode::Baked);
        assert_eq!(LightBakeMode::from_unity(Some(4)), LightBakeMode::Realtime);
        // Missing (older Unity) and unknown values keep the pre-lightmapping behaviour.
        assert_eq!(LightBakeMode::from_unity(None), LightBakeMode::Realtime);
        assert_eq!(LightBakeMode::from_unity(Some(9)), LightBakeMode::Realtime);
        assert!(!LightBakeMode::Baked.contributes_direct());
        assert!(LightBakeMode::Mixed.contributes_direct());
        assert!(LightBakeMode::Realtime.contributes_direct());
    }

    #[test]
    fn shadow_settings_need_a_type_and_strength_to_cast() {
        assert_eq!(ShadowType::from_unity(0), ShadowType::None);
        assert_eq!(ShadowType::from_unity(1), ShadowType::Hard);
        assert_eq!(ShadowType::from_unity(2), ShadowType::Soft);
        assert_eq!(ShadowType::from_unity(7), ShadowType::None);
        let mut settings = LightShadowSettings {
            shadow_type: ShadowType::Soft,
            ..Default::default()
        };
        assert!(settings.casts());
        settings.strength = 0.0;
        assert!(!settings.casts(), "zero strength casts nothing visible");
        // Resolution: custom wins, presets map, -1 inherits.
        settings.custom_resolution = 768;
        assert_eq!(settings.requested_resolution(), Some(768));
        settings.custom_resolution = -1;
        settings.resolution = 2;
        assert_eq!(settings.requested_resolution(), Some(2048));
        settings.resolution = -1;
        assert_eq!(settings.requested_resolution(), None);
    }

    #[test]
    fn the_key_directional_prefers_a_shadow_caster_and_never_a_baked_light() {
        // A baked sun alone: no key light, so the renderer adds no analytic direct light
        // on top of the lightmaps (the double-lighting case).
        let mut world = WorldLights::default();
        world
            .lights
            .push(directional(LightBakeMode::Baked, ShadowType::Soft));
        assert!(world.has_directional());
        assert!(world.key_directional().is_none());

        // A realtime directional without shadows plus a mixed one with shadows: the mixed
        // light is the key (it owns the shadow map), the other stays an extra light.
        world
            .lights
            .push(directional(LightBakeMode::Realtime, ShadowType::None));
        world
            .lights
            .push(directional(LightBakeMode::Mixed, ShadowType::Hard));
        let key = world.key_directional().expect("a key light");
        assert_eq!(key.bake_mode, LightBakeMode::Mixed);
        assert!(key.casts_shadows());

        // With no shadow caster at all the first contributing directional is the key.
        let mut world = WorldLights::default();
        world
            .lights
            .push(directional(LightBakeMode::Realtime, ShadowType::None));
        assert_eq!(
            world.key_directional().map(|l| l.bake_mode),
            Some(LightBakeMode::Realtime)
        );
        assert!(!WorldLights::default().has_directional());
    }

    #[test]
    fn modes_map_from_unity_and_unknowns_degrade_to_colour_only() {
        assert_eq!(LightmapMode::from_unity(0), LightmapMode::NonDirectional);
        assert_eq!(
            LightmapMode::from_unity(1),
            LightmapMode::CombinedDirectional
        );
        assert_eq!(LightmapMode::from_unity(7), LightmapMode::NonDirectional);
        assert!(!LightmapMode::NonDirectional.is_directional());
        assert!(LightmapMode::CombinedDirectional.is_directional());
        assert_eq!(LightmapMode::default(), LightmapMode::NonDirectional);
    }

    #[test]
    fn only_pages_with_a_colour_texture_are_usable() {
        let mut world = WorldLights::default();
        assert!(!world.has_lightmaps());
        world.lightmaps.push(Lightmap::default());
        assert!(!world.has_lightmaps());
        assert!(world.lightmap(0).is_none());
        world.lightmaps.push(Lightmap {
            color_texture: Some(3),
            ..Default::default()
        });
        assert!(world.has_lightmaps());
        assert_eq!(world.lightmap(1).map(|l| l.color_texture), Some(Some(3)));
        assert!(world.lightmap(2).is_none());
    }
}

#[cfg(test)]
mod probe_tests {
    use super::{CubeTexture, LightProbes, ReflectionProbe, WorldLights};

    fn cubemap(size: u32) -> CubeTexture {
        CubeTexture {
            size,
            data: vec![255; (size * size * 4 * 6) as usize],
            srgb: true,
            name: "probe".into(),
        }
    }

    #[test]
    fn a_cubemap_needs_all_six_faces() {
        assert!(cubemap(2).is_usable());
        assert_eq!(cubemap(2).face(5).map(<[u8]>::len), Some(16));
        assert!(cubemap(2).face(6).is_none());
        let mut short = cubemap(2);
        short.data.truncate(20);
        assert!(!short.is_usable());
        assert!(!CubeTexture::default().is_usable());
    }

    #[test]
    fn the_influence_box_is_centred_on_position_plus_offset() {
        let probe = ReflectionProbe {
            position: [1.0, 2.0, 3.0],
            box_size: [10.0, 4.0, 6.0],
            box_offset: [0.0, 1.0, 0.0],
            ..Default::default()
        };
        assert_eq!(probe.box_center(), [1.0, 3.0, 3.0]);
        assert_eq!(probe.box_min(), [-4.0, 1.0, 0.0]);
        assert_eq!(probe.box_max(), [6.0, 5.0, 6.0]);
        assert!(probe.contains([6.0, 5.0, 6.0]));
        assert!(!probe.contains([6.1, 3.0, 3.0]));
        assert_eq!(probe.distance_to_box([1.0, 3.0, 3.0]), 0.0);
        assert_eq!(probe.distance_to_box([9.0, 3.0, 3.0]), 3.0);
        assert_eq!(probe.box_volume(), 240.0);
    }

    #[test]
    fn only_probes_with_a_decoded_cubemap_are_usable() {
        let mut world = WorldLights::default();
        assert!(!world.has_reflection_probes());
        assert!(!world.has_light_probes());
        world.reflection_probes.push(ReflectionProbe::default());
        assert!(!world.has_reflection_probes(), "no cubemap decoded yet");
        world.cubemaps.push(cubemap(1));
        world.reflection_probes[0].cubemap = Some(0);
        assert!(world.has_reflection_probes());
        world.light_probes = LightProbes {
            positions: vec![[0.0; 3]],
            coefficients: vec![[0.0; 27]],
            tetrahedra: Vec::new(),
        };
        assert!(world.has_light_probes());
        assert_eq!(world.light_probes.len(), 1);
    }
}
