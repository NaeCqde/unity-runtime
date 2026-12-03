//! `MonoBehaviour` (114): script reference plus a generic field tree.

use super::ids;
use crate::fields::{get_bool, get_model, Model, Residual};
use crate::object::Class;
use crate::types::PPtr;
use anyhow::Result;
use unity_asset_io::Val;

/// A typed `MonoBehaviour`. The script-defined fields stay as a generic tree in `rest`.
#[derive(Clone, Debug, PartialEq)]
pub struct MonoBehaviour {
    /// `m_GameObject` (null for ScriptableObjects).
    pub game_object: PPtr,
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_Script`: the `MonoScript` that defines the fields.
    pub script: PPtr,
    /// `m_Name`, when present.
    pub name: Option<String>,
    /// Everything else, including the script-defined fields.
    pub rest: Residual,
}

const MODELLED: &[&str] = &["m_GameObject", "m_Enabled", "m_Script", "m_Name"];

impl MonoBehaviour {
    /// The script-defined fields in declaration order.
    pub fn fields(&self) -> &[(String, Val)] {
        self.rest.extra()
    }

    /// One script-defined field by name.
    pub fn field(&self, name: &str) -> Option<&Val> {
        self.rest.get(name)
    }
}

impl Model for MonoBehaviour {
    fn from_val(v: &Val) -> Result<MonoBehaviour> {
        Ok(MonoBehaviour {
            game_object: get_model(v, "m_GameObject")?,
            enabled: get_bool(v, "m_Enabled")?,
            script: get_model(v, "m_Script")?,
            name: v.get("m_Name").and_then(Val::as_str).map(str::to_owned),
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut f = vec![
            ("m_GameObject", self.game_object.to_val()),
            ("m_Enabled", Val::Bool(self.enabled)),
            ("m_Script", self.script.to_val()),
        ];
        if let Some(n) = &self.name {
            f.push(("m_Name", Val::Str(n.clone())));
        }
        self.rest.assemble(f)
    }
}

impl Class for MonoBehaviour {
    const CLASS_ID: i32 = ids::MONO_BEHAVIOUR;
}
