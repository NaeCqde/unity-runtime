//! `GameObject` (class 1): name, flags and the component list.

use super::ids;
use crate::fields::{field, get_bool, get_model, get_string, get_u32, obj, u, Model, Residual};
use crate::object::Class;
use crate::types::PPtr;
use anyhow::{anyhow, Result};
use unity_asset_io::Val;

/// A typed `GameObject`.
#[derive(Clone, Debug, PartialEq)]
pub struct GameObject {
    /// `m_Name`.
    pub name: String,
    /// `m_IsActive`.
    pub is_active: bool,
    /// `m_Layer`.
    pub layer: u32,
    /// `m_Tag`.
    pub tag: u32,
    /// `m_Component`: one `PPtr<Component>` per `ComponentPair`.
    pub components: Vec<PPtr>,
    /// Fields not modelled above.
    pub rest: Residual,
}

const MODELLED: &[&str] = &["m_Name", "m_IsActive", "m_Layer", "m_Tag", "m_Component"];

impl Model for GameObject {
    fn from_val(v: &Val) -> Result<GameObject> {
        let comps = field(v, "m_Component")?
            .as_arr()
            .ok_or_else(|| anyhow!("m_Component is not an array"))?;
        let components = comps
            .iter()
            .map(|c| get_model::<PPtr>(c, "component"))
            .collect::<Result<Vec<_>>>()?;
        Ok(GameObject {
            name: get_string(v, "m_Name")?,
            is_active: get_bool(v, "m_IsActive")?,
            layer: get_u32(v, "m_Layer")?,
            tag: get_u32(v, "m_Tag")?,
            components,
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let comps = self
            .components
            .iter()
            .map(|c| obj(vec![("component", c.to_val())]))
            .collect();
        self.rest.assemble(vec![
            ("m_Name", Val::Str(self.name.clone())),
            ("m_IsActive", Val::Bool(self.is_active)),
            ("m_Layer", u(self.layer)),
            ("m_Tag", u(self.tag)),
            ("m_Component", Val::Arr(comps)),
        ])
    }
}

impl Class for GameObject {
    const CLASS_ID: i32 = ids::GAME_OBJECT;
}
