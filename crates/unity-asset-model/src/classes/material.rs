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

// ---------------------------------------------------------------------------
// Unity surface / shader policy
//
// The property-name rules a renderer needs to approximate a Unity material live here, next to the
// typed sheet they read, so no consumer repeats Unity's naming conventions.
// ---------------------------------------------------------------------------

/// Which texture slot of a material a consumer wants, and the property names each shader family
/// spells it under. The key lists live here so a renderer never repeats Unity's naming rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TexSlot {
    /// Albedo / base colour map (`_MainTex`, `_BaseMap`, `_MainTexture`, `_Albedo`).
    Main,
    /// Normal map (`_BumpMap`, `_NormalMap`, `_BumpTex`, `_NormalTex`).
    Normal,
    /// Metallic / smoothness mask (`_MetallicGlossMap`, `_MaskMap`, `_SpecGlossMap`, `_SmoothnessMap`).
    Mask,
    /// Emission map (`_EmissionMap`, `_Emission`, `_EmissiveMap`, `_Emissive`).
    Emission,
}

impl TexSlot {
    /// The property names this slot is known under, in priority order.
    pub fn keys(self) -> &'static [&'static str] {
        match self {
            TexSlot::Main => &["_MainTex", "_BaseMap", "_MainTexture", "_Albedo"],
            TexSlot::Normal => &["_BumpMap", "_NormalMap", "_BumpTex", "_NormalTex"],
            TexSlot::Mask => &[
                "_MetallicGlossMap",
                "_MaskMap",
                "_SpecGlossMap",
                "_SmoothnessMap",
            ],
            TexSlot::Emission => &["_EmissionMap", "_Emission", "_EmissiveMap", "_Emissive"],
        }
    }
}

/// How a material blends with what is behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceMode {
    /// Writes depth, ignores alpha.
    Opaque,
    /// Discards fragments below the cutoff; still writes depth.
    Cutout,
    /// Blends with the background; drawn after opaque geometry.
    Transparent,
}

impl Material {
    /// The base colour: `_Color` (Standard), then `_BaseColor` / `_Base_Color` (URP/lilToon), else white.
    pub fn base_color(&self) -> [f32; 4] {
        self.saved
            .color("_Color")
            .or_else(|| self.saved.color("_BaseColor"))
            .or_else(|| self.saved.color("_Base_Color"))
            .map(|c| [c.r, c.g, c.b, c.a])
            .unwrap_or([1.0, 1.0, 1.0, 1.0])
    }

    /// The texture of one slot: the first of its property names that carries a non-null reference.
    pub fn texture_slot(&self, slot: TexSlot) -> Option<PPtr> {
        slot.keys()
            .iter()
            .filter_map(|key| self.saved.tex_env(key))
            .find(|t| !t.texture.is_null())
            .map(|t| t.texture)
    }

    /// The authored terrain-tree billboard texture, when the material
    /// carries one under a billboard-specific property name. Tree
    /// billboard shaders and some tree-creator materials serialize the
    /// impostor image beside the mesh textures; the ordinary main texture
    /// is deliberately not returned here, because on a mesh material it
    /// is a leaf/bark atlas rather than a whole-tree impostor.
    pub fn billboard_texture(&self) -> Option<PPtr> {
        [
            "_BillboardTex",
            "_BillboardTexture",
            "_TreeBillboardTex",
            "_TreeBillboardTexture",
            "_ImpostorTex",
            "_ImpostorTexture",
        ]
        .iter()
        .filter_map(|key| self.saved.tex_env(key))
        .find(|t| !t.texture.is_null())
        .map(|t| t.texture)
    }

    /// Whether the shader stores an emission map at all: the `_EMISSION` keyword for Standard and
    /// URP, or the toon shaders' `_EnableEmission` / `_UseEmission` flag set to 1. Without this gate a
    /// material whose shader keeps a white `_EmissionColor` but leaves emission off would glow.
    pub fn emission_enabled(&self) -> bool {
        self.valid_keywords
            .iter()
            .any(|k| k.eq_ignore_ascii_case("_EMISSION") || k.eq_ignore_ascii_case("EMISSION"))
            || self.saved.int("_EnableEmission").is_some_and(|v| v == 1)
            || self.saved.int("_UseEmission").is_some_and(|v| v == 1)
    }

    /// The emission colour with alpha forced to 1 (Unity shows emission unlit), or black when the
    /// material does not enable emission.
    pub fn emission_color(&self) -> [f32; 4] {
        if !self.emission_enabled() {
            return [0.0, 0.0, 0.0, 1.0];
        }
        self.saved
            .color("_EmissionColor")
            .or_else(|| self.saved.color("_EmissiveColor"))
            .map(|c| [c.r, c.g, c.b, 1.0])
            .unwrap_or([0.0, 0.0, 0.0, 1.0])
    }

    /// Metallic factor (`_Metallic`, default 0).
    pub fn metallic(&self) -> f32 {
        self.saved.float("_Metallic").unwrap_or(0.0)
    }

    /// Smoothness: `_Glossiness` (Standard) then `_Smoothness` (URP), default 0.5.
    pub fn smoothness(&self) -> f32 {
        self.saved
            .float("_Glossiness")
            .or_else(|| self.saved.float("_Smoothness"))
            .unwrap_or(0.5)
    }

    /// Alpha cutoff (`_Cutoff`, default 0.5).
    pub fn cutoff(&self) -> f32 {
        self.saved.float("_Cutoff").unwrap_or(0.5)
    }

    /// The render queue: the material's own when it sets one, otherwise Unity's opaque default 2000.
    pub fn render_queue(&self) -> i32 {
        if self.custom_render_queue >= 0 {
            return self.custom_render_queue;
        }
        2000
    }

    /// How this material blends: Standard spells the surface with `_Mode` (0 Opaque, 1 Cutout,
    /// 2/3 Transparent), URP with `_Surface` plus `_AlphaClip`, lilToon with `_UseCutout`; a queue of
    /// 3000 or above is what Unity draws after opaque geometry and therefore transparent.
    pub fn surface_mode(&self) -> SurfaceMode {
        match self.saved.int("_Mode").unwrap_or(-1) {
            1 => SurfaceMode::Cutout,
            2 | 3 => SurfaceMode::Transparent,
            0 => SurfaceMode::Opaque,
            _ => match self.saved.int("_Surface").unwrap_or(0) {
                1 => SurfaceMode::Transparent,
                _ if self.saved.int("_AlphaClip").is_some_and(|v| v == 1)
                    || self.saved.int("_UseCutout").is_some_and(|v| v == 1) =>
                {
                    SurfaceMode::Cutout
                }
                _ if self.render_queue() >= 3000 => SurfaceMode::Transparent,
                _ => SurfaceMode::Opaque,
            },
        }
    }

    /// A guess at the shader family from the property names the material carries. Kept for diagnostics
    /// and for a host that wants to know how faithful an approximation is.
    pub fn shader_family(&self) -> &'static str {
        let has = |key: &str| self.saved.tex_env(key).is_some() || self.saved.float(key).is_some();
        if has("_BaseMap") || has("_BaseColor") || has("_Smoothness") || has("_WorkflowMode") {
            "Universal Render Pipeline/Lit"
        } else if has("_UseCutout") || has("_ShadowColor") || has("_LightMinLimit") {
            "lilToon"
        } else if has("_RimColor") || has("_MatCapTex") {
            "MToon"
        } else {
            "Standard"
        }
    }
}

/// Which built-in skybox family a material's property sheet describes, as
/// far as the saved property names can tell. The shader asset itself is
/// usually external (a built-in `Skybox/*` shader), so — like
/// [`Material::shader_family`] — this reads the property names Unity's
/// skybox shaders serialize, which are stable across versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkyboxKind {
    /// `Skybox/Cubemap`: one cubemap in `_Tex` (or `_Cubemap`).
    Cubemap,
    /// `Skybox/6 Sided`: six 2D textures (`_FrontTex` and friends).
    SixSided,
    /// `Skybox/Panoramic`: one equirectangular texture in `_MainTex`,
    /// with `_Rotation` / `_Mapping`.
    Panoramic,
    /// `Skybox/Procedural`: the analytic sky (`_SkyTint`, `_GroundColor`,
    /// `_AtmosphereThickness`, sun disc from the directional light).
    Procedural,
    /// No texture and no procedural parameters: a flat/gradient sky from
    /// the tint colours alone (custom gradient skybox shaders spell the
    /// stops `_TopColor` / `_HorizonColor` / `_BottomColor` and similar).
    Gradient,
}

/// A skybox material interpreted from its property sheet: everything a
/// renderer needs to draw the background, with texture references still
/// unresolved [`PPtr`]s. Produced by [`Material::skybox`]; only meaningful
/// for the material `RenderSettings` names as the skybox.
#[derive(Clone, Debug, PartialEq)]
pub struct SkyboxMaterial {
    /// The family the property names describe.
    pub kind: SkyboxKind,
    /// The cubemap reference for [`SkyboxKind::Cubemap`].
    pub cubemap: Option<PPtr>,
    /// The six face references for [`SkyboxKind::SixSided`], in cubemap
    /// face order `+X, -X, +Y, -Y, +Z, -Z` (right, left, up, down, front,
    /// back).
    pub faces: [Option<PPtr>; 6],
    /// The equirectangular texture for [`SkyboxKind::Panoramic`].
    pub texture: Option<PPtr>,
    /// `_Tint` (or `_Color`): multiplied over the sampled sky.
    pub tint: [f32; 4],
    /// `_Exposure` (1 = unchanged).
    pub exposure: f32,
    /// `_Rotation` in degrees around the vertical axis (panoramic /
    /// cubemap skyboxes).
    pub rotation_degrees: f32,
    /// `_SkyTint` of the procedural sky (the zenith colour), or the top
    /// stop of a gradient sky.
    pub sky_color: [f32; 4],
    /// The horizon stop of a gradient sky (`_HorizonColor` and friends);
    /// the procedural sky derives its horizon from `sky_color` instead.
    pub horizon_color: [f32; 4],
    /// `_GroundColor` of the procedural sky, or the bottom stop of a
    /// gradient sky.
    pub ground_color: [f32; 4],
    /// `_AtmosphereThickness` of the procedural sky (0..5, default 1).
    pub atmosphere_thickness: f32,
    /// `_SunSize` of the procedural sky's sun disc (default 0.04).
    pub sun_size: f32,
    /// `_SunSizeConvergence` (default 5).
    pub sun_size_convergence: f32,
}

impl Material {
    /// Interpret this material as a skybox, from its saved property names.
    ///
    /// The classification is by the most specific property present: any
    /// `_FrontTex`-family face makes it six-sided, a `_Tex` cubemap slot
    /// makes it a cubemap sky, the procedural parameters make it
    /// procedural, a `_MainTex` makes it panoramic, and anything else is a
    /// gradient from the tint colours. A custom skybox shader whose
    /// properties match none of these still lands in the gradient case, so
    /// the background is at least the material's own colours rather than a
    /// clear colour.
    pub fn skybox(&self) -> SkyboxMaterial {
        let tex = |name: &str| {
            self.saved
                .tex_env(name)
                .map(|t| t.texture)
                .filter(|t| !t.is_null())
        };
        let color = |names: &[&str]| {
            names
                .iter()
                .find_map(|name| self.saved.color(name))
                .map(|c| [c.r, c.g, c.b, c.a])
        };
        let tint = color(&["_Tint", "_Color"]).unwrap_or([1.0; 4]);
        // Cubemap face order +X, -X, +Y, -Y, +Z, -Z.
        let faces = [
            tex("_RightTex"),
            tex("_LeftTex"),
            tex("_UpTex"),
            tex("_DownTex"),
            tex("_FrontTex"),
            tex("_BackTex"),
        ];
        let cubemap = tex("_Tex")
            .or_else(|| tex("_Cubemap"))
            .or_else(|| tex("_Cube"));
        let texture = tex("_MainTex");
        let procedural = self.saved.color("_SkyTint").is_some()
            || self.saved.color("_GroundColor").is_some()
            || self.saved.float("_AtmosphereThickness").is_some();
        let kind = if faces.iter().any(Option::is_some) {
            SkyboxKind::SixSided
        } else if cubemap.is_some() {
            SkyboxKind::Cubemap
        } else if procedural {
            SkyboxKind::Procedural
        } else if texture.is_some() {
            SkyboxKind::Panoramic
        } else {
            SkyboxKind::Gradient
        };
        SkyboxMaterial {
            kind,
            cubemap,
            faces,
            texture,
            tint,
            exposure: self.saved.float("_Exposure").unwrap_or(1.0),
            rotation_degrees: self.saved.float("_Rotation").unwrap_or(0.0),
            sky_color: color(&["_SkyTint", "_TopColor", "_SkyColor", "_ZenithColor"])
                .unwrap_or(tint),
            horizon_color: color(&["_HorizonColor", "_MiddleColor", "_EquatorColor"])
                .unwrap_or(tint),
            ground_color: color(&["_GroundColor", "_BottomColor", "_NadirColor"]).unwrap_or(tint),
            atmosphere_thickness: self.saved.float("_AtmosphereThickness").unwrap_or(1.0),
            sun_size: self.saved.float("_SunSize").unwrap_or(0.04),
            sun_size_convergence: self.saved.float("_SunSizeConvergence").unwrap_or(5.0),
        }
    }
}

#[cfg(test)]
mod policy_tests {
    use super::*;

    fn material(sheet: PropertySheet, keywords: &[&str], queue: i32) -> Material {
        Material {
            name: String::new(),
            shader: PPtr {
                file_id: 0,
                path_id: 0,
            },
            valid_keywords: keywords.iter().map(|k| k.to_string()).collect(),
            lightmap_flags: 0,
            custom_render_queue: queue,
            saved: sheet,
            rest: Residual::default(),
        }
    }

    #[test]
    fn base_color_falls_back_through_the_family_names() {
        let m = material(PropertySheet::default(), &[], -1);
        assert_eq!(m.base_color(), [1.0, 1.0, 1.0, 1.0]);
        let mut sheet = PropertySheet::default();
        sheet.colors.push((
            "_BaseColor".to_string(),
            Color {
                r: 0.2,
                g: 0.4,
                b: 0.6,
                a: 0.8,
            },
        ));
        assert_eq!(material(sheet, &[], -1).base_color(), [0.2, 0.4, 0.6, 0.8]);
    }

    #[test]
    fn texture_slot_picks_the_first_named_property() {
        let mut sheet = PropertySheet::default();
        sheet.tex_envs.push((
            "_BumpMap".to_string(),
            TexEnv {
                texture: PPtr {
                    file_id: 1,
                    path_id: 7,
                },
                scale: Vec2 { x: 0.0, y: 0.0 },
                offset: Vec2 { x: 0.0, y: 0.0 },
            },
        ));
        let m = material(sheet, &[], -1);
        assert_eq!(
            m.texture_slot(TexSlot::Normal),
            Some(PPtr {
                file_id: 1,
                path_id: 7
            })
        );
        assert_eq!(m.texture_slot(TexSlot::Main), None);
    }

    #[test]
    fn billboard_texture_reads_only_billboard_slots() {
        let tex = |path_id| TexEnv {
            texture: PPtr {
                file_id: 0,
                path_id,
            },
            scale: Vec2 { x: 1.0, y: 1.0 },
            offset: Vec2 { x: 0.0, y: 0.0 },
        };
        let mut sheet = PropertySheet::default();
        sheet.tex_envs.push(("_MainTex".to_string(), tex(3)));
        assert_eq!(material(sheet.clone(), &[], -1).billboard_texture(), None);
        sheet
            .tex_envs
            .push(("_BillboardTexture".to_string(), tex(9)));
        assert_eq!(
            material(sheet, &[], -1).billboard_texture(),
            Some(PPtr {
                file_id: 0,
                path_id: 9
            })
        );
    }

    #[test]
    fn emission_is_gated_by_keyword_or_flag() {
        let mut sheet = PropertySheet::default();
        sheet.colors.push((
            "_EmissionColor".to_string(),
            Color {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
        ));
        let off = material(sheet.clone(), &[], -1);
        assert!(!off.emission_enabled());
        assert_eq!(off.emission_color(), [0.0, 0.0, 0.0, 1.0]);
        let on = material(sheet, &["_EMISSION"], -1);
        assert!(on.emission_enabled());
        assert_eq!(on.emission_color(), [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn surface_mode_follows_each_shaders_spelling() {
        // Standard `_Mode`.
        let mut sheet = PropertySheet::default();
        sheet.ints.push(("_Mode".to_string(), 2));
        assert_eq!(
            material(sheet.clone(), &[], -1).surface_mode(),
            SurfaceMode::Transparent
        );
        sheet.ints.clear();
        sheet.ints.push(("_Mode".to_string(), 1));
        assert_eq!(
            material(sheet.clone(), &[], -1).surface_mode(),
            SurfaceMode::Cutout
        );
        // URP `_Surface` plus `_AlphaClip`.
        sheet.ints.clear();
        sheet.ints.push(("_Surface".to_string(), 0));
        sheet.ints.push(("_AlphaClip".to_string(), 1));
        assert_eq!(
            material(sheet.clone(), &[], -1).surface_mode(),
            SurfaceMode::Cutout
        );
        // A queue of 3000 or above is transparent even without a mode property.
        sheet.ints.clear();
        assert_eq!(
            material(sheet, &[], 3000).surface_mode(),
            SurfaceMode::Transparent
        );
    }

    #[test]
    fn render_queue_defaults_to_opaque_2000() {
        assert_eq!(
            material(PropertySheet::default(), &[], -1).render_queue(),
            2000
        );
        assert_eq!(
            material(PropertySheet::default(), &[], 3500).render_queue(),
            3500
        );
    }

    #[test]
    fn shader_family_reads_the_property_names() {
        let mut sheet = PropertySheet::default();
        assert_eq!(material(sheet.clone(), &[], -1).shader_family(), "Standard");
        sheet.floats.push(("_BaseMap".to_string(), 1.0));
        assert_eq!(
            material(sheet, &[], -1).shader_family(),
            "Universal Render Pipeline/Lit"
        );
    }

    #[test]
    fn skybox_kind_reads_the_property_names() {
        let tex = |sheet: &mut PropertySheet, name: &str, path_id: i64| {
            sheet.tex_envs.push((
                name.to_string(),
                TexEnv {
                    texture: PPtr {
                        file_id: 0,
                        path_id,
                    },
                    scale: Vec2 { x: 1.0, y: 1.0 },
                    offset: Vec2 { x: 0.0, y: 0.0 },
                },
            ));
        };
        // Cubemap sky: `_Tex` plus tint/exposure/rotation.
        let mut sheet = PropertySheet::default();
        tex(&mut sheet, "_Tex", 11);
        sheet.floats.push(("_Exposure".to_string(), 1.3));
        sheet.floats.push(("_Rotation".to_string(), 45.0));
        let sky = material(sheet, &[], -1).skybox();
        assert_eq!(sky.kind, SkyboxKind::Cubemap);
        assert_eq!(sky.cubemap.map(|p| p.path_id), Some(11));
        assert_eq!(sky.exposure, 1.3);
        assert_eq!(sky.rotation_degrees, 45.0);

        // Six-sided sky: faces land in cubemap order (+X right first,
        // +Z front fifth).
        let mut sheet = PropertySheet::default();
        tex(&mut sheet, "_FrontTex", 1);
        tex(&mut sheet, "_RightTex", 2);
        tex(&mut sheet, "_UpTex", 3);
        let sky = material(sheet, &[], -1).skybox();
        assert_eq!(sky.kind, SkyboxKind::SixSided);
        assert_eq!(sky.faces[0].map(|p| p.path_id), Some(2));
        assert_eq!(sky.faces[2].map(|p| p.path_id), Some(3));
        assert_eq!(sky.faces[4].map(|p| p.path_id), Some(1));
        assert_eq!(sky.faces[1], None);

        // Procedural sky: colours and atmosphere, no texture.
        let mut sheet = PropertySheet::default();
        sheet.colors.push((
            "_SkyTint".to_string(),
            Color {
                r: 0.5,
                g: 0.5,
                b: 0.5,
                a: 1.0,
            },
        ));
        sheet.colors.push((
            "_GroundColor".to_string(),
            Color {
                r: 0.37,
                g: 0.35,
                b: 0.34,
                a: 1.0,
            },
        ));
        sheet.floats.push(("_AtmosphereThickness".to_string(), 1.0));
        let sky = material(sheet, &[], -1).skybox();
        assert_eq!(sky.kind, SkyboxKind::Procedural);
        assert_eq!(sky.sky_color, [0.5, 0.5, 0.5, 1.0]);
        assert_eq!(sky.ground_color[0], 0.37);

        // Panoramic sky: `_MainTex` alone.
        let mut sheet = PropertySheet::default();
        tex(&mut sheet, "_MainTex", 21);
        let sky = material(sheet, &[], -1).skybox();
        assert_eq!(sky.kind, SkyboxKind::Panoramic);
        assert_eq!(sky.texture.map(|p| p.path_id), Some(21));

        // Nothing recognisable: a gradient from the tint.
        let mut sheet = PropertySheet::default();
        sheet.colors.push((
            "_TopColor".to_string(),
            Color {
                r: 0.1,
                g: 0.2,
                b: 0.9,
                a: 1.0,
            },
        ));
        let sky = material(sheet, &[], -1).skybox();
        assert_eq!(sky.kind, SkyboxKind::Gradient);
        assert_eq!(sky.sky_color, [0.1, 0.2, 0.9, 1.0]);
    }
}
