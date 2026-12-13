//! `Light` (class 108): the scene's light sources — type, colour, intensity and range.
//!
//! Field names and shapes follow Unity's own serialization; the reference layout is the `!u!108`
//! block of a real scene (`crates/unity-asset/tests/data/2022/scene_prefab_instance.unity`).
//! Fields Unity writes that this class does not model stay reachable through [`Residual`].

use super::ids;
use crate::fields::{get_bool, get_f32, get_i32, get_model, i, Model, Residual};
use crate::object::Class;
use crate::types::{Color, PPtr};
use anyhow::Result;
use unity_asset_io::Val;

/// The Unity `LightType` values as they are serialized into `m_Type`.
///
/// Unity's C# enum declaration order is what lands in the file; Phase 1 of the renderer consumes
/// Spot / Directional / Point and treats anything else as unlit decoration.
pub mod light_type {
    /// Cone-shaped spot light.
    pub const SPOT: i32 = 0;
    /// Infinitely distant directional light (the sun).
    pub const DIRECTIONAL: i32 = 1;
    /// Omnidirectional point light.
    pub const POINT: i32 = 2;
    /// Rectangle-shaped area light.
    pub const RECTANGLE: i32 = 3;
}

/// The shadow sub-structure of a `Light` (`m_Shadows`).
#[derive(Clone, Debug, PartialEq)]
pub struct LightShadows {
    /// `m_Type`: 0 = no shadows, 1 = hard, 2 = soft.
    pub shadow_type: i32,
    /// `m_Resolution`: -1 inherits from quality settings.
    pub resolution: i32,
    /// `m_CustomResolution`: -1 disables the override.
    pub custom_resolution: i32,
    /// `m_Strength`: shadow darkness multiplier.
    pub strength: f32,
    /// `m_Bias`.
    pub bias: f32,
    /// `m_NormalBias`.
    pub normal_bias: f32,
    /// `m_NearPlane`.
    pub near_plane: f32,
}

impl Model for LightShadows {
    fn from_val(v: &Val) -> Result<LightShadows> {
        Ok(LightShadows {
            shadow_type: get_i32(v, "m_Type")?,
            resolution: get_i32(v, "m_Resolution")?,
            custom_resolution: get_i32(v, "m_CustomResolution")?,
            strength: get_f32(v, "m_Strength")?,
            bias: get_f32(v, "m_Bias")?,
            normal_bias: get_f32(v, "m_NormalBias")?,
            near_plane: get_f32(v, "m_NearPlane")?,
        })
    }

    fn to_val(&self) -> Val {
        crate::fields::obj(vec![
            ("m_Type", i(self.shadow_type)),
            ("m_Resolution", i(self.resolution)),
            ("m_CustomResolution", i(self.custom_resolution)),
            ("m_Strength", Val::F32(self.strength)),
            ("m_Bias", Val::F32(self.bias)),
            ("m_NormalBias", Val::F32(self.normal_bias)),
            ("m_NearPlane", Val::F32(self.near_plane)),
        ])
    }
}

/// A typed `Light`.
#[derive(Clone, Debug, PartialEq)]
pub struct Light {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_Type`: one of [`light_type`].
    pub light_type: i32,
    /// `m_Shape`: 0 = round cookie shape.
    pub shape: i32,
    /// `m_Color`: the light's colour (alpha is unused by Unity).
    pub color: Color,
    /// `m_Intensity`: brightness multiplier in Unity's units.
    pub intensity: f32,
    /// `m_Range`: cutoff distance; ignored by directional lights.
    pub range: f32,
    /// `m_SpotAngle`: full cone angle in degrees; spot lights only.
    pub spot_angle: f32,
    /// `m_InnerSpotAngle`: fully-lit inner cone angle in degrees.
    pub inner_spot_angle: f32,
    /// `m_CookieSize`.
    pub cookie_size: f32,
    /// `m_Shadows`.
    pub shadows: LightShadows,
    /// Fields not modelled above (bounce intensity, colour temperature, shadow radius/angle and
    /// whatever newer serialized versions add).
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_GameObject",
    "m_Enabled",
    "m_Type",
    "m_Shape",
    "m_Color",
    "m_Intensity",
    "m_Range",
    "m_SpotAngle",
    "m_InnerSpotAngle",
    "m_CookieSize",
    "m_Shadows",
];

impl Model for Light {
    fn from_val(v: &Val) -> Result<Light> {
        Ok(Light {
            game_object: get_model(v, "m_GameObject")?,
            enabled: get_bool(v, "m_Enabled")?,
            light_type: get_i32(v, "m_Type")?,
            shape: get_i32(v, "m_Shape")?,
            color: get_model(v, "m_Color")?,
            intensity: get_f32(v, "m_Intensity")?,
            range: get_f32(v, "m_Range")?,
            spot_angle: get_f32(v, "m_SpotAngle")?,
            inner_spot_angle: get_f32(v, "m_InnerSpotAngle")?,
            cookie_size: get_f32(v, "m_CookieSize")?,
            shadows: get_model(v, "m_Shadows")?,
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_GameObject", self.game_object.to_val()),
            ("m_Enabled", Val::Bool(self.enabled)),
            ("m_Type", i(self.light_type)),
            ("m_Shape", i(self.shape)),
            ("m_Color", self.color.to_val()),
            ("m_Intensity", Val::F32(self.intensity)),
            ("m_Range", Val::F32(self.range)),
            ("m_SpotAngle", Val::F32(self.spot_angle)),
            ("m_InnerSpotAngle", Val::F32(self.inner_spot_angle)),
            ("m_CookieSize", Val::F32(self.cookie_size)),
            ("m_Shadows", self.shadows.to_val()),
        ])
    }
}

impl Class for Light {
    const CLASS_ID: i32 = ids::LIGHT;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::{i, obj};

    /// The `!u!108` block of the repository's real 2022 scene, trimmed to the modelled fields.
    fn sample_val() -> Val {
        obj(vec![
            (
                "m_GameObject",
                PPtr {
                    file_id: 0,
                    path_id: 1635640743,
                }
                .to_val(),
            ),
            ("m_Enabled", true.to_val()),
            ("m_Type", light_type::DIRECTIONAL.to_val()),
            ("m_Shape", 0i32.to_val()),
            (
                "m_Color",
                Color {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                }
                .to_val(),
            ),
            ("m_Intensity", 1.0f32.to_val()),
            ("m_Range", 10.0f32.to_val()),
            ("m_SpotAngle", 30.0f32.to_val()),
            ("m_InnerSpotAngle", 21.80208f32.to_val()),
            ("m_CookieSize", 10.0f32.to_val()),
            (
                "m_Shadows",
                LightShadows {
                    shadow_type: 0,
                    resolution: -1,
                    custom_resolution: -1,
                    strength: 1.0,
                    bias: 0.05,
                    normal_bias: 0.4,
                    near_plane: 0.2,
                }
                .to_val(),
            ),
        ])
    }

    #[test]
    fn reads_a_real_directional_light() {
        let light = Light::from_val(&sample_val()).expect("parse");
        assert_eq!(light.light_type, light_type::DIRECTIONAL);
        assert!(light.enabled);
        assert_eq!(light.color.r, 1.0);
        assert_eq!(light.intensity, 1.0);
        assert_eq!(light.range, 10.0);
        assert_eq!(light.spot_angle, 30.0);
        assert_eq!(light.shadows.resolution, -1);
        assert_eq!(light.shadows.normal_bias, 0.4);
    }

    #[test]
    fn round_trips_through_val() {
        let light = Light::from_val(&sample_val()).expect("parse");
        let back = Light::from_val(&light.to_val()).expect("re-parse");
        assert_eq!(back, light);
    }

    #[test]
    fn unmodelled_fields_survive_in_the_residual() {
        let mut v = sample_val();
        // Unity serializedVersion 10 also writes these; they must land in `rest`, not fail parsing.
        match &mut v {
            Val::Obj(fields) => fields.push(("m_BounceIntensity".to_string(), i(2))),
            _ => panic!("expected an object val"),
        }
        let light = Light::from_val(&v).expect("parse with extras");
        assert!(light.rest.get("m_BounceIntensity").is_some());
    }

    #[test]
    fn spot_and_point_types_are_distinct_values() {
        assert_ne!(light_type::SPOT, light_type::DIRECTIONAL);
        assert_ne!(light_type::DIRECTIONAL, light_type::POINT);
    }
}
