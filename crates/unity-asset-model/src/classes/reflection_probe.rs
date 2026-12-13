//! `ReflectionProbe` (class 215): a cubemap capture volume placed in the scene.
//!
//! Phase 1 of the renderer only parses these; nothing consumes them yet, so the class models the
//! identity fields and leaves every capture setting (box size, intensity, clear flags, texture
//! override) reachable through [`Residual`] until a stage that needs them lands.

use super::ids;
use crate::fields::{get_bool, get_model, Model, Residual};
use crate::object::Class;
use crate::types::PPtr;
use anyhow::Result;
use unity_asset_io::Val;

/// A typed `ReflectionProbe`.
#[derive(Clone, Debug, PartialEq)]
pub struct ReflectionProbe {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Enabled`: whether the probe contributes at all.
    pub enabled: bool,
    /// Fields not modelled above (`m_BoxSize`, `m_Intensity`, `m_ClearFlags`, `m_RefreshMode`, …).
    pub rest: Residual,
}

const MODELLED: &[&str] = &["m_GameObject", "m_Enabled"];

impl Model for ReflectionProbe {
    fn from_val(v: &Val) -> Result<ReflectionProbe> {
        Ok(ReflectionProbe {
            game_object: get_model(v, "m_GameObject")?,
            enabled: get_bool(v, "m_Enabled")?,
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_GameObject", self.game_object.to_val()),
            ("m_Enabled", Val::Bool(self.enabled)),
        ])
    }
}

impl Class for ReflectionProbe {
    const CLASS_ID: i32 = ids::REFLECTION_PROBE;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_id_matches_unitys_reflection_probe() {
        assert_eq!(<ReflectionProbe as Class>::CLASS_ID, 215);
    }

    #[test]
    fn capture_settings_survive_in_the_residual() {
        let v = crate::fields::obj(vec![
            (
                "m_GameObject",
                PPtr {
                    file_id: 0,
                    path_id: 7,
                }
                .to_val(),
            ),
            ("m_Enabled", Val::Bool(true)),
        ]);
        let mut v = v;
        match &mut v {
            Val::Obj(fields) => fields.push(("m_Intensity".to_string(), crate::fields::i(1))),
            _ => panic!("expected an object val"),
        }
        let probe = ReflectionProbe::from_val(&v).expect("parse with extras");
        assert!(probe.rest.get("m_Intensity").is_some());
    }
}
