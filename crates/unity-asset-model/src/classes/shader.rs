//! `Shader` (class 48): parsed form, sub-shader/pass/program-variant structure and the
//! compiled program blob.
//!
//! The editor-facing `m_ParsedForm` is typed ([`ParsedForm`], [`SubShader::passes`]);
//! fields this module does not model stay in the raw values / [`Shader::rest`] residual,
//! so a round trip never loses them. The compiled programs are extracted from a raw
//! object body by [`Shader::extracted_programs_from_bytes`] (per platform row and blob
//! segment, classified by bytecode kind) and [`Shader::programs_from_bytes`] (the DXBC
//! programs decoded). Which keyword variant of a pass a material uses is decided by
//! [`select_variant`].

use super::ids;
use crate::fields::{
    f32s_val, field, get_f32, get_i32, get_model, get_models, get_string, get_strings, get_u32, i,
    models_val, obj, strings_val, u, Model, Residual,
};
use crate::object::Class;
use anyhow::{anyhow, Result};
use unity_asset_codec::dxbc::{find_containers, Program};
use unity_asset_codec::{smolv, spirv};
use unity_asset_io::compression::{self, Compression};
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

/// A shader stage a `SerializedProgram` holds variants for (`progVertex`, ...).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShaderStage {
    Vertex,
    Fragment,
    Geometry,
    Hull,
    Domain,
    RayTracing,
}

impl ShaderStage {
    /// Every stage, in the order Unity serializes them in a pass.
    pub const ALL: [ShaderStage; 6] = [
        ShaderStage::Vertex,
        ShaderStage::Fragment,
        ShaderStage::Geometry,
        ShaderStage::Hull,
        ShaderStage::Domain,
        ShaderStage::RayTracing,
    ];

    /// The `SerializedPass` field holding this stage's program.
    pub fn field_name(self) -> &'static str {
        match self {
            ShaderStage::Vertex => "progVertex",
            ShaderStage::Fragment => "progFragment",
            ShaderStage::Geometry => "progGeometry",
            ShaderStage::Hull => "progHull",
            ShaderStage::Domain => "progDomain",
            ShaderStage::RayTracing => "progRayTracing",
        }
    }

    /// Short stage name for logs and debug display.
    pub fn as_str(self) -> &'static str {
        match self {
            ShaderStage::Vertex => "vertex",
            ShaderStage::Fragment => "fragment",
            ShaderStage::Geometry => "geometry",
            ShaderStage::Hull => "hull",
            ShaderStage::Domain => "domain",
            ShaderStage::RayTracing => "ray-tracing",
        }
    }
}

/// One keyword variant of one stage of a pass (`SerializedSubProgram`), read tolerantly:
/// a field a given Unity version does not write comes back as its default, and the whole
/// raw value is kept in [`Self::raw`] so nothing (parameter tables, player sub-programs,
/// source maps) is lost by reading it.
#[derive(Clone, Debug, PartialEq)]
pub struct SubProgramInfo {
    /// Which stage this variant belongs to.
    pub stage: ShaderStage,
    /// `m_BlobIndex`: the index of this variant's program inside the decompressed blob
    /// segments of its platform row, or -1 when the variant has no compiled program.
    pub blob_index: i64,
    /// Keyword indices into [`ParsedForm::keyword_names`]. Unity 2022+ writes one
    /// `m_KeywordIndices` list; 2019 split it into `m_GlobalKeywordIndices` and
    /// `m_LocalKeywordIndices`, which are merged here in that order.
    pub keyword_indices: Vec<i64>,
    /// `m_GpuProgramType`, raw: Unity's GPU program type enum value (which API and
    /// shader model this variant was compiled for). Kept raw because the enum grows
    /// between Unity versions; the bytecode itself is classified by
    /// [`Shader::extracted_programs_from_bytes`].
    pub gpu_program_type: i64,
    /// `m_ShaderHardwareTier`, raw.
    pub hardware_tier: i64,
    /// `m_Channels.m_Channels`: `(source, target)` vertex bind channels.
    pub channels: Vec<(i64, i64)>,
    /// `m_Parameters` (constant buffers, texture/sampler/buffer bindings), unmodelled.
    /// Player builds may move this into the blob instead (`m_PlayerSubPrograms` in
    /// [`Self::raw`]); either way it is preserved, not interpreted, at this layer.
    pub parameters: Option<Val>,
    /// True when this variant came from `m_PlayerSubPrograms` (the player
    /// form: blob index and keywords only, no channels or parameters).
    pub is_player: bool,
    /// The whole `SerializedSubProgram`/`PlayerSubProgram` value, for anything
    /// not modelled above.
    pub raw: Val,
}

impl SubProgramInfo {
    fn from_val(stage: ShaderStage, v: &Val) -> SubProgramInfo {
        let ints = |name: &str| -> Vec<i64> {
            v.get(name)
                .and_then(Val::as_arr)
                .unwrap_or(&[])
                .iter()
                .filter_map(Val::as_i64)
                .collect()
        };
        let mut keyword_indices = ints("m_KeywordIndices");
        if keyword_indices.is_empty() {
            keyword_indices = ints("m_GlobalKeywordIndices");
            keyword_indices.extend(ints("m_LocalKeywordIndices"));
        }
        let channels = v
            .dig(&["m_Channels", "m_Channels"])
            .and_then(Val::as_arr)
            .unwrap_or(&[])
            .iter()
            .map(|c| {
                (
                    c.get("source").and_then(Val::as_i64).unwrap_or(0),
                    c.get("target").and_then(Val::as_i64).unwrap_or(0),
                )
            })
            .collect();
        SubProgramInfo {
            stage,
            blob_index: v.get("m_BlobIndex").and_then(Val::as_i64).unwrap_or(-1),
            keyword_indices,
            gpu_program_type: v.get("m_GpuProgramType").and_then(Val::as_i64).unwrap_or(0),
            hardware_tier: v
                .get("m_ShaderHardwareTier")
                .and_then(Val::as_i64)
                .unwrap_or(0),
            channels,
            parameters: v.get("m_Parameters").cloned(),
            is_player: false,
            raw: v.clone(),
        }
    }

    /// This variant's keywords, resolved against the shader's keyword name table.
    /// An index outside the table (a corrupt or newer file) is reported as `#<index>`
    /// rather than dropped, so variant selection can still tell variants apart.
    pub fn keywords(&self, keyword_names: &[String]) -> Vec<String> {
        self.keyword_indices
            .iter()
            .map(|&i| {
                usize::try_from(i)
                    .ok()
                    .and_then(|i| keyword_names.get(i))
                    .cloned()
                    .unwrap_or_else(|| format!("#{i}"))
            })
            .collect()
    }
}

/// One pass of a sub-shader (`SerializedPass`), read tolerantly like [`SubProgramInfo`]:
/// render state and tags stay in [`Self::raw`]; the program variants are typed.
#[derive(Clone, Debug, PartialEq)]
pub struct PassInfo {
    /// `m_State.m_Name` (empty for an unnamed pass).
    pub name: String,
    /// `m_Platforms`, raw Unity shader-compiler platform values this pass was compiled
    /// for (empty in versions that do not write it).
    pub platforms: Vec<i64>,
    /// Every stage's keyword variants, vertex first.
    pub programs: Vec<SubProgramInfo>,
    /// The whole `SerializedPass` value (render state, tags, name indices, ...).
    pub raw: Val,
}

impl PassInfo {
    fn from_val(v: &Val) -> PassInfo {
        let mut programs = Vec::new();
        for stage in ShaderStage::ALL {
            let variants = v
                .dig(&[stage.field_name(), "m_SubPrograms"])
                .and_then(Val::as_arr)
                .unwrap_or(&[]);
            programs.extend(
                variants
                    .iter()
                    .map(|sp| SubProgramInfo::from_val(stage, sp)),
            );
            // Player form: `m_SubPrograms` is empty and the variants live in
            // `m_PlayerSubPrograms`, nested in per-platform groups (most of
            // them empty). Flatten every group; the bytecode kind, not the
            // group, decides what a renderer can use.
            let groups = v
                .dig(&[stage.field_name(), "m_PlayerSubPrograms"])
                .and_then(Val::as_arr)
                .unwrap_or(&[]);
            for group in groups {
                if let Some(variants) = group.as_arr() {
                    programs.extend(variants.iter().map(|sp| {
                        let mut info = SubProgramInfo::from_val(stage, sp);
                        info.is_player = true;
                        info
                    }));
                }
            }
        }
        PassInfo {
            name: v
                .dig(&["m_State", "m_Name"])
                .and_then(Val::as_str)
                .unwrap_or("")
                .to_owned(),
            platforms: match v.get("m_Platforms") {
                // Player form writes a byte array.
                Some(Val::Bytes(bytes)) => bytes.iter().map(|b| i64::from(*b)).collect(),
                other => other
                    .and_then(Val::as_arr)
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(Val::as_i64)
                    .collect(),
            },
            programs,
            raw: v.clone(),
        }
    }

    /// The variants of one stage.
    pub fn stage_programs(&self, stage: ShaderStage) -> impl Iterator<Item = &SubProgramInfo> {
        self.programs.iter().filter(move |p| p.stage == stage)
    }
}

/// A `BlendMode` factor of a pass's render state, raw Unity enum values kept
/// recognisable: `Zero`, `One`, `DstColor`, `SrcColor`, `OneMinusDstColor`,
/// `SrcAlpha`, `OneMinusSrcAlpha`, `DstAlpha`, `OneMinusDstAlpha`,
/// `SrcAlphaSaturate`, `OneMinusSrcColor`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendFactor {
    Zero,
    One,
    DstColor,
    SrcColor,
    OneMinusDstColor,
    SrcAlpha,
    OneMinusSrcAlpha,
    DstAlpha,
    OneMinusDstAlpha,
    SrcAlphaSaturate,
    OneMinusSrcColor,
}

impl BlendFactor {
    fn from_unity(value: i64) -> Option<BlendFactor> {
        Some(match value {
            0 => BlendFactor::Zero,
            1 => BlendFactor::One,
            2 => BlendFactor::DstColor,
            3 => BlendFactor::SrcColor,
            4 => BlendFactor::OneMinusDstColor,
            5 => BlendFactor::SrcAlpha,
            6 => BlendFactor::OneMinusSrcAlpha,
            7 => BlendFactor::DstAlpha,
            8 => BlendFactor::OneMinusDstAlpha,
            9 => BlendFactor::SrcAlphaSaturate,
            10 => BlendFactor::OneMinusSrcColor,
            _ => return None,
        })
    }
}

/// A `BlendOp` of a pass's render state (the arithmetic/logical operations a
/// renderer can express; Unity's logical ops past `Max` come back as `None`
/// from [`PassInfo::render_state`] fields that carry them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendOp {
    Add,
    Sub,
    RevSub,
    Min,
    Max,
}

impl BlendOp {
    fn from_unity(value: i64) -> Option<BlendOp> {
        Some(match value {
            0 => BlendOp::Add,
            1 => BlendOp::Sub,
            2 => BlendOp::RevSub,
            3 => BlendOp::Min,
            4 => BlendOp::Max,
            _ => return None,
        })
    }
}

/// Which faces a pass culls (`CullMode`: `Off`, `Front`, `Back`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CullMode {
    Off,
    Front,
    Back,
}

/// A depth comparison (`CompareFunction`): `Disabled` is Unity's "no depth
/// test" spelling for `ZTest`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareFunction {
    Disabled,
    Never,
    Less,
    Equal,
    LessEqual,
    Greater,
    NotEqual,
    GreaterEqual,
    Always,
}

impl CompareFunction {
    fn from_unity(value: i64) -> Option<CompareFunction> {
        Some(match value {
            0 => CompareFunction::Disabled,
            1 => CompareFunction::Never,
            2 => CompareFunction::Less,
            3 => CompareFunction::Equal,
            4 => CompareFunction::LessEqual,
            5 => CompareFunction::Greater,
            6 => CompareFunction::NotEqual,
            7 => CompareFunction::GreaterEqual,
            8 => CompareFunction::Always,
            _ => return None,
        })
    }
}

/// One render target's blend state (`m_RtBlend[i]`). A field the file does
/// not carry (or carries as a dynamic `[ _Property ]` reference, whose
/// `name` is set instead of a constant) is `None`: the caller keeps its own
/// default for that field rather than guessing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RtBlendState {
    pub blend_op: Option<BlendOp>,
    pub src_blend: Option<BlendFactor>,
    pub dst_blend: Option<BlendFactor>,
    pub blend_op_alpha: Option<BlendOp>,
    pub src_blend_alpha: Option<BlendFactor>,
    pub dst_blend_alpha: Option<BlendFactor>,
    /// `colMask` bitmask (RGBA = `0b1111`), when present.
    pub color_mask: Option<u32>,
}

impl RtBlendState {
    /// Whether this state replaces the destination outright (`Blend One Zero`,
    /// or no blend fields at all): the opaque case.
    pub fn is_replace(&self) -> bool {
        matches!(
            (self.src_blend, self.dst_blend),
            (None, None) | (Some(BlendFactor::One), Some(BlendFactor::Zero))
        ) && matches!(self.blend_op, None | Some(BlendOp::Add))
    }
}

/// The render state of one pass (`SerializedPass.m_State`), read tolerantly
/// like [`PassInfo`] itself: every field is optional, because Unity versions
/// differ in what they write and a dynamic `[ _Property ]` value has no
/// constant to read here (its material property decides at draw time, which
/// is the renderer's business). Stencil state stays in [`PassInfo::raw`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PassRenderState {
    /// `m_RtBlend[0]`, the first (usually only) render target.
    pub blend: RtBlendState,
    /// Whether `m_RtSeparateBlend` asks for per-target blend states.
    pub separate_blend: bool,
    /// `m_ZTest`.
    pub depth_test: Option<CompareFunction>,
    /// `m_ZWrite` (`None` when absent or dynamic; Unity's `-1` "default"
    /// also reads as `None`).
    pub depth_write: Option<bool>,
    /// `m_Culling`.
    pub cull: Option<CullMode>,
    /// `m_Offset` `(factor, units)` polygon offset.
    pub offset: Option<(f32, f32)>,
    /// `m_AlphaToMask`.
    pub alpha_to_mask: Option<bool>,
    /// `m_Lighting` (fixed-function lighting, legacy passes).
    pub lighting: Option<bool>,
    /// `m_LOD` of the pass state.
    pub lod: Option<i64>,
    /// `m_Tags`: the pass tags (`LightMode`, `RenderType`, ...).
    pub tags: Vec<(String, String)>,
}

/// Read one `ShaderFloatValue`-shaped field: a plain number, or a struct
/// `{val, name}` whose constant counts only when `name` is empty or
/// `"<noninit>"` (any other name is a dynamic material-property reference,
/// not a constant).
fn state_number(v: Option<&Val>) -> Option<f32> {
    let v = v?;
    if let Some(n) = v.as_f32() {
        return Some(n);
    }
    let name = v.get("name").and_then(Val::as_str).unwrap_or("");
    if !name.is_empty() && name != "<noninit>" {
        return None;
    }
    v.get("val").and_then(Val::as_f32)
}

fn state_int(v: Option<&Val>) -> Option<i64> {
    state_number(v).map(|n| n.round() as i64)
}

impl PassInfo {
    /// The pass's render state, parsed from `m_State` in [`Self::raw`].
    pub fn render_state(&self) -> PassRenderState {
        let Some(state) = self.raw.get("m_State") else {
            return PassRenderState::default();
        };
        let blend_of = |rt: &Val| RtBlendState {
            blend_op: state_int(rt.get("blendOp")).and_then(BlendOp::from_unity),
            src_blend: state_int(rt.get("srcBlend")).and_then(BlendFactor::from_unity),
            dst_blend: state_int(rt.get("destBlend")).and_then(BlendFactor::from_unity),
            blend_op_alpha: state_int(rt.get("blendOpAlpha")).and_then(BlendOp::from_unity),
            src_blend_alpha: state_int(rt.get("srcBlendAlpha")).and_then(BlendFactor::from_unity),
            dst_blend_alpha: state_int(rt.get("destBlendAlpha")).and_then(BlendFactor::from_unity),
            color_mask: state_int(rt.get("colMask")).map(|m| m as u32 & 0xf),
        };
        let blend = state
            .get("m_RtBlend")
            .and_then(Val::as_arr)
            .and_then(|rts| rts.first())
            .or_else(|| state.get("rtBlend0"))
            .map(blend_of)
            .unwrap_or_default();
        let tags = state
            .dig(&["m_Tags", "m_Tags"])
            .or_else(|| state.dig(&["m_Tags", "tags"]))
            .or_else(|| state.get("m_Tags"))
            .and_then(Val::as_arr)
            .unwrap_or(&[])
            .iter()
            .filter_map(|tag| {
                let first = tag.get("first").and_then(Val::as_str)?;
                let second = tag.get("second").and_then(Val::as_str).unwrap_or("");
                Some((first.to_owned(), second.to_owned()))
            })
            .collect();
        PassRenderState {
            blend,
            separate_blend: state
                .get("m_RtSeparateBlend")
                .or_else(|| state.get("rtSeparateBlend"))
                .and_then(Val::as_bool)
                .unwrap_or(false),
            depth_test: state_int(state.get("m_ZTest").or_else(|| state.get("zTest")))
                .and_then(CompareFunction::from_unity),
            depth_write: match state_int(state.get("m_ZWrite").or_else(|| state.get("zWrite"))) {
                Some(0) => Some(false),
                Some(1) => Some(true),
                _ => None,
            },
            cull: match state_int(state.get("m_Culling").or_else(|| state.get("culling"))) {
                Some(0) => Some(CullMode::Off),
                Some(1) => Some(CullMode::Front),
                Some(2) => Some(CullMode::Back),
                _ => None,
            },
            offset: state
                .get("m_Offset")
                .and_then(|o| {
                    Some((
                        state_number(o.get("factor"))?,
                        state_number(o.get("units"))?,
                    ))
                })
                .or_else(|| {
                    Some((
                        state_number(state.get("offsetFactor"))?,
                        state_number(state.get("offsetUnits"))?,
                    ))
                }),
            alpha_to_mask: state_int(
                state
                    .get("m_AlphaToMask")
                    .or_else(|| state.get("alphaToMask")),
            )
            .map(|v| v != 0),
            lighting: state
                .get("m_Lighting")
                .or_else(|| state.get("lighting"))
                .and_then(Val::as_bool),
            lod: state.get("m_LOD").and_then(Val::as_i64),
            tags,
        }
    }

    /// One pass tag by name (`LightMode`, `RenderType`, ...), when present.
    pub fn tag(&self, name: &str) -> Option<String> {
        self.render_state()
            .tags
            .into_iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v)
    }
}

impl SubShader {
    /// The passes of this sub-shader with their program variants typed
    /// ([`PassInfo`]); render state stays in each pass's raw value.
    pub fn passes(&self) -> Vec<PassInfo> {
        self.0
            .get("m_Passes")
            .and_then(Val::as_arr)
            .unwrap_or(&[])
            .iter()
            .map(PassInfo::from_val)
            .collect()
    }
}

/// Pick the keyword variant a material uses, from one stage's variants.
///
/// A variant is eligible only when every keyword it was compiled with is enabled
/// (that is what `shader_feature` / `multi_compile` mean: the variant *is* that keyword
/// set). Among eligible variants the one matching the most enabled keywords wins — the
/// most specific variant Unity compiled for this material — and ties go to the variant
/// listed first, which is Unity's own order. `enabled` is the full enabled set: the
/// material's valid keywords plus any global keywords the caller turns on (fog, shadows,
/// instancing, ...), because a variant compiled for a global keyword is only eligible
/// when the caller says that keyword is on.
///
/// Returns `None` when no variant is eligible (for example every variant needs a
/// keyword that is off), which a renderer treats as "no real program for this stage"
/// and falls back from.
pub fn select_variant<'a>(
    variants: impl IntoIterator<Item = &'a SubProgramInfo>,
    keyword_names: &[String],
    enabled: &[String],
) -> Option<&'a SubProgramInfo> {
    let mut best: Option<(&SubProgramInfo, usize)> = None;
    for variant in variants {
        let keywords = variant.keywords(keyword_names);
        if !keywords.iter().all(|k| enabled.iter().any(|e| e == k)) {
            continue;
        }
        let matched = keywords.len();
        if best.is_none_or(|(_, best_matched)| matched > best_matched) {
            best = Some((variant, matched));
        }
    }
    best.map(|(variant, _)| variant)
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

/// A nested shader program table: one row per entry, one value per pass/stage inside it.
type Table = Vec<Vec<u32>>;

/// The most bytes one segment may claim to decompress to, and the most all segments of a body
/// may claim together. The tables are attacker-controlled, so a small body must not be able to
/// ask for an unbounded allocation.
const MAX_PROGRAM_BYTES: usize = 256 << 20;

/// LZ4 cannot expand a block by more than about 256×: every input byte can add at most 255 bytes
/// to a match length. A larger `decompressedLengths` entry is not a real block.
const LZ4_MAX_RATIO: usize = 256;

/// Where the program tables of a Shader body sit.
struct Tables {
    offsets: Table,
    compressed: Table,
    decompressed: Table,
    /// Offset of the bytecode blob inside the body.
    blob_start: usize,
    /// `compressedBlob`'s byte length.
    blob_len: usize,
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    let b = d.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Read a nested `vector<vector<u32>>` at `at`: `(table, next offset)`.
fn table_at(d: &[u8], at: usize) -> Option<(Table, usize)> {
    let mut p = at;
    let n = u32_at(d, p)? as usize;
    p += 4;
    if n > 32 {
        return None;
    }
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let k = u32_at(d, p)? as usize;
        p += 4;
        if k > 64 || p + 4 * k > d.len() {
            return None;
        }
        let mut row = Vec::with_capacity(k);
        for j in 0..k {
            row.push(u32_at(d, p + 4 * j)?);
        }
        p += 4 * k;
        out.push(row);
    }
    Some((out, p))
}

/// The three tables and the bytecode blob starting at `at`, when they are consistent.
fn tables_at(body: &[u8], at: usize) -> Option<Tables> {
    let (offsets, p1) = table_at(body, at)?;
    let (compressed, p2) = table_at(body, p1)?;
    let (decompressed, p3) = table_at(body, p2)?;
    if offsets.is_empty() || compressed.len() != offsets.len() {
        return None;
    }
    if decompressed.len() != offsets.len() || offsets.iter().any(|row| row.is_empty()) {
        return None;
    }
    let len = u32_at(body, p3)? as usize;
    let blob_start = p3 + 4;
    if len == 0 || blob_start.checked_add(len)? > body.len() {
        return None;
    }
    // Every entry must point inside the bytecode; together they tile it exactly. Overlapping
    // or repeated ranges would make the same bytes decompress many times, so they are not a
    // table a writer produced.
    let mut ranges = Vec::new();
    let mut total = 0usize;
    for (o, c) in offsets.iter().zip(&compressed) {
        if o.len() != c.len() {
            return None;
        }
        for (&off, &cl) in o.iter().zip(c) {
            let start = off as usize;
            let stop = start.checked_add(cl as usize)?;
            if cl == 0 || stop > len {
                return None;
            }
            total = total.checked_add(cl as usize)?;
            ranges.push((start, stop));
        }
    }
    if total != len {
        return None;
    }
    ranges.sort_unstable();
    let mut cursor = 0usize;
    for (start, stop) in ranges {
        if start != cursor {
            return None;
        }
        cursor = stop;
    }
    if cursor != len {
        return None;
    }
    Some(Tables {
        offsets,
        compressed,
        decompressed,
        blob_start,
        blob_len: len,
    })
}

/// Locate `offsets` / `compressedLengths` / `decompressedLengths` / `compressedBlob`.
///
/// The body is `m_Name` followed by the shader bytecode tables in a fixed order (`platforms` is
/// present in newer versions only; the fields after the bytecode are ignored).
fn find_tables(body: &[u8]) -> Option<Tables> {
    let n = u32_at(body, 0)? as usize;
    let base = (4 + n).div_ceil(4) * 4;
    for skip_platforms in [4usize, 0] {
        if let Some(t) = tables_at(body, base + skip_platforms) {
            return Some(t);
        }
    }
    // Fall back to a scan when the body layout differs from the known one: a
    // real Shader body puts `m_ParsedForm` (props, passes) before the tables,
    // which can be hundreds of kilobytes. The tables are 4-aligned and must
    // tile the blob exactly, so an aligned scan stays cheap and unambiguous.
    let scan = body.len().saturating_sub(16);
    (0..scan).step_by(4).find_map(|at| tables_at(body, at))
}

impl Tables {
    /// The stored bytecode of the body.
    fn blob<'a>(&self, body: &'a [u8]) -> &'a [u8] {
        &body[self.blob_start..self.blob_start + self.blob_len]
    }

    /// Every decompressed segment: `(table row, segment index, bytes)` in table order.
    /// A variant's `m_BlobIndex` refers to a sub-blob inside a segment (see
    /// [`sub_blobs`]), not to the segment itself.
    fn segments(&self, body: &[u8]) -> Result<Vec<(usize, usize, Vec<u8>)>> {
        let blob = self.blob(body);
        let mut out = Vec::new();
        let mut total = 0usize;
        for (row, offs) in self.offsets.iter().enumerate() {
            for (stage, &off) in offs.iter().enumerate() {
                let cl = *self
                    .compressed
                    .get(row)
                    .and_then(|v| v.get(stage))
                    .ok_or_else(|| anyhow!("missing compressedLengths[{row}][{stage}]"))?
                    as usize;
                let dl = *self
                    .decompressed
                    .get(row)
                    .and_then(|v| v.get(stage))
                    .ok_or_else(|| anyhow!("missing decompressedLengths[{row}][{stage}]"))?
                    as usize;
                // The lengths come from the file. Reject a block that could not be LZ4 at
                // all and one that would allocate more than a program can reasonably hold,
                // before `decompress` reserves the buffer.
                if dl > MAX_PROGRAM_BYTES || dl > cl.saturating_mul(LZ4_MAX_RATIO) {
                    return Err(anyhow!(
                        "segment {row}/{stage}: implausible decompressed length {dl} for {cl} compressed bytes"
                    ));
                }
                total = total
                    .checked_add(dl)
                    .filter(|&t| t <= MAX_PROGRAM_BYTES)
                    .ok_or_else(|| {
                        anyhow!(
                            "Shader bytecode decompresses to more than {MAX_PROGRAM_BYTES} bytes"
                        )
                    })?;
                let off = off as usize;
                let stop = off
                    .checked_add(cl)
                    .ok_or_else(|| anyhow!("segment {row}/{stage} overflows"))?;
                let src = blob
                    .get(off..stop)
                    .ok_or_else(|| anyhow!("segment {row}/{stage} outside the shader bytecode"))?;
                let raw = match compression::decompress(src, dl, Compression::Lz4) {
                    Ok(raw) => raw,
                    // Some platforms store the segment uncompressed.
                    Err(e) => {
                        if cl == dl {
                            src.to_vec()
                        } else {
                            return Err(anyhow!("segment {row}/{stage}: lz4: {e}"));
                        }
                    }
                };
                out.push((row, stage, raw));
            }
        }
        Ok(out)
    }
}

impl Shader {
    /// The compiled programs of a Shader body, as `(pass index, program)` in the order the
    /// object's program tables list them. Each block is Unity's own LZ4-deflated sub-program.
    ///
    /// Layout assumed: `m_Name` (an aligned string), then `offsets`, `compressedLengths` and
    /// `decompressedLengths` (each a `vector<vector<u32>>`, one row per entry, one value per
    /// pass/stage) and finally `compressedBlob`'s byte length and its bytes. The three tables
    /// must tile the blob exactly, which is what locates them in a body without a type tree.
    ///
    /// The index returned with each program is its row of the program tables (apu calls it the
    /// platform index); each segment is then scanned for `DXBC` containers and their `SHDR`
    /// chunks decoded, so one row can yield several programs. A body without program tables is
    /// an error; a body whose segments hold no `SHDR` chunk yields no programs.
    pub fn programs_from_bytes(body: &[u8]) -> Result<Vec<(usize, Program)>> {
        let tables = find_tables(body)
            .ok_or_else(|| anyhow!("Shader body has no compressed program tables"))?;
        let mut out = Vec::new();
        for (row, _segment, raw) in tables.segments(body)? {
            for container in find_containers(&raw) {
                let Some(shdr) = container.chunk(b"SHDR") else {
                    continue;
                };
                out.push((row, Program::parse(shdr)?));
            }
        }
        Ok(out)
    }
}

/// What kind of compiled program a blob segment (or a slice of one) holds, decided by
/// the bytes themselves rather than by trusting a platform enum value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BytecodeKind {
    /// A SPIR-V module (Vulkan): the real-shader path's input. Stored raw, or
    /// SMOL-V-encoded and decoded during extraction; either way
    /// [`ExtractedProgram::bytes`] holds the module itself.
    SpirV {
        /// `(major, minor)` SPIR-V version.
        version: (u32, u32),
        /// The module's id bound.
        bound: u32,
    },
    /// A `DXBC` container (Direct3D 11/12).
    Dxbc,
    /// Shader source text (GLSL / Metal), as stored for those APIs.
    SourceText,
    /// Anything else: console bytecode, parameter blobs, ...
    /// Kept, not dropped, so a caller can count and report what it could not use.
    Unknown,
}

/// One compiled program extracted from a Shader body's blob.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedProgram {
    /// Row of the program tables: one row per platform the shader was compiled for,
    /// in the order the tables list them.
    pub platform_row: usize,
    /// Segment index within the row (one segment per stage in the tables).
    pub segment_index: usize,
    /// Index of the sub-blob inside the segment: the index a variant's
    /// `m_BlobIndex` refers to. A player segment starts with a sub-blob
    /// table (`u32` count, then `(offset, length, 0)` triples tiling the
    /// rest of the segment) mixing parameter blobs and program blobs; a
    /// segment without that table is one blob, index 0.
    pub blob_index: usize,
    /// Byte offset of this program inside its decompressed segment (a segment can hold
    /// a Unity-side prefix before the program, and more than one program).
    pub offset_in_segment: usize,
    /// What the bytes are.
    pub kind: BytecodeKind,
    /// The program bytes, exactly: for SPIR-V the whole module (decoded first when
    /// it was stored SMOL-V-encoded), for DXBC the whole container, for source
    /// text / unknown the whole segment.
    pub bytes: Vec<u8>,
}

impl ExtractedProgram {
    /// Whether this is a SPIR-V module the real-shader path can transpile.
    pub fn is_spirv(&self) -> bool {
        matches!(self.kind, BytecodeKind::SpirV { .. })
    }
}

/// Whether a segment is shader source text (GLSL / Metal) rather than bytecode.
fn looks_like_source_text(raw: &[u8]) -> bool {
    let text = match std::str::from_utf8(raw) {
        Ok(t) => t.trim_start_matches('\0').trim_start(),
        Err(_) => return false,
    };
    text.starts_with("#version")
        || text.starts_with("#include")
        || text.starts_with("#define")
        || text.starts_with("using namespace metal")
        || text.starts_with("//")
}

/// Split a decompressed segment into its sub-blobs: `(blob index, offset in
/// segment, bytes)`. A player segment opens with a table — `u32` count, then
/// that many `(offset, length, reserved)` triples tiling the rest of the
/// segment exactly (verified against real player bundles). Anything that
/// does not tile exactly is one blob covering the whole segment.
fn sub_blobs(raw: &[u8]) -> Vec<(usize, usize, &[u8])> {
    let table = (|| {
        let count = u32_at(raw, 0)? as usize;
        if count == 0 || count > 100_000 {
            return None;
        }
        let header = 4usize.checked_add(count.checked_mul(12)?)?;
        if header > raw.len() {
            return None;
        }
        let mut out = Vec::with_capacity(count);
        let mut expect = header;
        for i in 0..count {
            let at = 4 + i * 12;
            let offset = u32_at(raw, at)? as usize;
            let length = u32_at(raw, at + 4)? as usize;
            if offset != expect || offset.checked_add(length)? > raw.len() {
                return None;
            }
            out.push((i, offset, &raw[offset..offset + length]));
            expect = offset + length;
        }
        (expect == raw.len()).then_some(out)
    })();
    table.unwrap_or_else(|| vec![(0, 0, raw)])
}

impl Shader {
    /// Every compiled program in a Shader body, classified by bytecode kind.
    ///
    /// The body layout and table location are the same as
    /// [`Shader::programs_from_bytes`]. Each decompressed segment is scanned for SPIR-V
    /// modules, SMOL-V programs (decoded to the SPIR-V module they encode, since
    /// Unity stores Vulkan programs that way) and DXBC containers — all three can sit
    /// behind a Unity-side prefix. A segment holding none of them is returned whole as
    /// [`BytecodeKind::SourceText`] when it is shader source and
    /// [`BytecodeKind::Unknown`] otherwise, which is exactly the signal a renderer
    /// needs to fall back to its reproduction path for that material.
    pub fn extracted_programs_from_bytes(body: &[u8]) -> Result<Vec<ExtractedProgram>> {
        let tables = find_tables(body)
            .ok_or_else(|| anyhow!("Shader body has no compressed program tables"))?;
        let mut out = Vec::new();
        for (row, segment, raw) in tables.segments(body)? {
            for (blob_index, blob_start, blob) in sub_blobs(&raw) {
                let mut found = false;
                for module in spirv::find_modules(blob) {
                    found = true;
                    out.push(ExtractedProgram {
                        platform_row: row,
                        segment_index: segment,
                        blob_index,
                        offset_in_segment: blob_start + module.offset,
                        kind: BytecodeKind::SpirV {
                            version: module.header.version_major_minor(),
                            bound: module.header.bound,
                        },
                        bytes: module.bytes.to_vec(),
                    });
                }
                // DXBC containers have no offset in the existing scan API, so locate
                // each container's bytes by its declared total size from the magic
                // positions.
                let mut at = 0usize;
                while at + 4 <= blob.len() {
                    let Some(i) = blob[at..].windows(4).position(|w| w == b"DXBC") else {
                        break;
                    };
                    let start = at + i;
                    match unity_asset_codec::dxbc::parse_container(blob, start) {
                        Ok(container) => {
                            found = true;
                            let len = (container.total_size as usize).min(blob.len() - start);
                            out.push(ExtractedProgram {
                                platform_row: row,
                                segment_index: segment,
                                blob_index,
                                offset_in_segment: blob_start + start,
                                kind: BytecodeKind::Dxbc,
                                bytes: blob[start..start + len].to_vec(),
                            });
                            at = start + len.max(4);
                        }
                        Err(_) => at = start + 4,
                    }
                }
                for program in smolv::find_programs(blob) {
                    found = true;
                    out.push(ExtractedProgram {
                        platform_row: row,
                        segment_index: segment,
                        blob_index,
                        offset_in_segment: blob_start + program.offset,
                        kind: BytecodeKind::SpirV {
                            version: program.header.version_major_minor(),
                            bound: program.header.bound,
                        },
                        bytes: program.spirv,
                    });
                }
                if !found {
                    out.push(ExtractedProgram {
                        platform_row: row,
                        segment_index: segment,
                        blob_index,
                        offset_in_segment: blob_start,
                        kind: if looks_like_source_text(blob) {
                            BytecodeKind::SourceText
                        } else {
                            BytecodeKind::Unknown
                        },
                        bytes: blob.to_vec(),
                    });
                }
            }
        }
        Ok(out)
    }

    /// Only the SPIR-V programs of a Shader body (SMOL-V ones decoded): the
    /// real-shader path's candidates.
    pub fn spirv_programs_from_bytes(body: &[u8]) -> Result<Vec<ExtractedProgram>> {
        Ok(Self::extracted_programs_from_bytes(body)?
            .into_iter()
            .filter(ExtractedProgram::is_spirv)
            .collect())
    }
}

/// Default values of a property as a float array value (for display and tests).
pub fn def_value_val(p: &ShaderProp) -> Val {
    f32s_val(&p.def_value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::{i, obj};
    use unity_asset_codec::dxbc::Opcode;

    /// Unity "aligned string": `i32` length, bytes, pad to 4.
    fn astr(s: &str, out: &mut Vec<u8>) {
        out.extend_from_slice(&(s.len() as u32).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    }

    fn nested(rows: &[&[u32]]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        for r in rows {
            v.extend_from_slice(&(r.len() as u32).to_le_bytes());
            for x in *r {
                v.extend_from_slice(&x.to_le_bytes());
            }
        }
        v
    }

    /// The smallest DXBC container that holds one `SHDR` chunk: `version`, `length`, `ret`.
    fn dxbc_container() -> Vec<u8> {
        let mut shdr = Vec::new();
        shdr.extend_from_slice(&0x40u32.to_le_bytes()); // SM4.0
        shdr.extend_from_slice(&3u32.to_le_bytes()); // length in words
        shdr.extend_from_slice(&0x0100_003eu32.to_le_bytes()); // `ret`, one word
        let total = 44 + shdr.len();
        let mut out = Vec::new();
        out.extend_from_slice(b"DXBC");
        out.extend_from_slice(&[0u8; 16]); // checksum
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes()); // chunk count
        out.extend_from_slice(&36u32.to_le_bytes()); // chunk offset
        out.extend_from_slice(b"SHDR");
        out.extend_from_slice(&(shdr.len() as u32).to_le_bytes());
        out.extend_from_slice(&shdr);
        out
    }

    /// A Shader body: `m_Name`, the three tables, then the deflated blob.
    fn body(name: &str, blob: &[u8], packed: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        astr(name, &mut b);
        b.extend_from_slice(&nested(&[&[0u32]])); // offsets
        b.extend_from_slice(&nested(&[&[packed.len() as u32]])); // compressedLengths
        b.extend_from_slice(&nested(&[&[blob.len() as u32]])); // decompressedLengths
        b.extend_from_slice(&(packed.len() as u32).to_le_bytes()); // compressedBlob
        b.extend_from_slice(packed);
        b
    }

    #[test]
    fn reads_one_deflated_program() {
        let blob = dxbc_container();
        assert!(blob.starts_with(b"DXBC"));
        let packed = compression::compress(&blob, Compression::Lz4).expect("deflate");
        let body = body("Hidden/Test", &blob, &packed);

        // The segment comes back as the container it was deflated from.
        let tables = find_tables(&body).expect("program tables");
        let segments = tables.segments(&body).expect("segments");
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].0, 0);
        assert_eq!(segments[0].1, 0);
        assert!(segments[0].2.starts_with(b"DXBC"));
        assert_eq!(segments[0].2, blob);

        let programs = Shader::programs_from_bytes(&body).expect("programs");
        assert_eq!(programs.len(), 1);
        assert_eq!(programs[0].0, 0);
        assert_eq!(programs[0].1.version, 0x40);
        assert_eq!(programs[0].1.instructions.len(), 1);
        assert_eq!(programs[0].1.instructions[0].opcode, Opcode::Ret);
    }

    #[test]
    fn a_body_without_tables_is_an_error() {
        assert!(Shader::programs_from_bytes(b"not a shader").is_err());
        assert!(Shader::programs_from_bytes(&[]).is_err());
    }

    /// A body whose tables list the same byte range twice: every byte would decompress twice.
    #[test]
    fn overlapping_program_tables_are_rejected() {
        let mut b = Vec::new();
        astr("S", &mut b);
        b.extend_from_slice(&nested(&[&[0u32], &[0u32]]));
        b.extend_from_slice(&nested(&[&[8u32], &[8u32]]));
        b.extend_from_slice(&nested(&[&[8u32], &[8u32]]));
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&[0u8; 16]);
        assert!(tables_at(&b, 8).is_none(), "{b:?}");
        assert!(Shader::programs_from_bytes(&b).is_err());
    }

    /// A segment that claims to decompress to far more than an LZ4 block could: the length is
    /// rejected before a buffer for it is allocated.
    #[test]
    fn an_implausible_decompressed_length_is_rejected() {
        let mut b = Vec::new();
        astr("S", &mut b);
        b.extend_from_slice(&nested(&[&[0u32]]));
        b.extend_from_slice(&nested(&[&[4u32]]));
        b.extend_from_slice(&nested(&[&[1025u32]])); // > 4 bytes × LZ4_MAX_RATIO
        b.extend_from_slice(&4u32.to_le_bytes());
        b.extend_from_slice(&[0u8; 4]);
        let tables = find_tables(&b).expect("program tables");
        let error = tables.segments(&b).expect_err("the length is not LZ4");
        assert!(error.to_string().contains("implausible"), "{error}");
        assert!(Shader::programs_from_bytes(&b).is_err());
    }

    /// The same Shader as [`body`], as the type-tree reader would decode it.
    #[test]
    fn type_tree_path_still_reads_shaders() {
        let v = obj(vec![
            ("m_Name", Val::Str("Hidden/Test".into())),
            (
                "m_ParsedForm",
                obj(vec![
                    ("m_Name", Val::Str("Test".into())),
                    ("m_CustomEditorName", Val::Str(String::new())),
                    ("m_FallbackName", Val::Str(String::new())),
                    ("m_KeywordNames", Val::Arr(vec![Val::Str("SHADOWS".into())])),
                    ("m_PropInfo", obj(vec![("m_Props", Val::Arr(Vec::new()))])),
                    ("m_SubShaders", Val::Arr(Vec::new())),
                    ("m_Dependencies", Val::Arr(Vec::new())),
                ]),
            ),
            ("m_ShaderIsBaked", Val::Bool(false)),
            ("m_DefaultMaterialIndex", i(0)),
        ]);
        let s = Shader::from_val(&v).expect("shader");
        assert_eq!(s.name, "Hidden/Test");
        assert_eq!(s.parsed_form.name, "Test");
        assert_eq!(s.parsed_form.keyword_names, vec!["SHADOWS".to_owned()]);
        assert!(s.parsed_form.sub_shaders.is_empty());
        // The fields the model does not type stay in `rest`, in file order.
        let kept: Vec<&str> = s.rest.extra().iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(kept, vec!["m_ShaderIsBaked", "m_DefaultMaterialIndex"]);
    }
    /// A minimal SPIR-V module (capability, memory model, entry point), as words.
    fn spirv_module() -> Vec<u8> {
        let words: [u32; 13] = [
            spirv::MAGIC,
            0x0001_0300, // version 1.3
            0,
            8,
            0,
            (2 << 16) | 17, // OpCapability
            1,              // Shader
            (3 << 16) | 14, // OpMemoryModel
            0,
            1,
            (4 << 16) | 15, // OpEntryPoint
            5,              // Fragment
            4,
            // (the entry-point name word is omitted; extraction does not read it)
        ];
        // The entry point above declares 4 words but lists 3 operands after the
        // opcode word would need a name; fix the length to the words present.
        let mut words = words;
        words[10] = (3 << 16) | 15;
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn extracts_spirv_and_classifies_the_other_segments() {
        // Two platform rows: row 0 a SPIR-V segment behind a prefix, row 1 GLSL text
        // and an unclassified segment.
        let module = spirv_module();
        let mut spirv_segment = vec![0u8; 8];
        spirv_segment.extend_from_slice(&module);
        let glsl = b"#version 300 es\nvoid main() {}\n".to_vec();
        let unknown = vec![0x5a; 24];
        let segments: [&[u8]; 3] = [&spirv_segment, &glsl, &unknown];
        let packed: Vec<Vec<u8>> = segments
            .iter()
            .map(|seg| compression::compress(seg, Compression::Lz4).expect("deflate"))
            .collect();
        let mut blob = Vec::new();
        let mut offsets = Vec::new();
        for seg in &packed {
            offsets.push(blob.len() as u32);
            blob.extend_from_slice(seg);
        }
        let mut b = Vec::new();
        astr("Hidden/Test", &mut b);
        // Row 0: one segment. Row 1: two segments.
        b.extend_from_slice(&nested(&[&[offsets[0]], &[offsets[1], offsets[2]]]));
        b.extend_from_slice(&nested(&[
            &[packed[0].len() as u32],
            &[packed[1].len() as u32, packed[2].len() as u32],
        ]));
        b.extend_from_slice(&nested(&[
            &[spirv_segment.len() as u32],
            &[glsl.len() as u32, unknown.len() as u32],
        ]));
        b.extend_from_slice(&(blob.len() as u32).to_le_bytes());
        b.extend_from_slice(&blob);

        let programs = Shader::extracted_programs_from_bytes(&b).expect("programs");
        assert_eq!(programs.len(), 3, "{programs:?}");
        assert_eq!(programs[0].platform_row, 0);
        assert_eq!(programs[0].segment_index, 0);
        assert_eq!(programs[0].offset_in_segment, 8);
        assert_eq!(
            programs[0].kind,
            BytecodeKind::SpirV {
                version: (1, 3),
                bound: 8
            }
        );
        assert_eq!(programs[0].bytes, module);
        assert_eq!(programs[1].platform_row, 1);
        assert_eq!(programs[1].segment_index, 0);
        assert_eq!(programs[1].kind, BytecodeKind::SourceText);
        assert_eq!(programs[2].segment_index, 1);
        assert_eq!(programs[2].kind, BytecodeKind::Unknown);
        assert_eq!(programs[2].bytes, unknown);

        let spirv_only = Shader::spirv_programs_from_bytes(&b).expect("spirv");
        assert_eq!(spirv_only.len(), 1);
        assert!(spirv_only[0].is_spirv());
    }

    #[test]
    fn extracts_a_smolv_program_as_spirv() {
        // `spirv_module()` SMOL-V-encoded (encoding version 1), behind a prefix:
        // extraction decodes it and classifies it as the SPIR-V module it encodes,
        // so the real-shader path never sees the compact form.
        let encoded: [u8; 35] = [
            0x4c, 0x4f, 0x4d, 0x53, 0x00, 0x03, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x08, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x34, 0x00, 0x00, 0x00, 0x91, 0x02, 0x01, 0xa0,
            0x04, 0x00, 0x01, 0xaf, 0x0e, 0x05, 0x04,
        ];
        let mut segment = vec![0u8; 8];
        segment.extend_from_slice(&encoded);
        let packed = compression::compress(&segment, Compression::Lz4).expect("deflate");
        let mut b = Vec::new();
        astr("Hidden/Test", &mut b);
        b.extend_from_slice(&nested(&[&[0]]));
        b.extend_from_slice(&nested(&[&[packed.len() as u32]]));
        b.extend_from_slice(&nested(&[&[segment.len() as u32]]));
        b.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        b.extend_from_slice(&packed);

        let programs = Shader::extracted_programs_from_bytes(&b).expect("programs");
        assert_eq!(programs.len(), 1, "{programs:?}");
        assert_eq!(programs[0].offset_in_segment, 8);
        assert_eq!(
            programs[0].kind,
            BytecodeKind::SpirV {
                version: (1, 3),
                bound: 8
            }
        );
        assert_eq!(programs[0].bytes, spirv_module());
        assert_eq!(
            Shader::spirv_programs_from_bytes(&b).expect("spirv").len(),
            1
        );
    }

    fn sub_program(stage: ShaderStage, blob_index: i64, keyword_indices: &[i64]) -> Val {
        obj(vec![
            ("m_BlobIndex", i(blob_index)),
            (
                "m_KeywordIndices",
                Val::Arr(keyword_indices.iter().map(|&k| i(k)).collect()),
            ),
            ("m_GpuProgramType", i(42)),
            ("m_ShaderHardwareTier", i(0)),
            (
                "m_Channels",
                obj(vec![(
                    "m_Channels",
                    Val::Arr(vec![obj(vec![("source", i(0)), ("target", i(1))])]),
                )]),
            ),
            (
                "m_Parameters",
                obj(vec![("m_VectorParams", Val::Arr(vec![]))]),
            ),
            // A field this layer does not model: it must survive in `raw`.
            ("m_PlayerSubPrograms", Val::Arr(vec![])),
            ("_stage", Val::Str(stage.as_str().into())),
        ])
    }

    #[test]
    fn passes_type_their_program_variants_and_keep_the_residual() {
        let pass = obj(vec![
            ("m_Platforms", Val::Arr(vec![i(2), i(9)])),
            (
                "m_State",
                obj(vec![("m_Name", Val::Str("ForwardBase".into()))]),
            ),
            (
                "progVertex",
                obj(vec![(
                    "m_SubPrograms",
                    Val::Arr(vec![
                        sub_program(ShaderStage::Vertex, 0, &[]),
                        sub_program(ShaderStage::Vertex, 1, &[0]),
                    ]),
                )]),
            ),
            (
                "progFragment",
                obj(vec![(
                    "m_SubPrograms",
                    Val::Arr(vec![sub_program(ShaderStage::Fragment, 2, &[0, 1])]),
                )]),
            ),
        ]);
        let sub_shader = SubShader(obj(vec![
            ("m_Passes", Val::Arr(vec![pass])),
            ("m_LOD", i(200)),
        ]));
        assert_eq!(sub_shader.pass_names(), vec!["ForwardBase".to_owned()]);
        let passes = sub_shader.passes();
        assert_eq!(passes.len(), 1);
        assert_eq!(passes[0].name, "ForwardBase");
        assert_eq!(passes[0].platforms, vec![2, 9]);
        assert_eq!(passes[0].programs.len(), 3);
        let vertex: Vec<_> = passes[0].stage_programs(ShaderStage::Vertex).collect();
        assert_eq!(vertex.len(), 2);
        assert_eq!(vertex[1].blob_index, 1);
        assert_eq!(vertex[1].keyword_indices, vec![0]);
        assert_eq!(vertex[1].gpu_program_type, 42);
        assert_eq!(vertex[1].channels, vec![(0, 1)]);
        assert!(vertex[1].parameters.is_some());
        assert!(vertex[1].raw.get("m_PlayerSubPrograms").is_some());
        assert!(passes[0].raw.get("m_State").is_some());
    }

    #[test]
    fn variant_selection_picks_the_most_specific_eligible_variant() {
        let names = vec![
            "SHADOWS".to_owned(),
            "FOG".to_owned(),
            "INSTANCING".to_owned(),
        ];
        let mk = |blob: i64, kws: &[i64]| {
            SubProgramInfo::from_val(
                ShaderStage::Fragment,
                &sub_program(ShaderStage::Fragment, blob, kws),
            )
        };
        let variants = [mk(0, &[]), mk(1, &[0]), mk(2, &[0, 1]), mk(3, &[2])];
        let pick = |enabled: &[&str]| {
            let enabled: Vec<String> = enabled.iter().map(|s| s.to_string()).collect();
            select_variant(variants.iter(), &names, &enabled).map(|v| v.blob_index)
        };
        assert_eq!(pick(&[]), Some(0));
        assert_eq!(pick(&["SHADOWS"]), Some(1));
        assert_eq!(pick(&["SHADOWS", "FOG"]), Some(2));
        // A variant needing a keyword that is off is never picked, however specific.
        assert_eq!(pick(&["FOG"]), Some(0));
        assert_eq!(pick(&["INSTANCING", "SHADOWS", "FOG"]), Some(2));
        // No eligible variant at all.
        let only = [mk(9, &[0])];
        assert!(select_variant(only.iter(), &names, &[]).is_none());
        // Out-of-table keyword indices stay distinguishable.
        assert_eq!(mk(4, &[7]).keywords(&names), vec!["#7".to_owned()]);
    }

    #[test]
    fn pass_render_state_reads_blend_depth_cull_and_tags() {
        let float_value = |val: f32, name: &str| {
            obj(vec![
                ("val", Val::F32(val)),
                ("name", Val::Str(name.into())),
            ])
        };
        let pass = obj(vec![(
            "m_State",
            obj(vec![
                ("m_Name", Val::Str("ForwardAdd".into())),
                (
                    "m_RtBlend",
                    Val::Arr(vec![obj(vec![
                        ("blendOp", float_value(0.0, "")),
                        ("srcBlend", float_value(5.0, "")), // SrcAlpha
                        ("destBlend", float_value(6.0, "")), // OneMinusSrcAlpha
                        ("blendOpAlpha", float_value(0.0, "")),
                        ("srcBlendAlpha", float_value(1.0, "")),
                        ("destBlendAlpha", float_value(6.0, "")),
                        ("colMask", float_value(15.0, "")),
                    ])]),
                ),
                ("m_RtSeparateBlend", Val::Bool(false)),
                ("m_ZTest", float_value(4.0, "")), // LessEqual
                ("m_ZWrite", float_value(0.0, "")),
                ("m_Culling", float_value(0.0, "")), // Off
                (
                    "m_Offset",
                    obj(vec![
                        ("factor", float_value(-1.0, "")),
                        ("units", float_value(-2.0, "")),
                    ]),
                ),
                ("m_AlphaToMask", float_value(1.0, "")),
                (
                    "m_Tags",
                    obj(vec![(
                        "m_Tags",
                        Val::Arr(vec![obj(vec![
                            ("first", Val::Str("LightMode".into())),
                            ("second", Val::Str("ForwardAdd".into())),
                        ])]),
                    )]),
                ),
            ]),
        )]);
        let info = PassInfo::from_val(&pass);
        let state = info.render_state();
        assert_eq!(state.blend.src_blend, Some(BlendFactor::SrcAlpha));
        assert_eq!(state.blend.dst_blend, Some(BlendFactor::OneMinusSrcAlpha));
        assert_eq!(state.blend.color_mask, Some(0xf));
        assert!(!state.blend.is_replace());
        assert_eq!(state.depth_test, Some(CompareFunction::LessEqual));
        assert_eq!(state.depth_write, Some(false));
        assert_eq!(state.cull, Some(CullMode::Off));
        assert_eq!(state.offset, Some((-1.0, -2.0)));
        assert_eq!(state.alpha_to_mask, Some(true));
        assert_eq!(info.tag("LightMode").as_deref(), Some("ForwardAdd"));

        // A dynamic `[ _Cull ]` value and Unity's `-1` ZWrite default have no
        // constant to read: both come back `None`, never a guessed state.
        let dynamic = PassInfo::from_val(&obj(vec![(
            "m_State",
            obj(vec![
                ("m_Culling", float_value(2.0, "_Cull")),
                ("m_ZWrite", float_value(-1.0, "")),
            ]),
        )]));
        assert_eq!(dynamic.render_state().cull, None);
        assert_eq!(dynamic.render_state().depth_write, None);
        assert!(dynamic.render_state().blend.is_replace());
    }

    /// The player form as a real bundle writes it: `m_PlayerSubPrograms`
    /// nested in platform groups, `m_Platforms` as bytes, render state under
    /// `rtBlend0`/`zTest`/... with `"<noninit>"` constants, tags under
    /// `m_Tags.tags`.
    #[test]
    fn player_pass_form_reads_variants_state_and_tags() {
        let fv = |val: f32| {
            obj(vec![
                ("val", Val::F32(val)),
                ("name", Val::Str("<noninit>".into())),
            ])
        };
        let player = |blob: i64, kw: &[i64]| {
            obj(vec![
                ("m_BlobIndex", i(blob)),
                (
                    "m_KeywordIndices",
                    Val::Arr(kw.iter().map(|k| Val::UInt(*k as u64)).collect()),
                ),
                ("m_GpuProgramType", i(15)),
            ])
        };
        let prog = |variants: Vec<Val>| {
            obj(vec![
                ("m_SubPrograms", Val::Arr(Vec::new())),
                (
                    "m_PlayerSubPrograms",
                    Val::Arr(vec![
                        Val::Arr(Vec::new()),
                        Val::Arr(Vec::new()),
                        Val::Arr(Vec::new()),
                        Val::Arr(variants),
                    ]),
                ),
            ])
        };
        let pass = obj(vec![
            ("m_Platforms", Val::Bytes(vec![4])),
            (
                "m_State",
                obj(vec![
                    ("m_Name", Val::Str("FORWARD".into())),
                    (
                        "rtBlend0",
                        obj(vec![
                            ("blendOp", fv(0.0)),
                            ("srcBlend", fv(5.0)),
                            ("destBlend", fv(10.0)),
                            ("blendOpAlpha", fv(0.0)),
                            ("srcBlendAlpha", fv(5.0)),
                            ("destBlendAlpha", fv(10.0)),
                            ("colMask", fv(15.0)),
                        ]),
                    ),
                    ("rtSeparateBlend", Val::Bool(false)),
                    ("zTest", fv(8.0)),
                    ("zWrite", fv(0.0)),
                    ("culling", fv(1.0)),
                    ("offsetFactor", fv(0.0)),
                    ("offsetUnits", fv(0.0)),
                    ("alphaToMask", fv(0.0)),
                    ("lighting", Val::Bool(false)),
                    ("m_LOD", i(0)),
                    (
                        "m_Tags",
                        obj(vec![(
                            "tags",
                            Val::Arr(vec![obj(vec![
                                ("first", Val::Str("LightMode".into())),
                                ("second", Val::Str("ForwardBase".into())),
                            ])]),
                        )]),
                    ),
                ]),
            ),
            ("progVertex", prog(vec![player(3, &[]), player(4, &[0])])),
            ("progFragment", prog(vec![player(9, &[])])),
        ]);
        let info = PassInfo::from_val(&pass);
        assert_eq!(info.platforms, vec![4]);
        let vertex: Vec<_> = info.stage_programs(ShaderStage::Vertex).collect();
        assert_eq!(vertex.len(), 2);
        assert!(vertex.iter().all(|v| v.is_player));
        assert_eq!(vertex[1].blob_index, 4);
        assert_eq!(vertex[1].keyword_indices, vec![0]);
        let state = info.render_state();
        assert_eq!(state.blend.src_blend, Some(BlendFactor::SrcAlpha));
        assert_eq!(state.blend.dst_blend, Some(BlendFactor::OneMinusSrcColor));
        assert_eq!(state.depth_test, Some(CompareFunction::Always));
        assert_eq!(state.depth_write, Some(false));
        assert_eq!(state.cull, Some(CullMode::Front));
        assert_eq!(info.tag("LightMode").as_deref(), Some("ForwardBase"));
    }

    /// A player segment: sub-blob table, a parameter blob, then a program
    /// blob holding SPIR-V behind a prefix. `m_BlobIndex` names the sub-blob.
    #[test]
    fn extraction_indexes_sub_blobs_inside_a_segment() {
        let module = spirv_module();
        let params = vec![0x11u8; 16];
        let mut program = vec![0u8; 8];
        program.extend_from_slice(&module);
        let header = 4 + 2 * 12;
        let mut segment = Vec::new();
        segment.extend_from_slice(&2u32.to_le_bytes());
        segment.extend_from_slice(&(header as u32).to_le_bytes());
        segment.extend_from_slice(&(params.len() as u32).to_le_bytes());
        segment.extend_from_slice(&0u32.to_le_bytes());
        segment.extend_from_slice(&((header + params.len()) as u32).to_le_bytes());
        segment.extend_from_slice(&(program.len() as u32).to_le_bytes());
        segment.extend_from_slice(&0u32.to_le_bytes());
        segment.extend_from_slice(&params);
        segment.extend_from_slice(&program);
        let packed = compression::compress(&segment, Compression::Lz4).expect("deflate");
        let body = body("Hidden/Test", &segment, &packed);

        let programs = Shader::extracted_programs_from_bytes(&body).expect("programs");
        assert_eq!(programs.len(), 2, "{programs:?}");
        assert_eq!(programs[0].blob_index, 0);
        assert_eq!(programs[0].kind, BytecodeKind::Unknown);
        assert_eq!(programs[1].blob_index, 1);
        assert!(programs[1].is_spirv());
        assert_eq!(programs[1].bytes, module);
        assert_eq!(programs[1].offset_in_segment, header + params.len() + 8);
    }
}
