//! `MonoScript` (class 115): C# class name, namespace and assembly reference.

use super::ids;
use crate::fields::{get_string, opt_string, Model, Residual};
use crate::object::Class;
use anyhow::Result;
use unity_asset_io::Val;

/// A typed `MonoScript` (class 115).
#[derive(Clone, Debug, PartialEq)]
pub struct MonoScript {
    /// `m_Name`.
    pub name: String,
    /// `m_ClassName`.
    pub class_name: String,
    /// `m_Namespace` (default empty).
    pub namespace: String,
    /// `m_AssemblyName` (default empty).
    pub assembly_name: String,
    /// Fields not modelled above.
    pub rest: Residual,
}

const MODELLED: &[&str] = &["m_Name", "m_ClassName", "m_Namespace", "m_AssemblyName"];

impl Model for MonoScript {
    fn from_val(v: &Val) -> Result<MonoScript> {
        Ok(MonoScript {
            name: get_string(v, "m_Name")?,
            class_name: get_string(v, "m_ClassName")?,
            namespace: opt_string(v, "m_Namespace")?.unwrap_or_default(),
            assembly_name: opt_string(v, "m_AssemblyName")?.unwrap_or_default(),
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut f = vec![
            ("m_Name", Val::Str(self.name.clone())),
            ("m_ClassName", Val::Str(self.class_name.clone())),
        ];
        if self.rest.should_emit("m_Namespace") {
            f.push(("m_Namespace", Val::Str(self.namespace.clone())));
        }
        if self.rest.should_emit("m_AssemblyName") {
            f.push(("m_AssemblyName", Val::Str(self.assembly_name.clone())));
        }
        self.rest.assemble(f)
    }
}

impl Class for MonoScript {
    const CLASS_ID: i32 = ids::MONO_SCRIPT;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::{i, obj};

    #[test]
    fn mono_script_round_trip() {
        let v = obj(vec![
            ("m_Name", Val::Str("Image".into())),
            ("m_ExecutionOrder", i(0)),
            ("m_ClassName", Val::Str("Image".into())),
            ("m_Namespace", Val::Str("UnityEngine.UI".into())),
            ("m_AssemblyName", Val::Str("UnityEngine.UI.dll".into())),
        ]);
        let ms = MonoScript::from_val(&v).expect("parse MonoScript");
        assert_eq!(ms.name, "Image");
        assert_eq!(ms.class_name, "Image");
        assert_eq!(ms.namespace, "UnityEngine.UI");
        assert_eq!(ms.assembly_name, "UnityEngine.UI.dll");
        assert!(v.identical(&ms.to_val()));
    }

    #[test]
    fn mono_script_optional_fields() {
        let v = obj(vec![
            ("m_Name", Val::Str("Custom".into())),
            ("m_ClassName", Val::Str("Custom".into())),
        ]);
        let ms = MonoScript::from_val(&v).expect("parse minimal MonoScript");
        assert!(ms.namespace.is_empty());
        assert!(ms.assembly_name.is_empty());
        assert!(v.identical(&ms.to_val()));
    }
}
