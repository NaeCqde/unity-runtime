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
    /// Whether Unity was asked to cast shadows from this light. The renderer ignores it until shadow
    /// maps land; it is kept so a later stage can honour it without re-reading the bundle.
    pub casts_shadows: bool,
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
    /// The baked shadow-mask texture (`m_ShadowMask`); carried for the shadow stage, not sampled
    /// yet.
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
    use super::{Lightmap, LightmapMode, WorldLights};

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
