//! `LODGroup` (class 205): distance levels of detail over a set of renderers.
//!
//! Each level carries the screen-relative height at which it stops being the
//! chosen level (`screenRelativeHeight`, the serialized name of the API's
//! `screenRelativeTransitionHeight`) and the renderers it shows. The last
//! level's height is the cull threshold: below it the whole group is culled.

use super::ids;
use crate::fields::{
    get_model, get_models, i, models_val, obj, opt_bool, opt_f32, opt_i32, opt_model, Model,
    Residual,
};
use crate::object::Class;
use crate::types::PPtr;
use anyhow::Result;
use unity_asset_io::Val;

/// The `LODFadeMode` values serialized into `m_FadeMode`.
pub mod fade_mode {
    /// Levels switch instantly.
    pub const NONE: i32 = 0;
    /// Adjacent levels cross-fade over the transition width.
    pub const CROSS_FADE: i32 = 1;
    /// SpeedTree wind-aware cross-fade.
    pub const SPEED_TREE: i32 = 2;
}

/// One level of a [`LodGroup`] (an element of `m_LODs`).
#[derive(Clone, Debug, PartialEq)]
pub struct Lod {
    /// `screenRelativeHeight`: this level is chosen while the group's projected
    /// screen height fraction is at least this (and below the previous level's).
    pub screen_relative_height: f32,
    /// `fadeTransitionWidth`: cross-fade band as a fraction of the height.
    pub fade_transition_width: f32,
    /// `renderers[].renderer`: the renderers shown at this level.
    pub renderers: Vec<PPtr>,
    /// Fields not modelled above.
    pub rest: Residual,
}

const LOD_MODELLED: &[&str] = &[
    "screenRelativeHeight",
    "screenRelativeTransitionHeight",
    "fadeTransitionWidth",
    "renderers",
];

impl Model for Lod {
    fn from_val(v: &Val) -> Result<Lod> {
        // The API name is accepted as a fallback: some exporters write it.
        let height = opt_f32(v, "screenRelativeHeight")?
            .or(opt_f32(v, "screenRelativeTransitionHeight")?)
            .unwrap_or(0.0);
        let mut renderers = Vec::new();
        if let Some(Val::Arr(entries)) = v.get("renderers") {
            for entry in entries {
                // Each entry is `{ renderer: PPtr }`; a bare PPtr is accepted too.
                let ptr = match entry.get("renderer") {
                    Some(p) => PPtr::from_val(p)?,
                    None => PPtr::from_val(entry)?,
                };
                renderers.push(ptr);
            }
        }
        Ok(Lod {
            screen_relative_height: height,
            fade_transition_width: opt_f32(v, "fadeTransitionWidth")?.unwrap_or(0.0),
            renderers,
            rest: Residual::split(v, LOD_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let entries: Vec<Val> = self
            .renderers
            .iter()
            .map(|p| obj(vec![("renderer", p.to_val())]))
            .collect();
        self.rest.assemble(vec![
            (
                "screenRelativeHeight",
                Val::F32(self.screen_relative_height),
            ),
            ("fadeTransitionWidth", Val::F32(self.fade_transition_width)),
            ("renderers", Val::Arr(entries)),
        ])
    }
}

/// A typed `LODGroup`.
#[derive(Clone, Debug, PartialEq)]
pub struct LodGroup {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_LODs`, highest detail first.
    pub lods: Vec<Lod>,
    /// `m_FadeMode`: one of [`fade_mode`].
    pub fade_mode: i32,
    /// `m_AnimateCrossFading`.
    pub animate_cross_fading: bool,
    /// `m_LastLODIsBillboard`.
    pub last_lod_is_billboard: bool,
    /// `m_LocalReferencePoint`, when serialized (the point screen height is
    /// measured from, in the group's local space).
    pub local_reference_point: Option<crate::math::Vec3>,
    /// `m_Size`: the group's local-space size Unity measures screen height from.
    pub size: Option<f32>,
    /// Fields not modelled above.
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_GameObject",
    "m_Enabled",
    "m_LODs",
    "m_FadeMode",
    "m_AnimateCrossFading",
    "m_LastLODIsBillboard",
    "m_LocalReferencePoint",
    "m_Size",
];

impl Model for LodGroup {
    fn from_val(v: &Val) -> Result<LodGroup> {
        Ok(LodGroup {
            game_object: get_model(v, "m_GameObject")?,
            enabled: crate::fields::opt_bool(v, "m_Enabled")?.unwrap_or(true),
            lods: if v.get("m_LODs").is_some() {
                get_models(v, "m_LODs")?
            } else {
                Vec::new()
            },
            fade_mode: opt_i32(v, "m_FadeMode")?.unwrap_or(fade_mode::NONE),
            animate_cross_fading: opt_bool(v, "m_AnimateCrossFading")?.unwrap_or(false),
            last_lod_is_billboard: opt_bool(v, "m_LastLODIsBillboard")?.unwrap_or(false),
            local_reference_point: opt_model(v, "m_LocalReferencePoint")?,
            size: opt_f32(v, "m_Size")?,
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = vec![
            ("m_GameObject", self.game_object.to_val()),
            ("m_Enabled", Val::Bool(self.enabled)),
            ("m_LODs", models_val(&self.lods)),
        ];
        if self.rest.should_emit("m_FadeMode") {
            modelled.push(("m_FadeMode", i(self.fade_mode)));
        }
        if self.rest.should_emit("m_AnimateCrossFading") {
            modelled.push(("m_AnimateCrossFading", Val::Bool(self.animate_cross_fading)));
        }
        if self.rest.should_emit("m_LastLODIsBillboard") {
            modelled.push((
                "m_LastLODIsBillboard",
                Val::Bool(self.last_lod_is_billboard),
            ));
        }
        if let Some(point) = self.local_reference_point {
            modelled.push(("m_LocalReferencePoint", point.to_val()));
        }
        if let Some(size) = self.size {
            modelled.push(("m_Size", Val::F32(size)));
        }
        self.rest.assemble(modelled)
    }
}

impl Class for LodGroup {
    const CLASS_ID: i32 = ids::LOD_GROUP;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::obj;

    fn sample() -> Val {
        obj(vec![
            (
                "m_GameObject",
                PPtr {
                    file_id: 0,
                    path_id: 10,
                }
                .to_val(),
            ),
            ("m_Enabled", Val::Bool(true)),
            (
                "m_LODs",
                Val::Arr(vec![
                    obj(vec![
                        ("screenRelativeHeight", Val::F32(0.5)),
                        ("fadeTransitionWidth", Val::F32(0.1)),
                        (
                            "renderers",
                            Val::Arr(vec![obj(vec![(
                                "renderer",
                                PPtr {
                                    file_id: 0,
                                    path_id: 11,
                                }
                                .to_val(),
                            )])]),
                        ),
                    ]),
                    obj(vec![
                        ("screenRelativeHeight", Val::F32(0.1)),
                        ("fadeTransitionWidth", Val::F32(0.0)),
                        (
                            "renderers",
                            Val::Arr(vec![obj(vec![(
                                "renderer",
                                PPtr {
                                    file_id: 0,
                                    path_id: 12,
                                }
                                .to_val(),
                            )])]),
                        ),
                    ]),
                ]),
            ),
            ("m_FadeMode", i(fade_mode::CROSS_FADE)),
            ("m_AnimateCrossFading", Val::Bool(true)),
        ])
    }

    #[test]
    fn reads_levels_renderers_and_fade_mode() {
        let group = LodGroup::from_val(&sample()).expect("parse");
        assert_eq!(group.lods.len(), 2);
        assert_eq!(group.lods[0].screen_relative_height, 0.5);
        assert_eq!(group.lods[0].fade_transition_width, 0.1);
        assert_eq!(group.lods[0].renderers[0].path_id, 11);
        assert_eq!(group.lods[1].renderers[0].path_id, 12);
        assert_eq!(group.fade_mode, fade_mode::CROSS_FADE);
        assert!(group.animate_cross_fading);
        let back = LodGroup::from_val(&group.to_val()).expect("re-parse");
        assert_eq!(back, group);
    }

    #[test]
    fn missing_optional_fields_default() {
        let v = obj(vec![(
            "m_GameObject",
            PPtr {
                file_id: 0,
                path_id: 1,
            }
            .to_val(),
        )]);
        let group = LodGroup::from_val(&v).expect("parse minimal");
        assert!(group.enabled);
        assert!(group.lods.is_empty());
        assert_eq!(group.fade_mode, fade_mode::NONE);
    }
}
