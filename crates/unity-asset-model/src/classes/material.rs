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
use unity_asset_io::{Reader, Val};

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

/// A `PPtr`: `m_FileID` then `m_PathID`.
fn pptr(r: &mut Reader<'_>) -> Result<PPtr> {
    Ok(PPtr {
        file_id: r.i32()?,
        path_id: r.i64()?,
    })
}

/// A `string[]`: `i32` count, then that many aligned strings.
fn strings(r: &mut Reader<'_>) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for _ in 0..r.count()? {
        out.push(r.aligned_string()?);
    }
    Ok(out)
}

impl Material {
    /// Parse a Material body by Unity's fixed field order, for a bundle that carries no type
    /// tree (a VRChat upload). The properties land in [`PropertySheet`] as `…::Value` entries.
    ///
    /// The result is partial: [`Material::rest`] is empty (without a type tree there is no field
    /// order to recover) and [`Material::shader`] is the `m_Shader` reference itself, not a
    /// parsed shader object. Walked fields, in order: `m_Name`, `m_Shader`,
    /// `m_ValidKeywords`, `m_InvalidKeywords` (skipped), `m_LightmapFlags`,
    /// `m_EnableInstancingVariants` and `m_DoubleSidedGI` (skipped), `m_CustomRenderQueue`,
    /// `m_StringTagMap` and `m_DisabledShaderPasses` (skipped), then `m_SavedProperties`
    /// (`m_TexEnvs`, `m_Ints`, `m_Floats`, `m_Colors`).
    pub fn from_bytes(body: &[u8]) -> Result<Material> {
        let mut r = Reader::new(body);
        let name = r.aligned_string()?; // m_Name
        let shader = pptr(&mut r)?; // m_Shader
        let valid_keywords = strings(&mut r)?; // m_ValidKeywords
        strings(&mut r)?; // m_InvalidKeywords
        let lightmap_flags = r.u32()?; // m_LightmapFlags
        r.u8()?; // m_EnableInstancingVariants (one byte, no padding of its own)
        r.u8()?; // m_DoubleSidedGI
        r.align(4);
        let custom_render_queue = r.i32()?; // m_CustomRenderQueue
        for _ in 0..r.count()? {
            // m_StringTagMap
            r.aligned_string()?;
            r.aligned_string()?;
        }
        strings(&mut r)?; // m_DisabledShaderPasses

        // m_SavedProperties
        let mut saved = PropertySheet::default();
        for _ in 0..r.count()? {
            // m_TexEnvs
            let key = r.aligned_string()?;
            let texture = pptr(&mut r)?;
            let scale = Vec2::new(r.f32()?, r.f32()?);
            let offset = Vec2::new(r.f32()?, r.f32()?);
            saved.tex_envs.push((
                key,
                TexEnv {
                    texture,
                    scale,
                    offset,
                },
            ));
        }
        for _ in 0..r.count()? {
            // m_Ints
            let key = r.aligned_string()?;
            saved.ints.push((key, r.i32()?));
        }
        for _ in 0..r.count()? {
            // m_Floats
            let key = r.aligned_string()?;
            saved.floats.push((key, r.f32()?));
        }
        for _ in 0..r.count()? {
            // m_Colors
            let key = r.aligned_string()?;
            saved.colors.push((
                key,
                Color {
                    r: r.f32()?,
                    g: r.f32()?,
                    b: r.f32()?,
                    a: r.f32()?,
                },
            ));
        }

        Ok(Material {
            name,
            shader,
            valid_keywords,
            lightmap_flags,
            custom_render_queue,
            saved,
            rest: Residual::default(),
        })
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::{i, obj, u};

    /// Unity "aligned string": `i32` length, bytes, pad to 4.
    fn astr(s: &str, out: &mut Vec<u8>) {
        out.extend_from_slice(&(s.len() as u32).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    }

    fn f32s(vals: &[f32], out: &mut Vec<u8>) {
        for v in vals {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }

    /// A Material body in Unity's fixed field order: the shape a bundle without a type tree
    /// carries.
    fn body() -> Vec<u8> {
        let mut b = Vec::new();
        astr("mat", &mut b); // m_Name
        b.extend_from_slice(&0i32.to_le_bytes()); // m_Shader.m_FileID
        b.extend_from_slice(&7i64.to_le_bytes()); // m_Shader.m_PathID
        b.extend_from_slice(&1u32.to_le_bytes()); // m_ValidKeywords
        astr("SHADOWS", &mut b);
        b.extend_from_slice(&0u32.to_le_bytes()); // m_InvalidKeywords
        b.extend_from_slice(&337u32.to_le_bytes()); // m_LightmapFlags
        b.push(1); // m_EnableInstancingVariants
        b.push(0); // m_DoubleSidedGI
        b.extend_from_slice(&[0, 0]); // alignment to 4
        b.extend_from_slice(&(-1i32).to_le_bytes()); // m_CustomRenderQueue
        b.extend_from_slice(&0u32.to_le_bytes()); // m_StringTagMap
        b.extend_from_slice(&0u32.to_le_bytes()); // m_DisabledShaderPasses
                                                  // m_SavedProperties
        b.extend_from_slice(&1u32.to_le_bytes()); // m_TexEnvs
        astr("_MainTex", &mut b);
        b.extend_from_slice(&0i32.to_le_bytes()); // m_Texture.m_FileID
        b.extend_from_slice(&42i64.to_le_bytes()); // m_Texture.m_PathID
        f32s(&[1.0, 2.0], &mut b); // m_Scale
        f32s(&[0.5, 0.25], &mut b); // m_Offset
        b.extend_from_slice(&1u32.to_le_bytes()); // m_Ints
        astr("_ZWrite", &mut b);
        b.extend_from_slice(&1i32.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes()); // m_Floats
        astr("_Cutoff", &mut b);
        f32s(&[0.5], &mut b);
        b.extend_from_slice(&1u32.to_le_bytes()); // m_Colors
        astr("_Color", &mut b);
        f32s(&[1.0, 0.5, 0.25, 1.0], &mut b);
        b
    }

    fn pptr_val(file_id: i64, path_id: i64) -> Val {
        obj(vec![("m_FileID", i(file_id)), ("m_PathID", i(path_id))])
    }

    fn vec2_val(x: f32, y: f32) -> Val {
        obj(vec![("x", Val::F32(x)), ("y", Val::F32(y))])
    }

    fn named(items: Vec<(&str, Val)>) -> Val {
        Val::Arr(
            items
                .into_iter()
                .map(|(k, v)| obj(vec![("first", Val::Str(k.to_owned())), ("second", v)]))
                .collect(),
        )
    }

    /// The same Material as [`body`], as the type-tree reader would decode it.
    fn value() -> Val {
        obj(vec![
            ("m_Name", Val::Str("mat".into())),
            ("m_Shader", pptr_val(0, 7)),
            (
                "m_ValidKeywords",
                Val::Arr(vec![Val::Str("SHADOWS".into())]),
            ),
            ("m_LightmapFlags", u(337u32)),
            ("m_CustomRenderQueue", i(-1)),
            (
                "m_SavedProperties",
                obj(vec![
                    (
                        "m_TexEnvs",
                        named(vec![(
                            "_MainTex",
                            obj(vec![
                                ("m_Texture", pptr_val(0, 42)),
                                ("m_Scale", vec2_val(1.0, 2.0)),
                                ("m_Offset", vec2_val(0.5, 0.25)),
                            ]),
                        )]),
                    ),
                    ("m_Ints", named(vec![("_ZWrite", i(1))])),
                    ("m_Floats", named(vec![("_Cutoff", Val::F32(0.5))])),
                    (
                        "m_Colors",
                        named(vec![(
                            "_Color",
                            obj(vec![
                                ("r", Val::F32(1.0)),
                                ("g", Val::F32(0.5)),
                                ("b", Val::F32(0.25)),
                                ("a", Val::F32(1.0)),
                            ]),
                        )]),
                    ),
                ]),
            ),
        ])
    }

    fn assert_typed(m: &Material) {
        assert_eq!(m.name, "mat");
        assert_eq!(m.shader.path_id, 7);
        assert_eq!(m.valid_keywords, vec!["SHADOWS".to_owned()]);
        assert_eq!(m.lightmap_flags, 337);
        assert_eq!(m.custom_render_queue, -1);
        let tex = m.saved.tex_env("_MainTex").expect("_MainTex");
        assert_eq!(tex.texture.path_id, 42);
        assert_eq!(tex.scale, Vec2::new(1.0, 2.0));
        assert_eq!(tex.offset, Vec2::new(0.5, 0.25));
        assert_eq!(m.saved.int("_ZWrite"), Some(1));
        assert_eq!(m.saved.float("_Cutoff"), Some(0.5));
        assert_eq!(
            m.saved.color("_Color"),
            Some(Color {
                r: 1.0,
                g: 0.5,
                b: 0.25,
                a: 1.0,
            })
        );
    }

    #[test]
    fn reads_a_body_without_a_tree() {
        let m = Material::from_bytes(&body()).expect("material");
        assert_typed(&m);
        // A body without a type tree has no unmodelled fields to keep.
        assert!(m.rest.extra().is_empty());
    }

    #[test]
    fn type_tree_path_still_reads_materials() {
        let m = Material::from_val(&value()).expect("material");
        assert_typed(&m);
        // The two paths agree on everything the raw walk fills in.
        assert_eq!(
            m.saved,
            Material::from_bytes(&body()).expect("material").saved
        );
    }
}
