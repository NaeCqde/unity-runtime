//! `Shader` (class 48): parsed form name, properties, sub-shaders and pass names.
//!
//! The compiled program blob stays opaque in [`Shader::rest`]; only the editor-facing
//! `m_ParsedForm` is typed.

use super::ids;
use crate::fields::{
    f32s_val, field, get_f32, get_i32, get_model, get_models, get_string, get_strings, get_u32, i,
    models_val, obj, strings_val, u, Model, Residual,
};
use crate::object::Class;
use anyhow::{anyhow, Result};
use unity_asset_io::Val;

/// One entry of `m_PropInfo.m_Props` (`SerializedProperty`).
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderProp {
    /// Property name (`_MainTex`).
    pub name: String,
    /// Inspector description.
    pub description: String,
    /// `[Attributes]`.
    pub attributes: Vec<String>,
    /// `m_Type` (0 colour, 1 vector, 2 float, 3 range, 4 texture, 5 int).
    pub prop_type: i32,
    /// `m_Flags`.
    pub flags: u32,
    /// `m_DefValue[0..4]`.
    pub def_value: [f32; 4],
    /// `m_DefTexture.m_DefaultName`.
    pub def_texture_name: String,
    /// `m_DefTexture.m_TexDim`.
    pub def_texture_dim: i32,
}

/// A `SerializedSubShader`, kept as the raw value with typed accessors.
#[derive(Clone, Debug, PartialEq)]
pub struct SubShader(pub Val);

/// `m_ParsedForm` (`SerializedShader`).
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedForm {
    /// `m_Name` (e.g. `Hidden/foo/pass`).
    pub name: String,
    /// `m_CustomEditorName`.
    pub custom_editor_name: String,
    /// `m_FallbackName`.
    pub fallback_name: String,
    /// `m_KeywordNames`.
    pub keyword_names: Vec<String>,
    /// `m_PropInfo.m_Props`.
    pub props: Vec<ShaderProp>,
    /// `m_SubShaders`.
    pub sub_shaders: Vec<SubShader>,
    /// Fields not modelled above.
    pub rest: Residual,
}

/// A typed `Shader`.
#[derive(Clone, Debug, PartialEq)]
pub struct Shader {
    /// `m_Name`.
    pub name: String,
    /// `m_ParsedForm`.
    pub parsed_form: ParsedForm,
    /// Fields not modelled above (compressed blob, platforms, dependencies, ...).
    pub rest: Residual,
}

impl SubShader {
    /// `m_LOD`.
    pub fn lod(&self) -> Option<i64> {
        self.0.get("m_LOD").and_then(Val::as_i64)
    }

    /// The `m_State.m_Name` of every pass (empty strings for unnamed passes).
    pub fn pass_names(&self) -> Vec<String> {
        self.0
            .get("m_Passes")
            .and_then(Val::as_arr)
            .unwrap_or(&[])
            .iter()
            .map(|p| {
                p.dig(&["m_State", "m_Name"])
                    .and_then(Val::as_str)
                    .unwrap_or("")
                    .to_owned()
            })
            .collect()
    }
}

impl Model for SubShader {
    fn from_val(v: &Val) -> Result<Self> {
        Ok(SubShader(v.clone()))
    }
    fn to_val(&self) -> Val {
        self.0.clone()
    }
}

impl Model for ShaderProp {
    fn from_val(v: &Val) -> Result<Self> {
        let tex = field(v, "m_DefTexture")?;
        Ok(ShaderProp {
            name: get_string(v, "m_Name")?,
            description: get_string(v, "m_Description")?,
            attributes: get_strings(v, "m_Attributes")?,
            prop_type: get_i32(v, "m_Type")?,
            flags: get_u32(v, "m_Flags")?,
            def_value: [
                get_f32(v, "m_DefValue[0]")?,
                get_f32(v, "m_DefValue[1]")?,
                get_f32(v, "m_DefValue[2]")?,
                get_f32(v, "m_DefValue[3]")?,
            ],
            def_texture_name: get_string(tex, "m_DefaultName")?,
            def_texture_dim: get_i32(tex, "m_TexDim")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("m_Name", Val::Str(self.name.clone())),
            ("m_Description", Val::Str(self.description.clone())),
            ("m_Attributes", strings_val(&self.attributes)),
            ("m_Type", i(self.prop_type)),
            ("m_Flags", u(self.flags)),
            ("m_DefValue[0]", Val::F32(self.def_value[0])),
            ("m_DefValue[1]", Val::F32(self.def_value[1])),
            ("m_DefValue[2]", Val::F32(self.def_value[2])),
            ("m_DefValue[3]", Val::F32(self.def_value[3])),
            (
                "m_DefTexture",
                obj(vec![
                    ("m_DefaultName", Val::Str(self.def_texture_name.clone())),
                    ("m_TexDim", i(self.def_texture_dim)),
                ]),
            ),
        ])
    }
}

const FORM_MODELLED: &[&str] = &[
    "m_Name",
    "m_CustomEditorName",
    "m_FallbackName",
    "m_KeywordNames",
    "m_PropInfo",
    "m_SubShaders",
];

impl Model for ParsedForm {
    fn from_val(v: &Val) -> Result<Self> {
        let info = field(v, "m_PropInfo")?;
        Ok(ParsedForm {
            name: get_string(v, "m_Name")?,
            custom_editor_name: get_string(v, "m_CustomEditorName")?,
            fallback_name: get_string(v, "m_FallbackName")?,
            keyword_names: get_strings(v, "m_KeywordNames")?,
            props: get_models(info, "m_Props")?,
            sub_shaders: get_models(v, "m_SubShaders")?,
            rest: Residual::split(v, FORM_MODELLED)?,
        })
    }
    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_Name", Val::Str(self.name.clone())),
            (
                "m_CustomEditorName",
                Val::Str(self.custom_editor_name.clone()),
            ),
            ("m_FallbackName", Val::Str(self.fallback_name.clone())),
            ("m_KeywordNames", strings_val(&self.keyword_names)),
            (
                "m_PropInfo",
                obj(vec![("m_Props", models_val(&self.props))]),
            ),
            ("m_SubShaders", models_val(&self.sub_shaders)),
        ])
    }
}

impl Model for Shader {
    fn from_val(v: &Val) -> Result<Self> {
        if v.get("m_ParsedForm").is_none() {
            return Err(anyhow!("shader has no m_ParsedForm"));
        }
        Ok(Shader {
            name: get_string(v, "m_Name")?,
            parsed_form: get_model(v, "m_ParsedForm")?,
            rest: Residual::split(v, &["m_Name", "m_ParsedForm"])?,
        })
    }
    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_Name", Val::Str(self.name.clone())),
            ("m_ParsedForm", self.parsed_form.to_val()),
        ])
    }
}

impl Class for Shader {
    const CLASS_ID: i32 = ids::SHADER;
}

/// Default values of a property as a float array value (for display and tests).
pub fn def_value_val(p: &ShaderProp) -> Val {
    f32s_val(&p.def_value)
}
