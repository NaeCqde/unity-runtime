//! The scene-wide lighting and atmosphere a Unity world carries with it: the light list, the fog,
//! the ambient gradient and the skybox material index.
//!
//! Everything here is extracted by [`crate::load`] from the bundle's `Light` components, its single
//! `RenderSettings` object and its single `LightmapSettings` object, and consumed by the renderer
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

/// Everything non-mesh the scene carries: lights, fog, ambient, the skybox material index into
/// [`crate::RenderScene::materials`] and the baked lightmap pages.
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

    /// Whether any lightmap page can shade a mesh.
    pub fn has_lightmaps(&self) -> bool {
        self.lightmaps.iter().any(Lightmap::is_usable)
    }

    /// The lightmap page at `index`, when it exists and is usable.
    pub fn lightmap(&self, index: usize) -> Option<&Lightmap> {
        self.lightmaps.get(index).filter(|l| l.is_usable())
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
