//! `MonoBehaviour` (114): script reference plus a generic field tree.

use super::ids;
use crate::fields::{get_bool, get_model, Model, Residual};
use crate::object::Class;
use crate::types::PPtr;
use anyhow::Result;
use unity_asset_io::{Reader, Val};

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

    /// `m_Script`'s path id, read from a body without a type tree.
    ///
    /// `m_Enabled` (one byte) is followed by three bytes of alignment before the pointer, so
    /// `m_Script` sits at 16, not 13.
    pub fn script_from_bytes(body: &[u8]) -> Result<i64> {
        let mut r = Reader::new(body);
        r.skip(12)?; // m_GameObject
        r.skip(4)?; // m_Enabled and its three bytes of alignment
        r.i32()?; // m_Script.m_FileID
        r.i64() // m_Script.m_PathID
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::{i, obj};

    #[test]
    fn reads_the_script_of_a_body_without_a_tree() {
        let mut b = Vec::new();
        b.extend_from_slice(&[0u8; 12]); // m_GameObject
        b.push(1); // m_Enabled
        b.extend_from_slice(&[0u8; 3]); // alignment
        b.extend_from_slice(&0i32.to_le_bytes()); // m_Script.m_FileID
        b.extend_from_slice(&12345i64.to_le_bytes()); // m_Script.m_PathID
        b.extend_from_slice(&[0xffu8; 8]); // the script-defined fields that follow
        assert_eq!(MonoBehaviour::script_from_bytes(&b).expect("script"), 12345);
    }

    #[test]
    fn a_truncated_body_is_an_error() {
        assert!(MonoBehaviour::script_from_bytes(&[0u8; 15]).is_err());
    }

    #[test]
    fn type_tree_path_still_reads_the_script() {
        let v = obj(vec![
            (
                "m_GameObject",
                obj(vec![("m_FileID", i(0)), ("m_PathID", i(0))]),
            ),
            ("m_Enabled", Val::Bool(true)),
            (
                "m_Script",
                obj(vec![("m_FileID", i(0)), ("m_PathID", i(12345))]),
            ),
        ]);
        let mb = MonoBehaviour::from_val(&v).expect("mono behaviour");
        assert!(mb.enabled);
        assert_eq!(mb.script.path_id, 12345);
        assert!(mb.fields().is_empty());
    }
}
