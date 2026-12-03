//! `Material` (class 21): shader reference and the typed property sheet.

use super::ids;
use crate::fields::{
    field, get_i32, get_model, get_string, get_strings, get_u32, i, obj, strings_val, Model,
    Residual,
};
use crate::math::Vec2;
use crate::object::Class;
use crate::types::{Color, PPtr};
use anyhow::{anyhow, Result};
use unity_asset_io::Val;

/// A texture slot of a material (`UnityTexEnv`).
#[derive(Clone, Debug, PartialEq)]
pub struct TexEnv {
    /// `m_Texture`.
    pub texture: PPtr,
    /// `m_Scale` (UV tiling).
    pub scale: Vec2,
    /// `m_Offset` (UV offset).
    pub offset: Vec2,
}

/// `UnityPropertySheet`: properties by name, in file order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PropertySheet {
    /// `m_TexEnvs`.
    pub tex_envs: Vec<(String, TexEnv)>,
    /// `m_Ints`.
    pub ints: Vec<(String, i32)>,
    /// `m_Floats`.
    pub floats: Vec<(String, f32)>,
    /// `m_Colors`.
    pub colors: Vec<(String, Color)>,
}

/// A typed `Material`.
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    /// `m_Name`.
    pub name: String,
    /// `m_Shader`.
    pub shader: PPtr,
    /// `m_ValidKeywords`.
    pub valid_keywords: Vec<String>,
    /// `m_LightmapFlags`.
    pub lightmap_flags: u32,
    /// `m_CustomRenderQueue`.
    pub custom_render_queue: i32,
    /// `m_SavedProperties`.
    pub saved: PropertySheet,
    /// Fields not modelled above.
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_Name",
    "m_Shader",
    "m_ValidKeywords",
    "m_LightmapFlags",
    "m_CustomRenderQueue",
    "m_SavedProperties",
];

impl Model for TexEnv {
    fn from_val(v: &Val) -> Result<Self> {
        Ok(TexEnv {
            texture: get_model(v, "m_Texture")?,
            scale: get_model(v, "m_Scale")?,
            offset: get_model(v, "m_Offset")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("m_Texture", self.texture.to_val()),
            ("m_Scale", self.scale.to_val()),
            ("m_Offset", self.offset.to_val()),
        ])
    }
}

fn named<T>(v: &Val, name: &str, f: impl Fn(&Val) -> Result<T>) -> Result<Vec<(String, T)>> {
    field(v, name)?
        .as_arr()
        .ok_or_else(|| anyhow!("`{name}` is not an array"))?
        .iter()
        .map(|e| {
            let key = get_string(e, "first")?;
            Ok((key, f(field(e, "second")?)?))
        })
        .collect()
}

fn named_val<T>(items: &[(String, T)], f: impl Fn(&T) -> Val) -> Val {
    Val::Arr(
        items
            .iter()
            .map(|(k, t)| obj(vec![("first", Val::Str(k.clone())), ("second", f(t))]))
            .collect(),
    )
}

impl Model for PropertySheet {
    fn from_val(v: &Val) -> Result<Self> {
        Ok(PropertySheet {
            tex_envs: named(v, "m_TexEnvs", TexEnv::from_val)?,
            ints: named(v, "m_Ints", |x| {
                x.as_i64()
                    .map(|n| n as i32)
                    .ok_or_else(|| anyhow!("not an int"))
            })?,
            floats: named(v, "m_Floats", |x| {
                x.as_f32().ok_or_else(|| anyhow!("not a float"))
            })?,
            colors: named(v, "m_Colors", Color::from_val)?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("m_TexEnvs", named_val(&self.tex_envs, Model::to_val)),
            ("m_Ints", named_val(&self.ints, |&n| i(n))),
            ("m_Floats", named_val(&self.floats, |&f| Val::F32(f))),
            ("m_Colors", named_val(&self.colors, Model::to_val)),
        ])
    }
}

impl PropertySheet {
    /// A float property by name.
    pub fn float(&self, name: &str) -> Option<f32> {
        self.floats.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
    }

    /// An int property by name.
    pub fn int(&self, name: &str) -> Option<i32> {
        self.ints.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
    }

    /// A colour property by name.
    pub fn color(&self, name: &str) -> Option<Color> {
        self.colors.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
    }

    /// A texture slot by name.
    pub fn tex_env(&self, name: &str) -> Option<&TexEnv> {
        self.tex_envs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v)
    }
}

impl Model for Material {
    fn from_val(v: &Val) -> Result<Self> {
        Ok(Material {
            name: get_string(v, "m_Name")?,
            shader: get_model(v, "m_Shader")?,
            valid_keywords: get_strings(v, "m_ValidKeywords")?,
            lightmap_flags: get_u32(v, "m_LightmapFlags")?,
            custom_render_queue: get_i32(v, "m_CustomRenderQueue")?,
            saved: get_model(v, "m_SavedProperties")?,
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_Name", Val::Str(self.name.clone())),
            ("m_Shader", self.shader.to_val()),
            ("m_ValidKeywords", strings_val(&self.valid_keywords)),
            ("m_LightmapFlags", crate::fields::u(self.lightmap_flags)),
            ("m_CustomRenderQueue", i(self.custom_render_queue)),
            ("m_SavedProperties", self.saved.to_val()),
        ])
    }
}

impl Class for Material {
    const CLASS_ID: i32 = ids::MATERIAL;
}
