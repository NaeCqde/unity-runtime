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
    /// `m_ShadowRadius` (point/spot soft shadows), in world units; the renderer
    /// widens the PCF tap spacing by it at the receiver.
    pub radius: f32,
    /// `m_ShadowAngle` (directional soft shadows), in degrees; the renderer
    /// widens the cascade PCF tap spacing by it.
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

/// How a [`Skybox`] gets its colour per view direction.
#[derive(Debug, Clone, PartialEq)]
pub enum SkyboxKind {
    /// Sample a cubemap from [`WorldLights::cubemaps`] by direction.
    Cubemap {
        /// Index into [`WorldLights::cubemaps`].
        cubemap: usize,
    },
    /// Six 2D face textures, in cubemap face order `+X, -X, +Y, -Y, +Z,
    /// -Z`; a missing face falls back to the tint. Indices are into
    /// [`crate::RenderScene::textures`].
    SixSided {
        /// One texture index per face, when it decoded.
        faces: [Option<usize>; 6],
    },
    /// Sample an equirectangular (panoramic) texture by direction.
    Panoramic {
        /// Index into [`crate::RenderScene::textures`].
        texture: usize,
    },
    /// Unity's procedural sky: an analytic gradient from
    /// [`Skybox::sky_color`] through the horizon to
    /// [`Skybox::ground_color`], thickened by
    /// [`Skybox::atmosphere_thickness`], with a sun disc toward the key
    /// directional light.
    Procedural,
    /// A vertical gradient through sky / horizon / ground colours (the
    /// fallback for custom skybox shaders this loader cannot reproduce).
    Gradient,
}

/// The scene background: the skybox material `RenderSettings` named,
/// resolved into the textures it samples and the parameters it shades
/// with. The renderer draws it as a fullscreen background pass (one
/// triangle, depth-write off) before the world geometry, so it appears in
/// the main view, in planar-mirror reflections and under post-processing
/// (it renders into the same HDR target the world does) at every quality
/// tier — the pass is a single texture fetch or a few ALU ops per pixel.
#[derive(Debug, Clone, PartialEq)]
pub struct Skybox {
    /// How the background colour is produced.
    pub kind: SkyboxKind,
    /// Multiplied over the sampled/computed sky (linear RGBA).
    pub tint: [f32; 4],
    /// Exposure multiplier (1 = unchanged).
    pub exposure: f32,
    /// Rotation around the vertical axis, in radians.
    pub rotation: f32,
    /// Zenith colour (procedural / gradient skies), linear RGBA.
    pub sky_color: [f32; 4],
    /// Horizon colour (gradient skies), linear RGBA.
    pub horizon_color: [f32; 4],
    /// Ground / nadir colour (procedural / gradient skies), linear RGBA.
    pub ground_color: [f32; 4],
    /// Procedural atmosphere thickness (0..5, default 1).
    pub atmosphere_thickness: f32,
    /// Procedural sun-disc size (default 0.04).
    pub sun_size: f32,
    /// Procedural sun-disc convergence (default 5).
    pub sun_size_convergence: f32,
}

impl Default for Skybox {
    fn default() -> Skybox {
        Skybox {
            kind: SkyboxKind::Gradient,
            tint: [1.0; 4],
            exposure: 1.0,
            rotation: 0.0,
            sky_color: [0.5, 0.5, 0.5, 1.0],
            horizon_color: [0.5, 0.5, 0.5, 1.0],
            ground_color: [0.37, 0.35, 0.34, 1.0],
            atmosphere_thickness: 1.0,
            sun_size: 0.04,
            sun_size_convergence: 5.0,
        }
    }
}

impl Skybox {
    /// Whether this skybox can draw against `cubemaps`: a cubemap sky
    /// needs its cubemap decoded; every other kind shades from its own
    /// parameters (a six-sided sky with missing faces still draws, with
    /// the tint on those faces).
    pub fn is_usable(&self, cubemaps: &[CubeTexture]) -> bool {
        match self.kind {
            SkyboxKind::Cubemap { cubemap } => {
                cubemaps.get(cubemap).is_some_and(CubeTexture::is_usable)
            }
            _ => true,
        }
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
    /// The resolved skybox background, when the settings named a skybox
    /// material the loader could interpret (see [`Skybox`]).
    pub skybox: Option<Skybox>,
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
    /// `ParticleSystem`s (settings; the simulation is evaluated per frame).
    pub particles: Vec<ParticleSystem>,
    /// The authored post-processing (bloom / tonemapping / vignette) of the
    /// winning global volume, when the world carried one.
    pub post_process: Option<PostProcess>,
    /// Planar mirrors (see [`Mirror`]). Unity has no built-in planar-mirror
    /// component a generic loader could detect — realtime reflection probes
    /// are cubemaps, and the mirrors worlds actually use are script
    /// components (VRChat's `VRCMirrorReflection`, community mirror
    /// scripts) whose meaning is application-specific — so the loader
    /// never fills this in by guessing from material or component names.
    /// A caller that understands those components (the future
    /// `vrc-render` crate for VRChat) translates them into [`Mirror`]s
    /// here, or adds them at runtime through the renderer's scene API;
    /// everything downstream of this list is generic planar reflection.
    pub mirrors: Vec<Mirror>,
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

    /// Whether the scene carries any line/trail/sprite/terrain/particle
    /// component to draw.
    pub fn has_components(&self) -> bool {
        !self.lines.is_empty()
            || !self.trails.is_empty()
            || !self.sprites.is_empty()
            || !self.terrains.is_empty()
            || !self.particles.is_empty()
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

    /// Whether the world authored post-processing that would change any
    /// pixel (see [`PostProcess::is_effective`]).
    pub fn has_post_process(&self) -> bool {
        self.post_process.is_some_and(|post| post.is_effective())
    }

    /// Whether the scene carries a skybox background that can draw.
    pub fn has_skybox(&self) -> bool {
        self.skybox
            .as_ref()
            .is_some_and(|sky| sky.is_usable(&self.cubemaps))
    }

    /// Whether the scene carries any enabled, usable planar mirror.
    pub fn has_mirrors(&self) -> bool {
        self.mirrors.iter().any(|m| m.enabled && m.is_usable())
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

/// One tree prototype: the prefab parts every instance of this kind draws
/// near, and the billboard impostor it draws far.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainTreePrototype {
    /// The prefab's drawable parts (highest LOD level only, when the prefab
    /// carries an `LODGroup`).
    pub parts: Vec<TerrainTreePart>,
    /// Wind bend amount (`m_BendFactor`; not evaluated yet).
    pub bend_factor: f32,
    /// Authored billboard texture index into
    /// [`crate::RenderScene::textures`], when the prototype prefab
    /// carried one (a billboard-specific material slot, or the main
    /// texture of its lowest LOD level). `None` means the renderer
    /// bakes one from the mesh parts at upload, or falls back to a
    /// procedural silhouette when there is nothing to bake.
    pub billboard_texture: Option<usize>,
    /// Tint multiplied over the billboard texture (the billboard
    /// material's base colour; white for a baked billboard, whose
    /// colours are already in the image).
    pub billboard_color: [f32; 4],
    /// Alpha cutoff for the billboard texture.
    pub billboard_cutoff: f32,
}

impl Default for TerrainTreePrototype {
    fn default() -> TerrainTreePrototype {
        TerrainTreePrototype {
            parts: Vec::new(),
            bend_factor: 0.0,
            billboard_texture: None,
            billboard_color: [1.0; 4],
            billboard_cutoff: 0.5,
        }
    }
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

/// One detail (grass) prototype: what one painted detail layer draws.
/// The painted data itself is in [`Terrain::detail_layers`] (density
/// grids) and [`Terrain::detail_instances`] (explicit placements);
/// evaluation into drawable instances lives in `unity-scene`.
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
    /// The prototype prefab's drawable parts, for mesh details
    /// (`use_prototype_mesh`); empty for texture details.
    pub parts: Vec<TerrainTreePart>,
    /// `m_NoiseSpread`: how quickly the healthy/dry colour mix varies
    /// across the terrain.
    pub noise_spread: f32,
    /// `m_Density` coverage factor (1 when the field is absent).
    pub density: f32,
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
            parts: Vec::new(),
            noise_spread: 0.1,
            density: 1.0,
        }
    }
}

impl TerrainDetailPrototype {
    /// Whether this prototype draws as a mesh (authored mesh parts)
    /// rather than a textured quad.
    pub fn is_mesh(&self) -> bool {
        (self.use_prototype_mesh || self.render_mode == 2)
            && self
                .parts
                .iter()
                .any(|p| p.vertex_count > 0 && !p.indices.is_empty())
    }
}

/// One painted detail layer: the density grid of one prototype over the
/// whole terrain, assembled from the asset's per-patch grids by the
/// loader. Row-major with `x` varying fastest; each byte is the number
/// of instances painted in that cell.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TerrainDetailLayer {
    /// Index into [`Terrain::detail_prototypes`].
    pub prototype: usize,
    /// Cells per side over the whole terrain
    /// (`patch_count * patch_resolution` as authored).
    pub resolution: u32,
    /// `resolution * resolution` density bytes.
    pub densities: Vec<u8>,
}

impl TerrainDetailLayer {
    /// Whether the grid is fully populated and paints anything.
    pub fn is_usable(&self) -> bool {
        self.resolution > 0
            && self.densities.len() == (self.resolution as usize) * (self.resolution as usize)
            && self.densities.iter().any(|d| *d > 0)
    }

    /// The total painted instance count before density scaling.
    pub fn painted_count(&self) -> usize {
        self.densities.iter().map(|d| *d as usize).sum()
    }
}

/// One explicitly placed detail instance (the instance form of the
/// painted patch data, already converted to terrain-normalised
/// coordinates by the loader).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainDetailInstance {
    /// Normalised terrain coordinates (`x`/`z` across the terrain).
    pub position: [f32; 3],
    /// Scale multiplier on the prototype's size range.
    pub scale: f32,
    /// Instance colour.
    pub color: [f32; 4],
    /// Index into [`Terrain::detail_prototypes`].
    pub prototype: usize,
}

impl Default for TerrainDetailInstance {
    fn default() -> TerrainDetailInstance {
        TerrainDetailInstance {
            position: [0.0; 3],
            scale: 1.0,
            color: [1.0; 4],
            prototype: 0,
        }
    }
}

/// A `Terrain`: a heightmap surface with splat-blended layers, instanced
/// trees and painted detail (grass). Evaluation (mesh generation, tree
/// and detail placement) lives in `unity-scene`; this is only the data.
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
    /// Detail prototypes the painted layers reference.
    pub detail_prototypes: Vec<TerrainDetailPrototype>,
    /// Painted detail density layers, one per prototype that painted.
    pub detail_layers: Vec<TerrainDetailLayer>,
    /// Explicitly placed detail instances, when the patches carried the
    /// instance form instead of density grids.
    pub detail_instances: Vec<TerrainDetailInstance>,
    /// Detail samples per patch side as authored (`m_PatchResolution`).
    pub detail_patch_resolution: u32,
    /// Patches per side as authored (`m_PatchCount`).
    pub detail_patch_count: u32,
    /// Overall detail density scale (`m_DetailObjectDensity`, 1 default).
    pub detail_density: f32,
    /// `m_DrawHeightmap`.
    pub draw_heightmap: bool,
    /// `m_DrawTreesAndFoliage`.
    pub draw_trees: bool,
    /// Whether the terrain casts into the shadow map.
    pub casts_shadow: bool,
    /// Trees draw within this distance (`m_TreeDistance`; 0 = unlimited).
    pub tree_distance: f32,
    /// Past this distance trees draw as billboards
    /// (`m_TreeBillboardDistance`; 0 = never, the mesh keeps drawing
    /// until `tree_distance`).
    pub tree_billboard_distance: f32,
    /// Distance past the billboard distance over which mesh trees
    /// cross-fade into billboards (`m_TreeCrossFadeLength`; 0 = switch
    /// immediately).
    pub tree_cross_fade_length: f32,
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
            detail_layers: Vec::new(),
            detail_instances: Vec::new(),
            detail_patch_resolution: 0,
            detail_patch_count: 0,
            detail_density: 1.0,
            draw_heightmap: true,
            draw_trees: true,
            casts_shadow: true,
            tree_distance: 0.0,
            tree_billboard_distance: 0.0,
            tree_cross_fade_length: 0.0,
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

    /// Whether any painted detail (density or explicit) can draw.
    pub fn has_detail(&self) -> bool {
        self.draw_trees
            && (!self.detail_instances.is_empty()
                || self.detail_layers.iter().any(TerrainDetailLayer::is_usable))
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

/// How a [`MinMaxCurve`] picks its value (Unity `ParticleSystemCurveMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CurveMode {
    /// One constant.
    #[default]
    Constant,
    /// One curve, scaled by the scalar.
    Curve,
    /// A random blend of two curves, scaled by the scalar.
    TwoCurves,
    /// A random value between two constants.
    TwoConstants,
}

impl CurveMode {
    /// Map Unity's serialized `minMaxState`.
    pub fn from_unity(value: i32) -> CurveMode {
        use unity_asset_model::classes::particle_system::curve_mode;
        match value {
            curve_mode::CURVE => CurveMode::Curve,
            curve_mode::TWO_CURVES => CurveMode::TwoCurves,
            curve_mode::TWO_CONSTANTS => CurveMode::TwoConstants,
            _ => CurveMode::Constant,
        }
    }
}

/// A particle value that may be constant, curved over time, or random
/// between two constants/curves: the render-scene form of Unity's
/// `MinMaxCurve`. `scalar` is the constant, or the curve multiplier in the
/// curve modes.
#[derive(Debug, Clone, PartialEq)]
pub struct MinMaxCurve {
    /// How the value is picked.
    pub mode: CurveMode,
    /// The constant / curve multiplier.
    pub scalar: f32,
    /// The lower constant (two-constants mode).
    pub min_scalar: f32,
    /// The (upper) curve.
    pub max_curve: Curve,
    /// The lower curve (two-curves mode).
    pub min_curve: Curve,
}

impl Default for MinMaxCurve {
    fn default() -> MinMaxCurve {
        MinMaxCurve::constant(0.0)
    }
}

impl MinMaxCurve {
    /// A constant value.
    pub fn constant(value: f32) -> MinMaxCurve {
        MinMaxCurve {
            mode: CurveMode::Constant,
            scalar: value,
            min_scalar: value,
            max_curve: Curve::constant(1.0),
            min_curve: Curve::constant(1.0),
        }
    }

    /// Evaluate at normalized `time`; `random01` is the per-particle draw
    /// the two-value modes blend with (ignored otherwise, so a fixed draw
    /// is deterministic).
    pub fn evaluate(&self, time: f32, random01: f32) -> f32 {
        let r = random01.clamp(0.0, 1.0);
        match self.mode {
            CurveMode::Curve => self.max_curve.evaluate(time) * self.scalar,
            CurveMode::TwoCurves => {
                let lo = self.min_curve.evaluate(time);
                let hi = self.max_curve.evaluate(time);
                (lo + (hi - lo) * r) * self.scalar
            }
            CurveMode::TwoConstants => self.min_scalar + (self.scalar - self.min_scalar) * r,
            CurveMode::Constant => self.scalar,
        }
    }
}

/// How a [`MinMaxGradient`] picks its colour (Unity
/// `ParticleSystemGradientMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GradientMode {
    /// One colour.
    #[default]
    Color,
    /// One gradient over the lifetime.
    Gradient,
    /// A random colour between two colours.
    TwoColors,
    /// A random blend of two gradients over the lifetime.
    TwoGradients,
    /// A random point of one gradient, fixed for the particle's life.
    RandomColor,
}

impl GradientMode {
    /// Map Unity's serialized `minMaxState`.
    pub fn from_unity(value: i32) -> GradientMode {
        use unity_asset_model::classes::particle_system::gradient_mode;
        match value {
            gradient_mode::GRADIENT => GradientMode::Gradient,
            gradient_mode::TWO_COLORS => GradientMode::TwoColors,
            gradient_mode::TWO_GRADIENTS => GradientMode::TwoGradients,
            gradient_mode::RANDOM_COLOR => GradientMode::RandomColor,
            _ => GradientMode::Color,
        }
    }
}

/// A particle colour that may be constant, graded over the lifetime, or
/// random between two colours/gradients: the render-scene form of Unity's
/// `MinMaxGradient`.
#[derive(Debug, Clone, PartialEq)]
pub struct MinMaxGradient {
    /// How the colour is picked.
    pub mode: GradientMode,
    /// The lower colour (two-colours mode).
    pub min_color: [f32; 4],
    /// The colour itself / the upper colour.
    pub max_color: [f32; 4],
    /// The lower gradient (two-gradients mode).
    pub min_gradient: Gradient,
    /// The gradient itself / the upper gradient.
    pub max_gradient: Gradient,
}

impl Default for MinMaxGradient {
    fn default() -> MinMaxGradient {
        MinMaxGradient::color([1.0; 4])
    }
}

impl MinMaxGradient {
    /// A single colour.
    pub fn color(color: [f32; 4]) -> MinMaxGradient {
        MinMaxGradient {
            mode: GradientMode::Color,
            min_color: color,
            max_color: color,
            min_gradient: Gradient::default(),
            max_gradient: Gradient::default(),
        }
    }

    /// Evaluate at normalized lifetime `time`; `random01` is the
    /// per-particle draw the two-value modes blend with.
    pub fn evaluate(&self, time: f32, random01: f32) -> [f32; 4] {
        let r = random01.clamp(0.0, 1.0);
        let lerp = |lo: [f32; 4], hi: [f32; 4]| {
            [
                lo[0] + (hi[0] - lo[0]) * r,
                lo[1] + (hi[1] - lo[1]) * r,
                lo[2] + (hi[2] - lo[2]) * r,
                lo[3] + (hi[3] - lo[3]) * r,
            ]
        };
        match self.mode {
            GradientMode::Gradient => self.max_gradient.evaluate(time),
            GradientMode::TwoColors => lerp(self.min_color, self.max_color),
            GradientMode::TwoGradients => lerp(
                self.min_gradient.evaluate(time),
                self.max_gradient.evaluate(time),
            ),
            GradientMode::RandomColor => self.max_gradient.evaluate(r),
            GradientMode::Color => self.max_color,
        }
    }
}

/// One emission burst.
#[derive(Debug, Clone, PartialEq)]
pub struct ParticleBurst {
    /// Seconds into the cycle the burst fires.
    pub time: f32,
    /// Particles per firing.
    pub count: MinMaxCurve,
    /// Firings per cycle (0 = every cycle, forever when looping).
    pub cycle_count: i32,
    /// Seconds between firings within a cycle.
    pub repeat_interval: f32,
    /// Chance a firing happens at all.
    pub probability: f32,
}

impl Default for ParticleBurst {
    fn default() -> ParticleBurst {
        ParticleBurst {
            time: 0.0,
            count: MinMaxCurve::constant(30.0),
            cycle_count: 1,
            repeat_interval: 0.01,
            probability: 1.0,
        }
    }
}

/// The emission module: continuous rate plus bursts.
#[derive(Debug, Clone, PartialEq)]
pub struct ParticleEmission {
    /// Whether emission is on.
    pub enabled: bool,
    /// Particles per second (curve time is the cycle fraction).
    pub rate_over_time: MinMaxCurve,
    /// Particles per world unit travelled (needs emitter motion; a static
    /// evaluation emits none of these).
    pub rate_over_distance: MinMaxCurve,
    /// Bursts.
    pub bursts: Vec<ParticleBurst>,
}

impl Default for ParticleEmission {
    fn default() -> ParticleEmission {
        ParticleEmission {
            enabled: true,
            rate_over_time: MinMaxCurve::constant(10.0),
            rate_over_distance: MinMaxCurve::constant(0.0),
            bursts: Vec::new(),
        }
    }
}

/// The emitter shape kind (Unity's shape types, shells folded into
/// [`ParticleShape::shell`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParticleShapeKind {
    /// Inside/on a sphere.
    Sphere,
    /// Inside/on a hemisphere.
    Hemisphere,
    /// A cone (the Unity default).
    #[default]
    Cone,
    /// Inside/on a box.
    Box,
    /// Inside/on a circle.
    Circle,
    /// A donut (torus).
    Donut,
    /// Inside a rectangle.
    Rectangle,
    /// Along one edge.
    Edge,
    /// From a mesh/sprite surface (approximated as a sphere here: the
    /// surface sampling data is not carried).
    Mesh,
}

impl ParticleShapeKind {
    /// Map Unity's serialized shape `type`, returning the kind and whether
    /// it is the shell (surface-only) variant.
    pub fn from_unity(value: i32) -> (ParticleShapeKind, bool) {
        use unity_asset_model::classes::particle_system::shape_type as t;
        match value {
            t::SPHERE => (ParticleShapeKind::Sphere, false),
            t::SPHERE_SHELL => (ParticleShapeKind::Sphere, true),
            t::HEMISPHERE => (ParticleShapeKind::Hemisphere, false),
            t::HEMISPHERE_SHELL => (ParticleShapeKind::Hemisphere, true),
            t::CONE | t::CONE_VOLUME => (ParticleShapeKind::Cone, false),
            t::CONE_SHELL | t::CONE_VOLUME_SHELL => (ParticleShapeKind::Cone, true),
            t::BOX => (ParticleShapeKind::Box, false),
            t::BOX_SHELL | t::BOX_EDGE => (ParticleShapeKind::Box, true),
            t::CIRCLE => (ParticleShapeKind::Circle, false),
            t::CIRCLE_EDGE => (ParticleShapeKind::Circle, true),
            t::SINGLE_SIDED_EDGE => (ParticleShapeKind::Edge, false),
            t::DONUT => (ParticleShapeKind::Donut, false),
            t::RECTANGLE => (ParticleShapeKind::Rectangle, false),
            _ => (ParticleShapeKind::Mesh, false),
        }
    }
}

/// The shape module: where particles spawn and which way they head.
#[derive(Debug, Clone, PartialEq)]
pub struct ParticleShape {
    /// Whether the shape is on (off = spawn at the emitter point, forward).
    pub enabled: bool,
    /// Shape kind.
    pub kind: ParticleShapeKind,
    /// Surface-only variant.
    pub shell: bool,
    /// Cone half-angle in degrees.
    pub angle_deg: f32,
    /// Sphere/cone/circle/donut radius.
    pub radius: f32,
    /// 0 = surface only, 1 = full volume.
    pub radius_thickness: f32,
    /// Emission arc in degrees.
    pub arc_deg: f32,
    /// Arc mode (0 random, 1 loop, 2 ping-pong, 3 burst spread).
    pub arc_mode: i32,
    /// Arc quantization step as a fraction.
    pub arc_spread: f32,
    /// Cone length.
    pub length: f32,
    /// Box shell thickness per axis (0..=1).
    pub box_thickness: [f32; 3],
    /// Donut tube radius.
    pub donut_radius: f32,
    /// Shape offset in emitter space.
    pub position: [f32; 3],
    /// Shape rotation in emitter space, Euler degrees.
    pub rotation_deg: [f32; 3],
    /// Shape scale (box/rectangle extents ride on this).
    pub scale: [f32; 3],
    /// Orient particles along their initial velocity.
    pub align_to_direction: bool,
    /// 0..=1 blend toward a random direction.
    pub random_direction_amount: f32,
    /// 0..=1 blend toward the spherical direction.
    pub spherical_direction_amount: f32,
    /// Spawn position jitter amount.
    pub random_position_amount: f32,
    /// Spawn offset along the shape normal.
    pub normal_offset: f32,
}

impl Default for ParticleShape {
    fn default() -> ParticleShape {
        ParticleShape {
            enabled: true,
            kind: ParticleShapeKind::Cone,
            shell: false,
            angle_deg: 25.0,
            radius: 1.0,
            radius_thickness: 1.0,
            arc_deg: 360.0,
            arc_mode: 0,
            arc_spread: 0.0,
            length: 5.0,
            box_thickness: [0.0; 3],
            donut_radius: 0.2,
            position: [0.0; 3],
            rotation_deg: [0.0; 3],
            scale: [1.0; 3],
            align_to_direction: false,
            random_direction_amount: 0.0,
            spherical_direction_amount: 0.0,
            random_position_amount: 0.0,
            normal_offset: 0.0,
        }
    }
}

/// Which space particles live in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParticleSimulationSpace {
    /// The emitter's local space (particles follow the emitter).
    #[default]
    Local,
    /// World space (particles stay behind when the emitter moves; a static
    /// evaluation cannot tell the two apart and treats both as world).
    World,
}

impl ParticleSimulationSpace {
    /// Map Unity's serialized `simulationSpace` (custom folds into world).
    pub fn from_unity(value: i32) -> ParticleSimulationSpace {
        use unity_asset_model::classes::particle_system::simulation_space;
        match value {
            simulation_space::WORLD | simulation_space::CUSTOM => ParticleSimulationSpace::World,
            _ => ParticleSimulationSpace::Local,
        }
    }
}

/// How particles are drawn (Unity `ParticleSystemRenderMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParticleRenderMode {
    /// Camera-facing quads.
    #[default]
    Billboard,
    /// Quads stretched along the particle velocity.
    Stretch,
    /// Quads lying in the XZ plane.
    HorizontalBillboard,
    /// Upright quads facing the camera horizontally.
    VerticalBillboard,
    /// A mesh instanced per particle (billboard when no mesh was loaded).
    Mesh,
    /// Nothing drawn.
    None,
}

impl ParticleRenderMode {
    /// Map Unity's serialized `m_RenderMode`.
    pub fn from_unity(value: i32) -> ParticleRenderMode {
        use unity_asset_model::classes::particle_system::render_mode as m;
        match value {
            m::STRETCH => ParticleRenderMode::Stretch,
            m::HORIZONTAL_BILLBOARD => ParticleRenderMode::HorizontalBillboard,
            m::VERTICAL_BILLBOARD => ParticleRenderMode::VerticalBillboard,
            m::MESH => ParticleRenderMode::Mesh,
            m::NONE => ParticleRenderMode::None,
            _ => ParticleRenderMode::Billboard,
        }
    }
}

/// How particles sort within a system (Unity `ParticleSystemSortMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParticleSortMode {
    /// Emission order.
    #[default]
    None,
    /// Back to front by camera distance.
    Distance,
    /// Oldest in front.
    OldestInFront,
    /// Youngest in front.
    YoungestInFront,
}

impl ParticleSortMode {
    /// Map Unity's serialized `m_SortMode`.
    pub fn from_unity(value: i32) -> ParticleSortMode {
        use unity_asset_model::classes::particle_system::sort_mode as m;
        match value {
            m::DISTANCE => ParticleSortMode::Distance,
            m::OLDEST_IN_FRONT => ParticleSortMode::OldestInFront,
            m::YOUNGEST_IN_FRONT => ParticleSortMode::YoungestInFront,
            _ => ParticleSortMode::None,
        }
    }
}

/// How a particle system's fragments blend, decided from its material at
/// load time (additive particle shaders, transparent alpha, or opaque).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParticleBlend {
    /// Normal alpha blending, no depth write.
    #[default]
    Alpha,
    /// Additive blending (source alpha, one), no depth write.
    Additive,
    /// No blending, depth write.
    Opaque,
}

impl ParticleBlend {
    /// Whether this blend draws in the transparent phase.
    pub fn is_transparent(self) -> bool {
        !matches!(self, ParticleBlend::Opaque)
    }
}

/// The velocity-over-lifetime module (curve time is the lifetime fraction).
#[derive(Debug, Clone, PartialEq)]
pub struct ParticleVelocity {
    /// Linear velocity per axis.
    pub linear: [MinMaxCurve; 3],
    /// Orbital velocity per axis (radians/sec).
    pub orbital: [MinMaxCurve; 3],
    /// Velocity away from the emitter centre.
    pub radial: MinMaxCurve,
    /// Multiplier on the particle's current speed.
    pub speed_modifier: MinMaxCurve,
    /// Evaluate in world axes instead of emitter axes.
    pub in_world_space: bool,
}

impl Default for ParticleVelocity {
    fn default() -> ParticleVelocity {
        ParticleVelocity {
            linear: Default::default(),
            orbital: Default::default(),
            radial: MinMaxCurve::default(),
            speed_modifier: MinMaxCurve::constant(1.0),
            in_world_space: false,
        }
    }
}

/// The size-over-lifetime module: a size multiplier over the lifetime.
#[derive(Debug, Clone, PartialEq)]
pub struct ParticleSizeOverLifetime {
    /// Uniform multiplier (when not separate-axes).
    pub size: MinMaxCurve,
    /// Per-axis multipliers (separate-axes mode).
    pub axes: [MinMaxCurve; 3],
    /// Separate-axes mode.
    pub separate_axes: bool,
}

impl Default for ParticleSizeOverLifetime {
    fn default() -> ParticleSizeOverLifetime {
        ParticleSizeOverLifetime {
            size: MinMaxCurve::constant(1.0),
            axes: [
                MinMaxCurve::constant(1.0),
                MinMaxCurve::constant(1.0),
                MinMaxCurve::constant(1.0),
            ],
            separate_axes: false,
        }
    }
}

/// The rotation-over-lifetime module: angular velocity (radians/sec).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParticleRotationOverLifetime {
    /// Per-axis angular velocity; `x` is the billboard roll when not
    /// separate-axes (Unity stores the roll there).
    pub axes: [MinMaxCurve; 3],
    /// Separate-axes mode.
    pub separate_axes: bool,
}

/// The force-over-lifetime module: a constant acceleration.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParticleForce {
    /// Acceleration per axis.
    pub axes: [MinMaxCurve; 3],
    /// Evaluate in world axes instead of emitter axes.
    pub in_world_space: bool,
}

/// The mesh a [`ParticleRenderMode::Mesh`] system instances per particle.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParticleMesh {
    /// Vertex positions in mesh-local space.
    pub positions: Vec<[f32; 3]>,
    /// Vertex UVs (same length as `positions`, or empty).
    pub uvs: Vec<[f32; 2]>,
    /// Triangle indices.
    pub indices: Vec<u32>,
}

impl ParticleMesh {
    /// Whether there is geometry to instance.
    pub fn is_usable(&self) -> bool {
        !self.positions.is_empty() && self.indices.len() >= 3
    }
}

/// A `ParticleSystem` plus its `ParticleSystemRenderer`: the settings a
/// deterministic simulation (`unity-scene`) evaluates at a given time.
/// The emitter transform is baked at load; a caller that moves the emitter
/// re-evaluates with a new transform through the scene API.
#[derive(Debug, Clone, PartialEq)]
pub struct ParticleSystem {
    /// Local-to-world matrix of the emitter transform.
    pub transform: crate::math::Mat4,
    /// One emission cycle's duration in seconds.
    pub duration: f32,
    /// Whether emission cycles repeat.
    pub looping: bool,
    /// Start as if one cycle had already run (looping only).
    pub prewarm: bool,
    /// Delay before emission starts.
    pub start_delay: MinMaxCurve,
    /// Particle lifetime in seconds.
    pub start_lifetime: MinMaxCurve,
    /// Initial speed along the shape direction.
    pub start_speed: MinMaxCurve,
    /// Initial uniform size.
    pub start_size: MinMaxCurve,
    /// Initial per-axis size (3D mode).
    pub start_size_axes: [MinMaxCurve; 3],
    /// 3D size mode.
    pub start_size_3d: bool,
    /// Initial billboard roll, radians.
    pub start_rotation: MinMaxCurve,
    /// Initial per-axis rotation, radians (3D mode).
    pub start_rotation_axes: [MinMaxCurve; 3],
    /// 3D rotation mode.
    pub start_rotation_3d: bool,
    /// Chance a particle's rotation direction is flipped.
    pub randomize_rotation_direction: f32,
    /// Initial colour.
    pub start_color: MinMaxGradient,
    /// Multiplier on scene gravity (9.81 down).
    pub gravity_modifier: MinMaxCurve,
    /// Simulation space.
    pub simulation_space: ParticleSimulationSpace,
    /// Simulation speed multiplier.
    pub simulation_speed: f32,
    /// Hard particle cap authored on the system.
    pub max_particles: usize,
    /// Whether the system plays on load (a non-playing system draws nothing
    /// until a caller evaluates it explicitly).
    pub play_on_awake: bool,
    /// Deterministic simulation seed (the authored seed, or a stable hash
    /// of the component when Unity would randomize it).
    pub seed: u32,
    /// Emission module.
    pub emission: ParticleEmission,
    /// Shape module.
    pub shape: ParticleShape,
    /// Velocity-over-lifetime module, when enabled.
    pub velocity_over_lifetime: Option<ParticleVelocity>,
    /// Colour-over-lifetime module, when enabled.
    pub color_over_lifetime: Option<MinMaxGradient>,
    /// Size-over-lifetime module, when enabled.
    pub size_over_lifetime: Option<ParticleSizeOverLifetime>,
    /// Rotation-over-lifetime module, when enabled.
    pub rotation_over_lifetime: Option<ParticleRotationOverLifetime>,
    /// Force-over-lifetime module, when enabled.
    pub force_over_lifetime: Option<ParticleForce>,
    /// How particles are drawn.
    pub render_mode: ParticleRenderMode,
    /// How particles sort within the system.
    pub sort_mode: ParticleSortMode,
    /// Sorting order within the transparent pass.
    pub sorting_order: i32,
    /// Sorting fudge (added to the sort distance).
    pub sorting_fudge: f32,
    /// Stretched-billboard velocity scale.
    pub velocity_scale: f32,
    /// Stretched-billboard length scale.
    pub length_scale: f32,
    /// Stretched-billboard camera-velocity scale (unused: the camera is
    /// static within one evaluation).
    pub camera_velocity_scale: f32,
    /// Minimum particle size as a viewport-height fraction.
    pub min_particle_size: f32,
    /// Maximum particle size as a viewport-height fraction.
    pub max_particle_size: f32,
    /// Per-axis flip chance.
    pub flip: [f32; 3],
    /// Billboard pivot offset.
    pub pivot: [f32; 3],
    /// The instanced mesh (mesh render mode).
    pub mesh: Option<ParticleMesh>,
    /// Blend mode from the material.
    pub blend: ParticleBlend,
    /// Index into [`crate::RenderScene::materials`].
    pub material: usize,
    /// Material tint, multiplied into the particle colour.
    pub tint: [f32; 4],
    /// Index into [`crate::RenderScene::textures`] (the material's main
    /// texture), when decoded.
    pub texture: Option<usize>,
}

impl Default for ParticleSystem {
    fn default() -> ParticleSystem {
        ParticleSystem {
            transform: crate::math::Mat4::identity(),
            duration: 5.0,
            looping: true,
            prewarm: false,
            start_delay: MinMaxCurve::constant(0.0),
            start_lifetime: MinMaxCurve::constant(5.0),
            start_speed: MinMaxCurve::constant(5.0),
            start_size: MinMaxCurve::constant(1.0),
            start_size_axes: [
                MinMaxCurve::constant(1.0),
                MinMaxCurve::constant(1.0),
                MinMaxCurve::constant(1.0),
            ],
            start_size_3d: false,
            start_rotation: MinMaxCurve::constant(0.0),
            start_rotation_axes: Default::default(),
            start_rotation_3d: false,
            randomize_rotation_direction: 0.0,
            start_color: MinMaxGradient::default(),
            gravity_modifier: MinMaxCurve::constant(0.0),
            simulation_space: ParticleSimulationSpace::Local,
            simulation_speed: 1.0,
            max_particles: 1000,
            play_on_awake: true,
            seed: 0,
            emission: ParticleEmission::default(),
            shape: ParticleShape::default(),
            velocity_over_lifetime: None,
            color_over_lifetime: None,
            size_over_lifetime: None,
            rotation_over_lifetime: None,
            force_over_lifetime: None,
            render_mode: ParticleRenderMode::Billboard,
            sort_mode: ParticleSortMode::None,
            sorting_order: 0,
            sorting_fudge: 0.0,
            velocity_scale: 0.0,
            length_scale: 2.0,
            camera_velocity_scale: 0.0,
            min_particle_size: 0.0,
            max_particle_size: 0.5,
            flip: [0.0; 3],
            pivot: [0.0; 3],
            mesh: None,
            blend: ParticleBlend::Alpha,
            material: 0,
            tint: [1.0; 4],
            texture: None,
        }
    }
}

/// A planar mirror: a rectangular reflective surface in world space.
///
/// This is the generic half of mirror support (Phase 4-3). The renderer
/// draws the scene once more from the view reflected in this plane into a
/// reflection texture and samples that texture projectively on the quad
/// [`Mirror::corners`] describes, so the surface shows the scene in front
/// of it the way a real mirror does. Which objects a world *calls* a
/// mirror is application-specific (see [`WorldLights::mirrors`]); this
/// type only carries the plane, the extent and the reflection settings
/// such a translation produces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mirror {
    /// Centre of the reflective rectangle, in world space.
    pub center: [f32; 3],
    /// Surface normal, pointing toward the side that sees the reflection
    /// (the front). Need not be unit length; it is normalised on use.
    pub normal: [f32; 3],
    /// The rectangle's right axis, in world space. It is orthonormalised
    /// against [`Mirror::normal`] on use, so it only has to point roughly
    /// along the surface. The up axis is `normal × tangent`.
    pub tangent: [f32; 3],
    /// Half extents of the rectangle along the tangent and up axes.
    pub half_extents: [f32; 2],
    /// Reflection texture width in texels the mirror asks for; the height
    /// follows the frame aspect so the projective mapping stays exact.
    /// `0` asks for the quality tier's default. The tier's ceiling always
    /// applies on top, so an authored 4096 cannot force a low-spec
    /// machine into a 4096-texel reflection pass.
    pub resolution: u32,
    /// Which render layers the reflection pass draws, as a bit mask over
    /// [`Mirror::LAYER_WORLD`] and [`Mirror::LAYER_UI`]. This is this
    /// renderer's layer split, not Unity's 32 layers: a translator from
    /// an authored reflect-layers mask (e.g. VRChat's) maps "the world"
    /// and "UI" onto these bits; higher bits are reserved and ignored.
    pub layer_mask: u32,
    /// Reflection strength multiplier over [`Mirror::tint`]; `1` is a
    /// perfect mirror, below that the surface darkens like smoked glass.
    pub intensity: f32,
    /// Reflection tint, multiplied into the reflected image.
    pub tint: [f32; 3],
    /// Whether the mirror exists at all: a disabled mirror draws neither
    /// its surface nor a reflection (the runtime on/off switch).
    pub enabled: bool,
    /// How far in front of the plane the reflection pass starts clipping,
    /// in world units. Geometry closer to the plane than this is clipped
    /// out of the reflection, which keeps the mirror's own frame and
    /// anything flush with the surface from smearing across it (Unity
    /// mirror scripts expose the same knob as a clip-plane offset).
    pub clip_offset: f32,
    /// Beyond this eye distance the reflection is not rendered (the
    /// surface falls back to a dark tint) — mirrors are one extra scene
    /// draw each, so a world of them needs a range limit. `0` (or
    /// negative) means unlimited.
    pub max_distance: f32,
}

impl Default for Mirror {
    fn default() -> Self {
        Self {
            center: [0.0; 3],
            normal: [0.0, 0.0, 1.0],
            tangent: [1.0, 0.0, 0.0],
            half_extents: [0.5, 0.5],
            resolution: 0,
            layer_mask: Mirror::LAYER_ALL,
            intensity: 1.0,
            tint: [1.0; 3],
            enabled: true,
            clip_offset: 0.01,
            max_distance: 0.0,
        }
    }
}

impl Mirror {
    /// [`Mirror::layer_mask`] bit for the 3D world layer
    /// ([`crate::model::RenderLayer::World`]).
    pub const LAYER_WORLD: u32 = 1 << 0;
    /// [`Mirror::layer_mask`] bit for the 3D world-space UI layer
    /// ([`crate::model::RenderLayer::Ui`]).
    pub const LAYER_UI: u32 = 1 << 1;
    /// Every layer this renderer has.
    pub const LAYER_ALL: u32 = Self::LAYER_WORLD | Self::LAYER_UI;

    /// A mirror at `center` facing `normal`, `size` metres wide and tall
    /// (full extents), with the tangent derived from the normal and world
    /// up. Everything else takes the defaults; adjust fields afterwards.
    pub fn new(center: [f32; 3], normal: [f32; 3], size: [f32; 2]) -> Mirror {
        let n = crate::math::normalize(normal);
        // Right = up × normal keeps the rectangle upright for the common
        // vertical mirror; a floor/ceiling mirror falls back to +X.
        let mut tangent = crate::math::cross([0.0, 1.0, 0.0], n);
        if crate::math::length(tangent) < 1e-6 {
            tangent = [1.0, 0.0, 0.0];
        }
        Mirror {
            center,
            normal,
            tangent: crate::math::normalize(tangent),
            half_extents: [size[0] * 0.5, size[1] * 0.5],
            ..Default::default()
        }
    }

    /// Whether this mirror can draw anything: a real normal and tangent,
    /// a positive finite extent and finite settings.
    pub fn is_usable(&self) -> bool {
        crate::math::length(self.normal) > 1e-6
            && crate::math::length(self.tangent) > 1e-6
            && self.half_extents.iter().all(|v| v.is_finite() && *v > 0.0)
            && self.center.iter().all(|v| v.is_finite())
            && self.intensity.is_finite()
    }

    /// The unit normal.
    pub fn unit_normal(&self) -> [f32; 3] {
        crate::math::normalize(self.normal)
    }

    /// The orthonormal `(tangent, up)` pair spanning the surface:
    /// the tangent with its normal component removed, and
    /// `normal × tangent`.
    pub fn axes(&self) -> ([f32; 3], [f32; 3]) {
        let n = self.unit_normal();
        let d = crate::math::dot(self.tangent, n);
        let mut t = [
            self.tangent[0] - n[0] * d,
            self.tangent[1] - n[1] * d,
            self.tangent[2] - n[2] * d,
        ];
        if crate::math::length(t) < 1e-6 {
            // Tangent parallel to the normal: pick any perpendicular.
            let seed = if n[1].abs() < 0.9 {
                [0.0, 1.0, 0.0]
            } else {
                [1.0, 0.0, 0.0]
            };
            t = crate::math::cross(seed, n);
        }
        let t = crate::math::normalize(t);
        (t, crate::math::cross(n, t))
    }

    /// The mirror plane as `(normal, d)` with `normal · p + d = 0` on the
    /// surface and positive in front of it.
    pub fn plane(&self) -> ([f32; 3], f32) {
        let n = self.unit_normal();
        (n, -crate::math::dot(n, self.center))
    }

    /// Signed distance of `p` from the plane: positive in front of the
    /// mirror (the side that sees the reflection), negative behind it.
    pub fn signed_distance(&self, p: [f32; 3]) -> f32 {
        let (n, d) = self.plane();
        crate::math::dot(n, p) + d
    }

    /// The point `p` reflected in the mirror plane.
    pub fn reflect_point(&self, p: [f32; 3]) -> [f32; 3] {
        let n = self.unit_normal();
        let dist = self.signed_distance(p);
        [
            p[0] - 2.0 * dist * n[0],
            p[1] - 2.0 * dist * n[1],
            p[2] - 2.0 * dist * n[2],
        ]
    }

    /// The direction `v` reflected in the mirror plane.
    pub fn reflect_direction(&self, v: [f32; 3]) -> [f32; 3] {
        let n = self.unit_normal();
        let d = crate::math::dot(v, n);
        [
            v[0] - 2.0 * d * n[0],
            v[1] - 2.0 * d * n[1],
            v[2] - 2.0 * d * n[2],
        ]
    }

    /// The reflection matrix `R` (column-major): `R · p` is `p` reflected
    /// in the plane. Its determinant is -1 — it flips triangle winding,
    /// which the reflection pass compensates by flipping its front-face
    /// convention rather than culling the mirrored scene away.
    pub fn reflection_matrix(&self) -> crate::math::Mat4 {
        let (n, d) = self.plane();
        // R = I - 2 n nᵀ with translation -2 d n, written column-major:
        // column j is the image of basis vector e_j.
        let mut m = [0.0f32; 16];
        for col in 0..3 {
            for row in 0..3 {
                m[col * 4 + row] = (if col == row { 1.0 } else { 0.0 }) - 2.0 * n[row] * n[col];
            }
        }
        m[12] = -2.0 * d * n[0];
        m[13] = -2.0 * d * n[1];
        m[14] = -2.0 * d * n[2];
        m[15] = 1.0;
        crate::math::Mat4(m)
    }

    /// The four surface corners, counter-clockwise seen from the front:
    /// bottom-left, bottom-right, top-right, top-left.
    pub fn corners(&self) -> [[f32; 3]; 4] {
        let (t, up) = self.axes();
        let (hx, hy) = (self.half_extents[0], self.half_extents[1]);
        let corner = |sx: f32, sy: f32| {
            [
                self.center[0] + t[0] * hx * sx + up[0] * hy * sy,
                self.center[1] + t[1] * hx * sx + up[1] * hy * sy,
                self.center[2] + t[2] * hx * sx + up[2] * hy * sy,
            ]
        };
        [
            corner(-1.0, -1.0),
            corner(1.0, -1.0),
            corner(1.0, 1.0),
            corner(-1.0, 1.0),
        ]
    }

    /// The view the reflection pass renders with: the eye reflected in
    /// the plane, and a view-projection of `view_proj · R` whose near
    /// plane is replaced by the mirror plane itself (oblique frustum
    /// clipping, Lengyel's method generalised to a combined
    /// view-projection): geometry behind the mirror — and, with
    /// [`Mirror::clip_offset`], geometry flush with it — is clipped by
    /// the frustum instead of leaking into the reflection, while every
    /// other frustum plane is untouched.
    ///
    /// The eye is the reflected one, so the shader's view direction and
    /// fog distance follow the real light path eye → surface → object.
    /// `None` when the eye is on or behind the plane (nothing to
    /// reflect) or the mirror is unusable.
    pub fn reflected_view(&self, view: &crate::camera::View) -> Option<crate::camera::View> {
        if !self.is_usable() || self.signed_distance(view.eye) <= 1e-6 {
            return None;
        }
        let (n, d) = self.plane();
        // Keep the half-space n·p + d >= clip_offset.
        let a = [n[0], n[1], n[2], d - self.clip_offset.max(0.0)];
        let vp = crate::math::Mat4(view.view_projection);
        let mut m = vp.mul(&self.reflection_matrix());
        // The new clip-z row is alpha·a: z/w is then proportional to the
        // signed distance in front of the plane, zero exactly on it.
        // Alpha is chosen so z/w stays <= 1 over the whole frustum:
        // a·p as a function of clip coordinates is b·clip with
        // b = M⁻ᵀ·a, and over the NDC cube (x, y in -1..=1, z in 0..=1)
        // its maximum per unit w is |b0| + |b1| + max(b2, 0) + b3.
        let inv = m.inverse();
        let b = [
            inv.0[0] * a[0] + inv.0[1] * a[1] + inv.0[2] * a[2] + inv.0[3] * a[3],
            inv.0[4] * a[0] + inv.0[5] * a[1] + inv.0[6] * a[2] + inv.0[7] * a[3],
            inv.0[8] * a[0] + inv.0[9] * a[1] + inv.0[10] * a[2] + inv.0[11] * a[3],
            inv.0[12] * a[0] + inv.0[13] * a[1] + inv.0[14] * a[2] + inv.0[15] * a[3],
        ];
        let max_ratio = b[0].abs() + b[1].abs() + b[2].max(0.0) + b[3];
        if !max_ratio.is_finite() || max_ratio <= 1e-9 {
            return None;
        }
        let alpha = 1.0 / max_ratio;
        m.0[2] = alpha * a[0];
        m.0[6] = alpha * a[1];
        m.0[10] = alpha * a[2];
        m.0[14] = alpha * a[3];
        // The halves of the reflected view: the camera half reflects with the
        // scene, and the projection half is whatever makes the product the
        // oblique-clipped matrix above.
        let reflected_view = crate::math::Mat4(view.view).mul(&self.reflection_matrix());
        let projection = m.mul(&reflected_view.inverse());
        Some(crate::camera::View {
            eye: self.reflect_point(view.eye),
            view_projection: m.0,
            view: reflected_view.0,
            projection: projection.0,
        })
    }
}

/// The tonemapping operator a world's post-processing applies after bloom
/// (PPv2 `ColorGrading.tonemapper`, URP `Tonemapping.mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tonemapper {
    /// No tonemapping; HDR colours clamp to the display range.
    #[default]
    None,
    /// Khronos PBR Neutral (Unity's "Neutral").
    Neutral,
    /// ACES filmic approximation.
    Aces,
}

/// Bloom settings extracted from a world's post-processing profile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BloomSettings {
    /// Strength of the bloom added back (`intensity`).
    pub intensity: f32,
    /// Luminance above which a pixel blooms (`threshold`).
    pub threshold: f32,
    /// Softness of the threshold transition, `0..=1` (`softKnee`; `0` for
    /// URP, which has no knee).
    pub soft_knee: f32,
    /// Ceiling on one pixel's bloom contribution (`clamp`).
    pub clamp: f32,
    /// Blur spread as a downsample-level count (`diffusion` in PPv2;
    /// derived from URP `scatter`). The renderer caps it by quality tier.
    pub diffusion: f32,
    /// Bloom tint (`color` / `tint`), linear RGBA.
    pub color: [f32; 4],
    /// The cheaper half-resolution path was authored (`fastMode`).
    pub fast_mode: bool,
}

impl Default for BloomSettings {
    fn default() -> Self {
        Self {
            intensity: 0.0,
            threshold: 1.0,
            soft_knee: 0.5,
            clamp: 65472.0,
            diffusion: 7.0,
            color: [1.0, 1.0, 1.0, 1.0],
            fast_mode: false,
        }
    }
}

impl BloomSettings {
    /// Whether this bloom would change the image at all.
    pub fn is_effective(&self) -> bool {
        self.intensity > 0.0
    }
}

/// Vignette settings extracted from a world's post-processing profile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VignetteSettings {
    /// Vignette colour (usually black), linear RGBA.
    pub color: [f32; 4],
    /// Centre in viewport UV (`center`).
    pub center: [f32; 2],
    /// How far the darkening reaches in (`intensity`).
    pub intensity: f32,
    /// Softness of the falloff edge (`smoothness`).
    pub smoothness: f32,
    /// `0` follows the frame rectangle, `1` is circular (`roundness`).
    pub roundness: f32,
    /// Force a circular vignette regardless of aspect (`rounded`).
    pub rounded: bool,
}

impl Default for VignetteSettings {
    fn default() -> Self {
        Self {
            color: [0.0, 0.0, 0.0, 1.0],
            center: [0.5, 0.5],
            intensity: 0.0,
            smoothness: 0.2,
            roundness: 1.0,
            rounded: false,
        }
    }
}

impl VignetteSettings {
    /// Whether this vignette would change the image at all.
    pub fn is_effective(&self) -> bool {
        self.intensity > 0.0
    }
}

/// The post-processing a world authored: bloom, tonemapping with exposure
/// and colour adjustments, and vignette, merged from the winning volume's
/// profile (PPv2 `PostProcessVolume` or URP `Volume`).
///
/// `None` on [`WorldLights::post_process`] means the world authored no
/// (enabled, global) volume at all, and the renderer draws the traditional
/// direct-to-target path byte-identically. A present-but-ineffective value
/// (every effect off or at zero) is likewise treated as no post-processing
/// by [`PostProcess::is_effective`], so an empty profile costs nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PostProcess {
    /// Bloom, when the profile carried an active `Bloom` effect.
    pub bloom: Option<BloomSettings>,
    /// The tonemapping operator (`None` = clamp).
    pub tonemapper: Tonemapper,
    /// Exposure adjustment in stops (`postExposure`), applied before
    /// tonemapping.
    pub exposure: f32,
    /// Colour temperature shift (`temperature`, `-100..=100`).
    pub temperature: f32,
    /// Green/magenta tint shift (`tint`, `-100..=100`).
    pub tint: f32,
    /// Hue rotation in degrees (`hueShift`, `-180..=180`).
    pub hue_shift: f32,
    /// Saturation adjustment (`saturation`, `-100..=100`).
    pub saturation: f32,
    /// Contrast adjustment (`contrast`, `-100..=100`).
    pub contrast: f32,
    /// Multiplicative colour filter (`colorFilter`), linear RGBA.
    pub color_filter: [f32; 4],
    /// Vignette, when the profile carried an active `Vignette` effect.
    pub vignette: Option<VignetteSettings>,
    /// The winning volume's blend weight (`weight`, `0..=1`): effect
    /// strengths are scaled by it at extraction time, so this is kept only
    /// for inspection.
    pub weight: f32,
}

impl PostProcess {
    /// Whether applying this would change any pixel: an effective bloom or
    /// vignette, a tonemapper, or a non-neutral exposure / adjustment.
    pub fn is_effective(&self) -> bool {
        self.bloom.is_some_and(|b| b.is_effective())
            || self.vignette.is_some_and(|v| v.is_effective())
            || self.tonemapper != Tonemapper::None
            || self.exposure != 0.0
            || self.temperature != 0.0
            || self.tint != 0.0
            || self.hue_shift != 0.0
            || self.saturation != 0.0
            || self.contrast != 0.0
            || self.color_filter != [1.0, 1.0, 1.0, 1.0]
    }
}

impl Default for PostProcess {
    fn default() -> Self {
        Self {
            bloom: None,
            tonemapper: Tonemapper::None,
            exposure: 0.0,
            temperature: 0.0,
            tint: 0.0,
            hue_shift: 0.0,
            saturation: 0.0,
            contrast: 0.0,
            color_filter: [1.0, 1.0, 1.0, 1.0],
            vignette: None,
            weight: 1.0,
        }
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

#[cfg(test)]
mod post_process_tests {
    use super::*;

    #[test]
    fn an_empty_profile_is_not_effective() {
        let post = PostProcess::default();
        assert!(!post.is_effective());
        assert_eq!(post.color_filter, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(post.weight, 1.0);
        let mut world = WorldLights::default();
        assert!(!world.has_post_process());
        world.post_process = Some(post);
        assert!(
            !world.has_post_process(),
            "present but empty still costs nothing"
        );
    }

    #[test]
    fn each_effect_makes_the_profile_effective() {
        let bloom = PostProcess {
            bloom: Some(BloomSettings {
                intensity: 0.5,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(bloom.is_effective());
        let zero_bloom = PostProcess {
            bloom: Some(BloomSettings::default()),
            ..Default::default()
        };
        assert!(
            !zero_bloom.is_effective(),
            "zero-intensity bloom is a no-op"
        );
        let vignette = PostProcess {
            vignette: Some(VignetteSettings {
                intensity: 0.4,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(vignette.is_effective());
        let tonemapped = PostProcess {
            tonemapper: Tonemapper::Aces,
            ..Default::default()
        };
        assert!(tonemapped.is_effective());
        let exposed = PostProcess {
            exposure: 0.5,
            ..Default::default()
        };
        assert!(exposed.is_effective());
    }
}

#[cfg(test)]
mod mirror_tests {
    use super::{Mirror, WorldLights};
    use crate::camera::{Camera, View};
    use crate::math::Mat4;

    fn clip(m: &[f32; 16], p: [f32; 3]) -> [f32; 4] {
        [
            m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
            m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
            m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
            m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15],
        ]
    }

    #[test]
    fn reflection_math_round_trips() {
        // A wall mirror at z = -2 facing +Z (toward a viewer at +Z).
        let mirror = Mirror::new([0.0, 1.0, -2.0], [0.0, 0.0, 1.0], [2.0, 3.0]);
        assert!(mirror.is_usable());
        assert_eq!(mirror.signed_distance([0.0, 1.0, 1.0]), 3.0);
        assert_eq!(mirror.reflect_point([0.5, 1.0, 1.0]), [0.5, 1.0, -5.0]);
        assert_eq!(
            mirror.reflect_direction([0.0, 0.0, -1.0]),
            [0.0, 0.0, 1.0],
            "a ray into the mirror comes straight back"
        );
        let r = mirror.reflection_matrix();
        assert_eq!(r.transform_point([0.5, 2.0, 1.0]), [0.5, 2.0, -5.0]);
        assert_eq!(
            r.mul(&r).0,
            Mat4::identity().0,
            "reflecting twice is the identity"
        );
        let corners = mirror.corners();
        assert_eq!(corners[0], [-1.0, -0.5, -2.0]);
        assert_eq!(corners[2], [1.0, 2.5, -2.0]);
        // A tilted mirror: points on the plane stay, distances flip sign.
        let tilted = Mirror::new([1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [1.0, 1.0]);
        let p = [3.0, 1.0, 0.5];
        let q = tilted.reflect_point(p);
        assert!((tilted.signed_distance(q) + tilted.signed_distance(p)).abs() < 1e-6);
        assert_eq!(tilted.reflect_point([1.0, 0.0, 0.25]), [1.0, 0.0, 0.25]);
    }

    #[test]
    fn reflected_view_clips_at_the_plane_and_keeps_the_image() {
        let camera = Camera {
            target: [0.0, 1.0, -2.0],
            yaw: 0.0,
            pitch: 0.0,
            distance: 3.0,
            ..Default::default()
        };
        let view = View::mono(&camera, 1.0);
        assert_eq!(view.eye, [0.0, 1.0, 1.0]);
        let mirror = Mirror {
            clip_offset: 0.0,
            ..Mirror::new([0.0, 1.0, -2.0], [0.0, 0.0, 1.0], [2.0, 2.0])
        };
        let reflected = mirror.reflected_view(&view).expect("eye in front");
        assert_eq!(reflected.eye, [0.0, 1.0, -5.0], "eye mirrors through");

        // A point on the plane projects to the same NDC x/y as in the main
        // view (that identity is what makes the projective sampling of the
        // reflection texture exact), with clip z exactly at the near plane.
        let on_plane = [0.4, 1.3, -2.0];
        let main = clip(&view.view_projection, on_plane);
        let refl = clip(&reflected.view_projection, on_plane);
        assert!((main[0] / main[3] - refl[0] / refl[3]).abs() < 1e-6);
        assert!((main[1] / main[3] - refl[1] / refl[3]).abs() < 1e-6);
        assert!(refl[2].abs() < 1e-6, "plane is the oblique near plane");

        // In front of the mirror: inside the depth range. Behind it:
        // clipped (negative z), however close to the plane.
        let front = clip(&reflected.view_projection, [0.0, 1.0, 0.0]);
        assert!(front[2] > 0.0 && front[2] / front[3] <= 1.0);
        let behind = clip(&reflected.view_projection, [0.0, 1.0, -2.01]);
        assert!(behind[2] < 0.0, "behind the mirror is clipped away");
        // Far in front still fits under the far plane.
        let far = clip(&reflected.view_projection, [0.0, 1.0, 90.0]);
        assert!(far[2] / far[3] <= 1.0, "oblique scale keeps z/w <= 1");

        // The clip offset moves the clipping plane in front of the surface.
        let offset = Mirror {
            clip_offset: 0.5,
            ..mirror
        };
        let reflected = offset.reflected_view(&view).unwrap();
        let flush = clip(&reflected.view_projection, [0.0, 1.0, -1.8]);
        assert!(flush[2] < 0.0, "within the offset is clipped");

        // An eye behind the mirror has no reflection.
        let behind_camera = Camera {
            target: [0.0, 1.0, -5.0],
            yaw: 0.0,
            pitch: 0.0,
            distance: 1.0,
            ..Default::default()
        };
        assert!(mirror
            .reflected_view(&View::mono(&behind_camera, 1.0))
            .is_none());
    }

    #[test]
    fn world_reports_usable_mirrors() {
        let mut world = WorldLights::default();
        assert!(!world.has_mirrors());
        world.mirrors.push(Mirror {
            enabled: false,
            ..Mirror::default()
        });
        assert!(!world.has_mirrors(), "disabled does not count");
        world.mirrors.push(Mirror::default());
        assert!(world.has_mirrors());
        assert!(!Mirror {
            half_extents: [0.0, 1.0],
            ..Mirror::default()
        }
        .is_usable());
    }
}
