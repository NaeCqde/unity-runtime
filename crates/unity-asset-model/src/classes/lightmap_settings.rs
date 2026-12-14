//! `LightmapSettings` (class 157): the baked-lighting configuration of a scene — the lightmap
//! textures a [`super::renderer::Renderer`]'s `m_LightmapIndex` selects from, and how they were
//! baked.
//!
//! Field names follow Unity's own serialization. The editor YAML form of a scene (see the
//! `!u!157` block of `crates/unity-asset/tests/data/2022/scene_prefab_instance.unity`) carries
//! mostly bake-time settings (`m_GISettings`, `m_LightmapEditorSettings`) and no texture array;
//! the runtime form inside a built bundle instead carries `m_LightmapsMode`, `m_LightProbes` and
//! the `m_Lightmaps` array. Every field is therefore optional here: whichever form was read, the
//! fields it does not carry stay `None` / empty and the rest survives through [`Residual`].

use super::ids;
use crate::fields::{get_models, i, models_val, opt_i32, Model, Residual};
use crate::object::Class;
use crate::types::{opt_pptr, PPtr};
use anyhow::Result;
use unity_asset_io::Val;

/// The Unity `LightmapsMode` values as they are serialized into `m_LightmapsMode`.
///
/// Unity's public enum declaration order is `NonDirectional = 0, CombinedDirectional = 1`; same
/// primary-source caveat as the `fog_mode` constants in [`super::render_settings`]. A value
/// outside this set means "a mode newer than this library models" and must be treated as unknown.
pub mod lightmaps_mode {
    /// Colour only: the lightmap holds the baked irradiance and no direction information.
    pub const NON_DIRECTIONAL: i32 = 0;
    /// Colour plus a dominant-direction texture (`m_LightmapDir`) per lightmap, so the baked
    /// light can still react to the surface normal (normal maps keep working on baked surfaces).
    pub const COMBINED_DIRECTIONAL: i32 = 1;
}

/// One entry of `m_Lightmaps`: the textures baked into one lightmap atlas page.
///
/// A [`super::renderer::Renderer`]'s `m_LightmapIndex` is an index into this array, and its
/// `m_LightmapScaleOffset` maps the mesh's second UV set into this page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightmapData {
    /// `m_LightmapColor`: the baked irradiance texture.
    pub color: Option<PPtr>,
    /// `m_LightmapDir`: the dominant-direction texture; present only in
    /// [`lightmaps_mode::COMBINED_DIRECTIONAL`].
    pub direction: Option<PPtr>,
    /// `m_ShadowMask`: the baked shadow-mask texture (mixed lighting); may be absent.
    pub shadow_mask: Option<PPtr>,
    /// Fields not modelled above.
    pub rest: Residual,
}

const DATA_MODELLED: &[&str] = &["m_LightmapColor", "m_LightmapDir", "m_ShadowMask"];

impl Model for LightmapData {
    fn from_val(v: &Val) -> Result<LightmapData> {
        Ok(LightmapData {
            color: opt_pptr(v, "m_LightmapColor")?,
            direction: opt_pptr(v, "m_LightmapDir")?,
            shadow_mask: opt_pptr(v, "m_ShadowMask")?,
            rest: Residual::split(v, DATA_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut f = Vec::new();
        if let Some(p) = &self.color {
            f.push(("m_LightmapColor", p.to_val()));
        }
        if let Some(p) = &self.direction {
            f.push(("m_LightmapDir", p.to_val()));
        }
        if let Some(p) = &self.shadow_mask {
            f.push(("m_ShadowMask", p.to_val()));
        }
        self.rest.assemble(f)
    }
}

/// A typed `LightmapSettings`. There is exactly one per scene.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightmapSettings {
    /// `m_GameObject`, when the serialized form carries one (the editor YAML form does not).
    pub game_object: Option<PPtr>,
    /// `m_LightmapsMode`: one of [`lightmaps_mode`]; absent in the editor YAML form.
    pub lightmaps_mode: Option<i32>,
    /// `m_LightProbes`: the scene's baked light-probe data, when present.
    pub light_probes: Option<PPtr>,
    /// `m_Lightmaps`: the baked lightmap atlas pages, in `m_LightmapIndex` order. Empty in the
    /// editor YAML form, where the pages live in the lighting data asset instead.
    pub lightmaps: Vec<LightmapData>,
    /// `m_LightingDataAsset`: the asset holding the baked data in the editor form.
    pub lighting_data_asset: Option<PPtr>,
    /// `m_LightingSettings`: the lighting settings asset, when present.
    pub lighting_settings: Option<PPtr>,
    /// Fields not modelled above (the GI and lightmap-editor bake settings and whatever newer
    /// serialized versions add).
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_GameObject",
    "m_LightmapsMode",
    "m_LightProbes",
    "m_Lightmaps",
    "m_LightingDataAsset",
    "m_LightingSettings",
];

impl LightmapSettings {
    /// The effective [`lightmaps_mode`]: the serialized value, or
    /// [`lightmaps_mode::NON_DIRECTIONAL`] when the form that was read did not carry one.
    pub fn mode(&self) -> i32 {
        self.lightmaps_mode
            .unwrap_or(lightmaps_mode::NON_DIRECTIONAL)
    }

    /// Whether the baked lightmaps carry dominant-direction textures.
    pub fn is_directional(&self) -> bool {
        self.mode() == lightmaps_mode::COMBINED_DIRECTIONAL
    }
}

impl Model for LightmapSettings {
    fn from_val(v: &Val) -> Result<LightmapSettings> {
        Ok(LightmapSettings {
            game_object: opt_pptr(v, "m_GameObject")?,
            lightmaps_mode: opt_i32(v, "m_LightmapsMode")?,
            light_probes: opt_pptr(v, "m_LightProbes")?,
            lightmaps: if v.get("m_Lightmaps").is_some() {
                get_models(v, "m_Lightmaps")?
            } else {
                Vec::new()
            },
            lighting_data_asset: opt_pptr(v, "m_LightingDataAsset")?,
            lighting_settings: opt_pptr(v, "m_LightingSettings")?,
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut f = Vec::new();
        if let Some(p) = &self.game_object {
            f.push(("m_GameObject", p.to_val()));
        }
        if let Some(m) = self.lightmaps_mode {
            f.push(("m_LightmapsMode", i(m)));
        }
        if let Some(p) = &self.light_probes {
            f.push(("m_LightProbes", p.to_val()));
        }
        if self.rest.should_emit("m_Lightmaps") || !self.lightmaps.is_empty() {
            f.push(("m_Lightmaps", models_val(&self.lightmaps)));
        }
        if let Some(p) = &self.lighting_data_asset {
            f.push(("m_LightingDataAsset", p.to_val()));
        }
        if let Some(p) = &self.lighting_settings {
            f.push(("m_LightingSettings", p.to_val()));
        }
        self.rest.assemble(f)
    }
}

impl Class for LightmapSettings {
    const CLASS_ID: i32 = ids::LIGHTMAP_SETTINGS;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::obj;

    fn pptr(path_id: i64) -> PPtr {
        PPtr {
            file_id: 0,
            path_id,
        }
    }

    /// The runtime (built-bundle) form: mode, probes and two atlas pages, the second without a
    /// direction or shadow-mask texture.
    fn runtime_val() -> Val {
        obj(vec![
            ("m_GameObject", pptr(7).to_val()),
            ("m_LightmapsMode", i(lightmaps_mode::COMBINED_DIRECTIONAL)),
            ("m_LightProbes", pptr(8).to_val()),
            (
                "m_Lightmaps",
                Val::Arr(vec![
                    obj(vec![
                        ("m_LightmapColor", pptr(101).to_val()),
                        ("m_LightmapDir", pptr(102).to_val()),
                        ("m_ShadowMask", pptr(103).to_val()),
                    ]),
                    obj(vec![("m_LightmapColor", pptr(201).to_val())]),
                ]),
            ),
            ("m_LightingDataAsset", pptr(0).to_val()),
        ])
    }

    #[test]
    fn reads_the_runtime_form() {
        let s = LightmapSettings::from_val(&runtime_val()).expect("parse");
        assert_eq!(s.game_object, Some(pptr(7)));
        assert!(s.is_directional());
        assert_eq!(s.light_probes, Some(pptr(8)));
        assert_eq!(s.lightmaps.len(), 2);
        assert_eq!(s.lightmaps[0].color, Some(pptr(101)));
        assert_eq!(s.lightmaps[0].direction, Some(pptr(102)));
        assert_eq!(s.lightmaps[0].shadow_mask, Some(pptr(103)));
        assert_eq!(s.lightmaps[1].color, Some(pptr(201)));
        assert_eq!(s.lightmaps[1].direction, None);
        assert_eq!(s.lightmaps[1].shadow_mask, None);
    }

    #[test]
    fn round_trips_through_val() {
        let s = LightmapSettings::from_val(&runtime_val()).expect("parse");
        let back = LightmapSettings::from_val(&s.to_val()).expect("re-parse");
        assert_eq!(back, s);
    }

    #[test]
    fn the_editor_form_parses_with_bake_settings_in_the_residual() {
        // The `!u!157` block of the repository's real 2022 scene, trimmed: no game object, no
        // mode, no texture array — only bake settings and the data-asset reference.
        let v = obj(vec![
            ("m_GIWorkflowMode", i(1)),
            (
                "m_GISettings",
                obj(vec![("m_EnableBakedLightmaps", Val::Bool(true))]),
            ),
            ("m_LightingDataAsset", pptr(0).to_val()),
            ("m_LightingSettings", pptr(0).to_val()),
        ]);
        let s = LightmapSettings::from_val(&v).expect("parse editor form");
        assert_eq!(s.game_object, None);
        assert_eq!(s.mode(), lightmaps_mode::NON_DIRECTIONAL);
        assert!(!s.is_directional());
        assert!(s.lightmaps.is_empty());
        assert!(s.rest.get("m_GISettings").is_some());
        let back = LightmapSettings::from_val(&s.to_val()).expect("re-parse");
        assert_eq!(back, s);
    }

    #[test]
    fn class_id_matches_unitys_lightmap_settings() {
        assert_eq!(<LightmapSettings as Class>::CLASS_ID, 157);
    }
}
