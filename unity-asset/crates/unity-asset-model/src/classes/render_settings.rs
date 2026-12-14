//! `RenderSettings` (class 104): the scene-wide fog, ambient light and skybox configuration.
//!
//! Field names follow Unity's own serialization; the reference layout is the `!u!104` block of a
//! real scene (`crates/unity-asset/tests/data/2022/scene_prefab_instance.unity`). Fields Unity
//! writes that this class does not model stay reachable through [`Residual`].

use super::ids;
use crate::fields::{get_bool, get_f32, get_i32, get_model, i, Model, Residual};
use crate::object::Class;
use crate::types::{Color, PPtr};
use anyhow::Result;
use unity_asset_io::Val;

/// The Unity `FogMode` values as they are serialized into `m_FogMode`.
///
/// Unity's public enum declaration order is `None = 1, Linear = 2, Exponential = 3,
/// Exponential2 = 4`; its docs page is client-rendered and could not be confirmed at the primary
/// source during Phase 1, so these constants carry that caveat with them. A value outside this set
/// means "a mode newer than this library models" and must be treated as unknown.
pub mod fog_mode {
    /// No fog.
    pub const NONE: i32 = 1;
    /// Distance-based linear fog between `m_LinearFogStart` and `m_LinearFogEnd`.
    pub const LINEAR: i32 = 2;
    /// Exponential-squared-density fog controlled by `m_FogDensity`.
    pub const EXPONENTIAL: i32 = 3;
    /// Exponential fog controlled by `m_FogDensity`.
    pub const EXPONENTIAL2: i32 = 4;
}

/// The Unity `AmbientMode` values as they are serialized into `m_AmbientMode`.
///
/// Unity's public enum declaration order is `Skybox = 0, TrackedSkybox = 1, Flat = 2, Custom = 4`;
/// same primary-source caveat as [`fog_mode`]. A value of 3 does not occur in practice.
pub mod ambient_mode {
    /// Ambient light taken from the skybox material.
    pub const SKYBOX: i32 = 0;
    /// Ambient light tracked from the skybox over time.
    pub const TRACKED_SKYBOX: i32 = 1;
    /// Flat ambient light built from the three gradient colours.
    pub const FLAT: i32 = 2;
    /// Ambient light supplied by a custom procedural sky.
    pub const CUSTOM: i32 = 4;
}

/// A typed `RenderSettings`. There is exactly one per scene; it lives on its own GameObject.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderSettings {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Fog`: whether fog is enabled at all.
    pub fog_enabled: bool,
    /// `m_FogColor`: fog colour at full density.
    pub fog_color: Color,
    /// `m_FogMode`: one of [`fog_mode`].
    pub fog_mode: i32,
    /// `m_FogDensity`: density for the exponential modes.
    pub fog_density: f32,
    /// `m_LinearFogStart`: near distance for [`fog_mode::LINEAR`].
    pub linear_fog_start: f32,
    /// `m_LinearFogEnd`: far distance for [`fog_mode::LINEAR`].
    pub linear_fog_end: f32,
    /// `m_AmbientSkyColor`: upward-facing ambient contribution (flat mode).
    pub ambient_sky_color: Color,
    /// `m_AmbientEquatorColor`: horizon-facing ambient contribution (flat mode).
    pub ambient_equator_color: Color,
    /// `m_AmbientGroundColor`: downward-facing ambient contribution (flat mode).
    pub ambient_ground_color: Color,
    /// `m_AmbientIntensity`: multiplier on whichever ambient source is active.
    pub ambient_intensity: f32,
    /// `m_AmbientMode`: one of [`ambient_mode`].
    pub ambient_mode: i32,
    /// `m_SubtractiveShadowColor`.
    pub subtractive_shadow_color: Color,
    /// `m_SkyboxMaterial`: the material used to draw the skybox.
    pub skybox_material: PPtr,
    /// `m_HaloStrength`.
    pub halo_strength: f32,
    /// `m_FlareFadeSpeed`.
    pub flare_fade_speed: f32,
    /// `m_HaloTexture`.
    pub halo_texture: PPtr,
    /// `m_SpotCookie`.
    pub spot_cookie: PPtr,
    /// `m_DefaultReflectionMode`: 0 = from skybox, 1 = custom.
    pub default_reflection_mode: i32,
    /// `m_DefaultReflectionResolution`.
    pub default_reflection_resolution: i32,
    /// `m_ReflectionBounces`.
    pub reflection_bounces: i32,
    /// `m_ReflectionIntensity`.
    pub reflection_intensity: f32,
    /// Fields not modelled above (custom reflection object, indirect specular colour and whatever
    /// newer serialized versions add).
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_GameObject",
    "m_Fog",
    "m_FogColor",
    "m_FogMode",
    "m_FogDensity",
    "m_LinearFogStart",
    "m_LinearFogEnd",
    "m_AmbientSkyColor",
    "m_AmbientEquatorColor",
    "m_AmbientGroundColor",
    "m_AmbientIntensity",
    "m_AmbientMode",
    "m_SubtractiveShadowColor",
    "m_SkyboxMaterial",
    "m_HaloStrength",
    "m_FlareFadeSpeed",
    "m_HaloTexture",
    "m_SpotCookie",
    "m_DefaultReflectionMode",
    "m_DefaultReflectionResolution",
    "m_ReflectionBounces",
    "m_ReflectionIntensity",
];

impl Model for RenderSettings {
    fn from_val(v: &Val) -> Result<RenderSettings> {
        Ok(RenderSettings {
            game_object: get_model(v, "m_GameObject")?,
            fog_enabled: get_bool(v, "m_Fog")?,
            fog_color: get_model(v, "m_FogColor")?,
            fog_mode: get_i32(v, "m_FogMode")?,
            fog_density: get_f32(v, "m_FogDensity")?,
            linear_fog_start: get_f32(v, "m_LinearFogStart")?,
            linear_fog_end: get_f32(v, "m_LinearFogEnd")?,
            ambient_sky_color: get_model(v, "m_AmbientSkyColor")?,
            ambient_equator_color: get_model(v, "m_AmbientEquatorColor")?,
            ambient_ground_color: get_model(v, "m_AmbientGroundColor")?,
            ambient_intensity: get_f32(v, "m_AmbientIntensity")?,
            ambient_mode: get_i32(v, "m_AmbientMode")?,
            subtractive_shadow_color: get_model(v, "m_SubtractiveShadowColor")?,
            skybox_material: get_model(v, "m_SkyboxMaterial")?,
            halo_strength: get_f32(v, "m_HaloStrength")?,
            flare_fade_speed: get_f32(v, "m_FlareFadeSpeed")?,
            halo_texture: get_model(v, "m_HaloTexture")?,
            spot_cookie: get_model(v, "m_SpotCookie")?,
            default_reflection_mode: get_i32(v, "m_DefaultReflectionMode")?,
            default_reflection_resolution: get_i32(v, "m_DefaultReflectionResolution")?,
            reflection_bounces: get_i32(v, "m_ReflectionBounces")?,
            reflection_intensity: get_f32(v, "m_ReflectionIntensity")?,
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_GameObject", self.game_object.to_val()),
            ("m_Fog", Val::Bool(self.fog_enabled)),
            ("m_FogColor", self.fog_color.to_val()),
            ("m_FogMode", i(self.fog_mode)),
            ("m_FogDensity", Val::F32(self.fog_density)),
            ("m_LinearFogStart", Val::F32(self.linear_fog_start)),
            ("m_LinearFogEnd", Val::F32(self.linear_fog_end)),
            ("m_AmbientSkyColor", self.ambient_sky_color.to_val()),
            ("m_AmbientEquatorColor", self.ambient_equator_color.to_val()),
            ("m_AmbientGroundColor", self.ambient_ground_color.to_val()),
            ("m_AmbientIntensity", Val::F32(self.ambient_intensity)),
            ("m_AmbientMode", i(self.ambient_mode)),
            (
                "m_SubtractiveShadowColor",
                self.subtractive_shadow_color.to_val(),
            ),
            ("m_SkyboxMaterial", self.skybox_material.to_val()),
            ("m_HaloStrength", Val::F32(self.halo_strength)),
            ("m_FlareFadeSpeed", Val::F32(self.flare_fade_speed)),
            ("m_HaloTexture", self.halo_texture.to_val()),
            ("m_SpotCookie", self.spot_cookie.to_val()),
            ("m_DefaultReflectionMode", i(self.default_reflection_mode)),
            (
                "m_DefaultReflectionResolution",
                i(self.default_reflection_resolution),
            ),
            ("m_ReflectionBounces", i(self.reflection_bounces)),
            ("m_ReflectionIntensity", Val::F32(self.reflection_intensity)),
        ])
    }
}

impl Class for RenderSettings {
    const CLASS_ID: i32 = ids::RENDER_SETTINGS;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fog_and_ambient_mode_constants_are_distinct() {
        assert_ne!(fog_mode::NONE, fog_mode::LINEAR);
        assert_ne!(fog_mode::EXPONENTIAL, fog_mode::EXPONENTIAL2);
        assert_ne!(ambient_mode::SKYBOX, ambient_mode::FLAT);
        assert_ne!(ambient_mode::FLAT, ambient_mode::CUSTOM);
    }

    #[test]
    fn class_id_matches_unitys_render_settings() {
        assert_eq!(<RenderSettings as Class>::CLASS_ID, 104);
    }
}
