//! The real-shader path: transpile a Unity shader's own SPIR-V program to WGSL with
//! naga, and decide per material whether that path or the reproduction path draws it.
//!
//! # The two paths
//!
//! - **Reproduction** (always available): the hand-written PBR/lite WGSL in
//!   [`crate::shaders`], chosen by [`ShaderFamily`]. Every material can be drawn this
//!   way; it is the path for low-spec machines and the fallback for everything else.
//! - **Real** (the `real-shaders` feature): the asset's compiled SPIR-V program,
//!   extracted by unity-asset (`Shader::spirv_programs_from_bytes`, with the keyword
//!   variant picked by `select_variant` there or [`select_variant_candidate`] here),
//!   transpiled SPIR-V → WGSL by [`convert_spirv_to_wgsl`]. Only Vulkan programs are
//!   usable this way; a Windows (DXBC) program has no SPIR-V to convert (SMOL-V
//!   programs are decoded to SPIR-V during extraction), and conversion itself can
//!   fail on features WGSL cannot express. Every
//!   such case falls back to reproduction — [`decide_route`] is that decision, and
//!   [`RouteDecision::debug_label`] is the per-material debug display of it.
//!
//! Without the feature, [`convert_spirv_to_wgsl`] still exists and reports
//! [`RealShaderError::FeatureDisabled`], so callers do not need `cfg` of their own and
//! a default build links no naga at all (wgpu's own internal naga is its business; this
//! crate adds the dependency only under the feature).
//!
//! # Unity built-in compatibility layer (design, and what is implemented)
//!
//! A converted Unity program expects Unity's built-ins as ordinary bindings: per-draw
//! and per-material uniform blocks (`UnityPerDraw` with `unity_ObjectToWorld`,
//! `unity_MatrixVP`, ...; `UnityPerMaterial` with the material properties), global
//! uniforms (`_WorldSpaceCameraPos`, light arrays, fog), and material textures by
//! property name (`_MainTex` plus its `sampler_MainTex`). The plan is to keep the
//! converted module's own group/binding assignment (naga preserves the SPIR-V
//! `DescriptorSet`/`Binding` decorations), build the wgpu bind-group layout from the
//! reflection in [`ConvertedShader::bindings`], and fill each binding by role:
//! [`classify_binding`] / [`compat_bindings`] already label every binding with that
//! role, and [`is_unity_builtin_uniform`] recognises the built-in uniform names a
//! per-draw/per-camera block is filled from. Matrices need no transpose: Unity, SPIR-V
//! and WGSL are all column-major in memory. Clip space does differ (Unity/Vulkan Y is
//! flipped against WGSL), which naga's SPIR-V frontend handles by flipping
//! `gl_Position.y` (`adjust_coordinate_space`); depth is `[0, 1]` on both sides.
//!
//! The renderer wiring lives in `crate::real_draw`: it converts both stages,
//! merges their bindings, builds pipelines and bind groups from this reflection,
//! fills the uniform blocks by role (per-draw matrices, per-material properties,
//! frame globals: camera, lights, fog, ambient, time), binds material textures by
//! property name with Unity's defaults for missing slots, maps vertex inputs from
//! the pass's bind channels (falling back to input names), and reflects the pass
//! render state (blend/depth/cull/offset/alpha-to-coverage) into the pipeline.
//! Anything unsupported — storage resources other than a bone palette,
//! depth/comparison sampling, vertex channels the render stream does not
//! carry, a pipeline wgpu rejects — falls back to reproduction for that
//! material, with the reason in its route label.
//!
//! # Skinning
//!
//! Unity skins a `SkinnedMeshRenderer` mesh *before* the material draw (CPU
//! skinning, or a compute / transform-feedback pass under GPU skinning): the
//! material's vertex shader receives already-skinned `POSITION` / `NORMAL` /
//! `TANGENT` and normally declares no blend-weight/index inputs and no bone
//! palette at all. [`classify_skinning`] reads that off the reflection. The
//! common case ([`SkinningCompat::PreSkinned`]) is fed the renderer's
//! CPU-skinned vertex stream, exactly the vertices Unity would have handed
//! the program, so nothing skins twice. A custom program that declares
//! `BLENDWEIGHT` / `BLENDINDICES` inputs *and* a recognised bone-palette
//! binding (a `mat4` array named like `unity_SkinBoneMatrices` in a uniform
//! or storage block) skins in the shader instead
//! ([`SkinningCompat::ShaderSkins`]): it is fed bind-pose vertices, the skin
//! attributes and the palette, and the CPU stream is *not* applied. Anything
//! in between — blend inputs with no palette to read, a palette with no
//! blend inputs, a palette layout the filler cannot write — is
//! [`SkinningCompat::Unsupported`] and falls back to reproduction, because
//! guessing either way draws the bind pose or skins twice.

use unity_render_core::model::ShaderFamily;

/// One entry point of a converted module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryPointInfo {
    /// Entry-point name in the WGSL (`main`, `frag`, ...).
    pub name: String,
    /// Stage: `vertex`, `fragment`, `compute`, or another naga stage name.
    pub stage: String,
}

/// What a converted module's binding holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingKind {
    UniformBuffer,
    StorageBuffer,
    SampledTexture,
    StorageTexture,
    Sampler,
    Other,
}

/// The scalar kind of a reflected member or vertex input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScalarKind {
    Float,
    Int,
    Uint,
    Bool,
}

/// One leaf member of a uniform/storage block, as reflected from the converted
/// module. Nested structs are flattened to their leaves (the leaf name is kept,
/// offsets accumulate); an array member carries its length and stride, and a
/// matrix its column count, so a filler can write every element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberInfo {
    /// Member name (`_Color`, `unity_MatrixVP`, ...), when the module carries names.
    pub name: Option<String>,
    /// Byte offset of the first element inside the block.
    pub offset: u32,
    /// Byte size of one element (for a matrix, of one column).
    pub size: u32,
    /// Scalar kind of the components.
    pub scalar: ScalarKind,
    /// Components per element (1 scalar, 2..=4 vector; a matrix column's rows).
    pub components: u8,
    /// Matrix columns (1 for non-matrices).
    pub columns: u8,
    /// Array length (1 for non-arrays, 0 for a runtime-sized array).
    pub array_len: u32,
    /// Byte stride between array elements (0 for non-arrays).
    pub array_stride: u32,
}

/// The shape of a sampled-texture binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureInfo {
    /// Dimension: `2d`, `cube`, `3d`, `1d`, ...
    pub dimension: TextureDimension,
    /// Whether the texels are float, depth, or integer.
    pub sample: SampleKind,
    /// Whether the texture is an array.
    pub arrayed: bool,
    /// Whether the texture is multisampled.
    pub multisampled: bool,
}

/// A sampled texture's dimension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureDimension {
    D1,
    D2,
    D3,
    Cube,
}

/// A sampled texture's texel kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleKind {
    Float,
    Depth,
    Int,
    Uint,
}

/// One vertex-shader input of a converted module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VertexInputInfo {
    /// Shader location (`Location` decoration).
    pub location: u32,
    /// Input name, when the module carries names (`in_POSITION0`, ...).
    pub name: Option<String>,
    /// Scalar kind of the components.
    pub scalar: ScalarKind,
    /// Components the shader reads (1..=4).
    pub components: u8,
}

/// One resource binding of a converted module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingInfo {
    /// Bind group (`DescriptorSet` in the SPIR-V).
    pub group: u32,
    /// Binding index inside the group.
    pub binding: u32,
    /// Variable name, when the module carries names.
    pub name: Option<String>,
    /// What the binding holds.
    pub kind: BindingKind,
    /// Block members for buffer bindings; empty otherwise.
    pub members: Vec<MemberInfo>,
    /// Block byte size for buffer bindings; 0 otherwise.
    pub size: u32,
    /// Texture shape for sampled-texture bindings.
    pub texture: Option<TextureInfo>,
    /// Whether a sampler binding is a comparison (shadow) sampler.
    pub sampler_comparison: bool,
    /// Stage visibility bitmask: 1 vertex, 2 fragment.
    pub visibility: u8,
}

/// A SPIR-V program transpiled to WGSL, with the reflection a renderer needs to bind it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConvertedShader {
    /// The WGSL source.
    pub wgsl: String,
    /// Entry points, in module order.
    pub entry_points: Vec<EntryPointInfo>,
    /// Resource bindings, sorted by `(group, binding)`.
    pub bindings: Vec<BindingInfo>,
    /// Vertex inputs, sorted by location (empty for a fragment-only module).
    pub vertex_inputs: Vec<VertexInputInfo>,
}

impl ConvertedShader {
    /// The entry point for a stage (`vertex` / `fragment`), when the module has one.
    pub fn entry_point(&self, stage: &str) -> Option<&EntryPointInfo> {
        self.entry_points.iter().find(|e| e.stage == stage)
    }

    /// Whether this module can draw a mesh pass: it has both a vertex and a fragment
    /// entry point. (Unity stores the two stages as separate programs; a caller that
    /// converts them separately checks each with [`Self::entry_point`] instead.)
    pub fn is_drawable(&self) -> bool {
        self.entry_point("vertex").is_some() && self.entry_point("fragment").is_some()
    }
}

/// Why a SPIR-V program could not be turned into WGSL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RealShaderError {
    /// The `real-shaders` feature is off in this build.
    FeatureDisabled,
    /// naga's SPIR-V frontend rejected the module.
    Parse(String),
    /// The module parsed but failed naga validation for WGSL capabilities.
    Validate(String),
    /// The module validated but the WGSL backend could not emit it.
    Write(String),
}

impl std::fmt::Display for RealShaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RealShaderError::FeatureDisabled => {
                write!(f, "the real-shaders feature is disabled in this build")
            }
            RealShaderError::Parse(e) => write!(f, "SPIR-V parse failed: {e}"),
            RealShaderError::Validate(e) => write!(f, "SPIR-V validation failed: {e}"),
            RealShaderError::Write(e) => write!(f, "WGSL emission failed: {e}"),
        }
    }
}

impl std::error::Error for RealShaderError {}

/// Transpile one raw SPIR-V module to WGSL.
///
/// The module is parsed, validated against WGSL's capabilities and emitted; any step
/// failing is an error the caller falls back from, never a panic. Coordinate space is
/// adjusted for WGSL (naga flips `gl_Position.y`), matching what a Vulkan program
/// expects to land in a WebGPU clip space.
#[cfg(feature = "real-shaders")]
pub fn convert_spirv_to_wgsl(spirv: &[u8]) -> Result<ConvertedShader, RealShaderError> {
    let options = naga::front::spv::Options {
        adjust_coordinate_space: true,
        // Unity programs use whatever capabilities their HLSL needed; rejecting a
        // module for an unknown capability up front would lose shaders naga could
        // otherwise convert. Validation below is the real gate.
        strict_capabilities: false,
        block_ctx_dump_prefix: None,
    };
    let module = naga::front::spv::parse_u8_slice(spirv, &options)
        .map_err(|e| RealShaderError::Parse(e.to_string()))?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::default(),
    )
    .validate(&module)
    .map_err(|e| RealShaderError::Validate(e.to_string()))?;
    let wgsl =
        naga::back::wgsl::write_string(&module, &info, naga::back::wgsl::WriterFlags::empty())
            .map_err(|e| RealShaderError::Write(e.to_string()))?;

    let entry_points: Vec<EntryPointInfo> = module
        .entry_points
        .iter()
        .map(|ep| EntryPointInfo {
            name: ep.name.clone(),
            stage: format!("{:?}", ep.stage).to_ascii_lowercase(),
        })
        .collect();
    let visibility = entry_points.iter().fold(0u8, |acc, ep| {
        acc | match ep.stage.as_str() {
            "vertex" => 1,
            "fragment" => 2,
            _ => 0,
        }
    });
    let mut bindings: Vec<BindingInfo> = module
        .global_variables
        .iter()
        .filter_map(|(_, var)| {
            let binding = var.binding.as_ref()?;
            let ty = &module.types[var.ty];
            let mut info = BindingInfo {
                group: binding.group,
                binding: binding.binding,
                name: var.name.clone(),
                kind: BindingKind::Other,
                members: Vec::new(),
                size: 0,
                texture: None,
                sampler_comparison: false,
                visibility,
            };
            match &ty.inner {
                naga::TypeInner::Image {
                    dim,
                    arrayed,
                    class,
                } => {
                    let (kind, sample, multisampled) = match class {
                        naga::ImageClass::Sampled { kind, multi } => (
                            BindingKind::SampledTexture,
                            match kind {
                                naga::ScalarKind::Float => SampleKind::Float,
                                naga::ScalarKind::Sint => SampleKind::Int,
                                naga::ScalarKind::Uint => SampleKind::Uint,
                                _ => SampleKind::Float,
                            },
                            *multi,
                        ),
                        naga::ImageClass::Depth { multi } => {
                            (BindingKind::SampledTexture, SampleKind::Depth, *multi)
                        }
                        naga::ImageClass::Storage { .. } => {
                            (BindingKind::StorageTexture, SampleKind::Float, false)
                        }
                        _ => (BindingKind::Other, SampleKind::Float, false),
                    };
                    info.kind = kind;
                    info.texture = Some(TextureInfo {
                        dimension: match dim {
                            naga::ImageDimension::D1 => TextureDimension::D1,
                            naga::ImageDimension::D2 => TextureDimension::D2,
                            naga::ImageDimension::D3 => TextureDimension::D3,
                            naga::ImageDimension::Cube => TextureDimension::Cube,
                        },
                        sample,
                        arrayed: *arrayed,
                        multisampled,
                    });
                }
                naga::TypeInner::Sampler { comparison } => {
                    info.kind = BindingKind::Sampler;
                    info.sampler_comparison = *comparison;
                }
                _ => {
                    info.kind = match var.space {
                        naga::AddressSpace::Uniform => BindingKind::UniformBuffer,
                        naga::AddressSpace::Storage { .. } => BindingKind::StorageBuffer,
                        _ => BindingKind::Other,
                    };
                    let mut layouter = naga::proc::Layouter::default();
                    if layouter.update(module.to_ctx()).is_ok() {
                        info.size = layouter[var.ty].size;
                    }
                    flatten_members(&module, var.ty, 0, 1, 0, &mut info.members);
                }
            }
            Some(info)
        })
        .collect();
    bindings.sort_by_key(|b| (b.group, b.binding));

    let mut vertex_inputs = Vec::new();
    for ep in &module.entry_points {
        if ep.stage != naga::ShaderStage::Vertex {
            continue;
        }
        for arg in &ep.function.arguments {
            collect_vertex_inputs(
                &module,
                arg.ty,
                arg.name.clone(),
                arg.binding.as_ref(),
                &mut vertex_inputs,
            );
        }
    }
    vertex_inputs.sort_by_key(|input| input.location);
    Ok(ConvertedShader {
        wgsl,
        entry_points,
        bindings,
        vertex_inputs,
    })
}

/// Flatten a block type to leaf members. `array_len`/`array_stride` describe an
/// enclosing array (1/0 at the top); a nested struct's leaves inherit them, an
/// array of structs multiplies through.
#[cfg(feature = "real-shaders")]
fn flatten_members(
    module: &naga::Module,
    ty: naga::Handle<naga::Type>,
    base_offset: u32,
    array_len: u32,
    array_stride: u32,
    out: &mut Vec<MemberInfo>,
) {
    let scalar_of = |scalar: naga::Scalar| match scalar.kind {
        naga::ScalarKind::Float => ScalarKind::Float,
        naga::ScalarKind::Sint => ScalarKind::Int,
        naga::ScalarKind::Uint => ScalarKind::Uint,
        _ => ScalarKind::Bool,
    };
    match &module.types[ty].inner {
        naga::TypeInner::Struct { members, .. } => {
            for member in members {
                let before = out.len();
                flatten_members(
                    module,
                    member.ty,
                    base_offset + member.offset,
                    array_len,
                    array_stride,
                    out,
                );
                // A struct member's own name wins over an unnamed leaf; a named
                // leaf inside a named struct keeps the leaf name (the uniform a
                // filler looks up is the leaf).
                if member.name.is_some() {
                    for leaf in &mut out[before..] {
                        if leaf.name.is_none() {
                            leaf.name = member.name.clone();
                        }
                    }
                }
            }
        }
        naga::TypeInner::Array { base, size, stride } => {
            let len = match size {
                naga::ArraySize::Constant(n) => n.get(),
                // Runtime-sized (storage) array: 0, so a fixed length-1
                // array stays distinguishable from it.
                _ => 0,
            };
            flatten_members(
                module,
                *base,
                base_offset,
                array_len.saturating_mul(len),
                if array_stride == 0 {
                    *stride
                } else {
                    array_stride
                },
                out,
            );
        }
        naga::TypeInner::Matrix {
            columns,
            rows,
            scalar,
        } => out.push(MemberInfo {
            name: module.types[ty].name.clone(),
            offset: base_offset,
            size: u32::from(*rows) * 4,
            scalar: scalar_of(*scalar),
            components: u8::from(*rows),
            columns: u8::from(*columns),
            array_len,
            array_stride,
        }),
        naga::TypeInner::Vector { size, scalar } => out.push(MemberInfo {
            name: module.types[ty].name.clone(),
            offset: base_offset,
            size: u32::from(*size) * 4,
            scalar: scalar_of(*scalar),
            components: u8::from(*size),
            columns: 1,
            array_len,
            array_stride,
        }),
        naga::TypeInner::Scalar(scalar) => out.push(MemberInfo {
            name: module.types[ty].name.clone(),
            offset: base_offset,
            size: 4,
            scalar: scalar_of(*scalar),
            components: 1,
            columns: 1,
            array_len,
            array_stride,
        }),
        _ => {}
    }
}

/// Collect vertex inputs from an entry-point argument: a plain located input,
/// or a struct of them (Unity's HLSL `appdata` shape after SPIR-V lowering).
#[cfg(feature = "real-shaders")]
fn collect_vertex_inputs(
    module: &naga::Module,
    ty: naga::Handle<naga::Type>,
    name: Option<String>,
    binding: Option<&naga::Binding>,
    out: &mut Vec<VertexInputInfo>,
) {
    let shape = |ty: naga::Handle<naga::Type>| -> Option<(ScalarKind, u8)> {
        let scalar_of = |scalar: naga::Scalar| match scalar.kind {
            naga::ScalarKind::Float => ScalarKind::Float,
            naga::ScalarKind::Sint => ScalarKind::Int,
            naga::ScalarKind::Uint => ScalarKind::Uint,
            _ => ScalarKind::Bool,
        };
        match &module.types[ty].inner {
            naga::TypeInner::Scalar(scalar) => Some((scalar_of(*scalar), 1)),
            naga::TypeInner::Vector { size, scalar } => Some((scalar_of(*scalar), u8::from(*size))),
            _ => None,
        }
    };
    if let Some(naga::Binding::Location { location, .. }) = binding {
        if let Some((scalar, components)) = shape(ty) {
            out.push(VertexInputInfo {
                location: *location,
                name,
                scalar,
                components,
            });
        }
        return;
    }
    if let naga::TypeInner::Struct { members, .. } = &module.types[ty].inner {
        for member in members {
            collect_vertex_inputs(
                module,
                member.ty,
                member.name.clone().or_else(|| name.clone()),
                member.binding.as_ref(),
                out,
            );
        }
    }
}

/// Transpile one raw SPIR-V module to WGSL. Without the `real-shaders` feature this
/// always reports [`RealShaderError::FeatureDisabled`] and links no naga.
#[cfg(not(feature = "real-shaders"))]
pub fn convert_spirv_to_wgsl(_spirv: &[u8]) -> Result<ConvertedShader, RealShaderError> {
    Err(RealShaderError::FeatureDisabled)
}

/// Which path draws a material.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderRoute {
    /// The asset's own program, transpiled to WGSL.
    Real,
    /// The hand-written approximation for the material's shader family.
    Reproduction,
}

/// The per-material route decision, with the reason, for debug display and logging.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteDecision {
    /// The chosen path.
    pub route: ShaderRoute,
    /// The material's reproduction family (what it falls back to, and what the
    /// reproduction path would have used anyway).
    pub family: ShaderFamily,
    /// Why this route: `converted SPIR-V`, `no SPIR-V program`, the conversion error, ...
    pub reason: String,
}

impl RouteDecision {
    /// One-line debug label for a material, e.g.
    /// `[real] Body (converted SPIR-V)` or
    /// `[repro:Toon] Body (no SPIR-V program in bundle)`.
    pub fn debug_label(&self, material_name: &str) -> String {
        match self.route {
            ShaderRoute::Real => format!("[real] {material_name} ({})", self.reason),
            ShaderRoute::Reproduction => {
                format!(
                    "[repro:{:?}] {material_name} ({})",
                    self.family, self.reason
                )
            }
        }
    }
}

/// Decide a material's route.
///
/// `prefer_real` is the caller's switch (feature, quality tier, user setting).
/// `conversion` is the result of converting the selected variant's SPIR-V program, or
/// `None` when the bundle has no usable SPIR-V for this material at all (DXBC-only,
/// no matching variant, ...). Anything short of a successfully
/// converted, drawable module falls back to reproduction, with the reason kept.
pub fn decide_route(
    family: ShaderFamily,
    prefer_real: bool,
    conversion: Option<&Result<ConvertedShader, RealShaderError>>,
) -> RouteDecision {
    let reproduction = |reason: String| RouteDecision {
        route: ShaderRoute::Reproduction,
        family,
        reason,
    };
    if !prefer_real {
        return reproduction("real-shader path not requested".to_owned());
    }
    match conversion {
        None => reproduction("no SPIR-V program in bundle".to_owned()),
        Some(Err(e)) => reproduction(format!("conversion failed: {e}")),
        Some(Ok(converted)) if !converted.is_drawable() => {
            reproduction("converted module has no vertex+fragment entry points".to_owned())
        }
        Some(Ok(_)) => RouteDecision {
            route: ShaderRoute::Real,
            family,
            reason: "converted SPIR-V".to_owned(),
        },
    }
}

/// Merge the vertex and fragment conversions of one pass into one reflection:
/// bindings union by `(group, binding)` with visibility unioned. A binding the
/// two stages disagree on (kind or block size) is an error the caller falls
/// back from. The merged `wgsl` is empty — each stage keeps its own module —
/// but entry points and vertex inputs carry over, so [`decide_route`] and the
/// binding classification work on the merge exactly as on one module.
pub fn merge_stage_conversions(
    vertex: &ConvertedShader,
    fragment: &ConvertedShader,
) -> Result<ConvertedShader, RealShaderError> {
    let mut bindings: Vec<BindingInfo> = Vec::new();
    for binding in vertex.bindings.iter().chain(&fragment.bindings) {
        if let Some(existing) = bindings
            .iter_mut()
            .find(|b| b.group == binding.group && b.binding == binding.binding)
        {
            if existing.kind != binding.kind
                || (existing.kind == BindingKind::UniformBuffer && existing.size != binding.size)
            {
                return Err(RealShaderError::Validate(format!(
                    "stages disagree on binding {}.{}",
                    binding.group, binding.binding
                )));
            }
            existing.visibility |= binding.visibility;
            if existing.members.is_empty() {
                existing.members = binding.members.clone();
            }
            if existing.name.is_none() {
                existing.name = binding.name.clone();
            }
        } else {
            bindings.push(binding.clone());
        }
    }
    bindings.sort_by_key(|b| (b.group, b.binding));
    let mut entry_points = vertex.entry_points.clone();
    entry_points.extend(fragment.entry_points.iter().cloned());
    Ok(ConvertedShader {
        wgsl: String::new(),
        entry_points,
        bindings,
        vertex_inputs: vertex.vertex_inputs.clone(),
    })
}

/// One keyword variant candidate, in the renderer's own terms (unity-asset's
/// `SubProgramInfo` is the same idea at the parsing layer; this keeps the renderer
/// independent of the parser's types).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariantCandidate {
    /// Keywords this variant was compiled with.
    pub keywords: Vec<String>,
    /// Index of the variant's program in its platform row's blob segments
    /// (`m_BlobIndex`), carried through for the caller to fetch the bytes.
    pub blob_index: i64,
}

/// Pick the variant a material uses: eligible only when every keyword it was compiled
/// with is enabled, most specific (most keywords) wins, ties go to the first listed.
/// `enabled` is the material's valid keywords plus the caller's global keywords.
pub fn select_variant_candidate<'a>(
    candidates: &'a [VariantCandidate],
    enabled: &[String],
) -> Option<&'a VariantCandidate> {
    let mut best: Option<(&VariantCandidate, usize)> = None;
    for candidate in candidates {
        if !candidate
            .keywords
            .iter()
            .all(|k| enabled.iter().any(|e| e == k))
        {
            continue;
        }
        if best.is_none_or(|(_, matched)| candidate.keywords.len() > matched) {
            best = Some((candidate, candidate.keywords.len()));
        }
    }
    best.map(|(candidate, _)| candidate)
}

/// Mesh channel of the blend weights (Unity `VertexAttribute.BlendWeight`).
pub const CHANNEL_BLEND_WEIGHT: i64 = 12;
/// Mesh channel of the blend indices (Unity `VertexAttribute.BlendIndices`).
pub const CHANNEL_BLEND_INDICES: i64 = 13;

/// The mesh channel a vertex input reads when it is a skinning input: the
/// pass's bind channels first (`(source, target)` pairs, target = shader
/// location), then the input name (`in_BLENDWEIGHT0`, `BLENDINDICES`, ...).
/// `None` for every non-skinning input.
pub fn blend_channel(input: &VertexInputInfo, channels: &[(i64, i64)]) -> Option<i64> {
    if let Some((source, _)) = channels
        .iter()
        .find(|(_, target)| *target == i64::from(input.location))
    {
        return matches!(*source, CHANNEL_BLEND_WEIGHT | CHANNEL_BLEND_INDICES).then_some(*source);
    }
    let upper = input.name.as_deref()?.to_ascii_uppercase();
    if upper.contains("BLENDWEIGHT")
        || upper.contains("BLEND_WEIGHT")
        || upper.contains("BONEWEIGHT")
        || upper.contains("SKINWEIGHT")
    {
        Some(CHANNEL_BLEND_WEIGHT)
    } else if upper.contains("BLENDINDICES")
        || upper.contains("BLEND_INDICES")
        || upper.contains("BLENDINDEX")
        || upper.contains("BONEINDICES")
        || upper.contains("BONEINDEX")
        || upper.contains("SKININDICES")
    {
        Some(CHANNEL_BLEND_INDICES)
    } else {
        None
    }
}

/// A bone palette a converted program reads: a `mat4` (or `mat4x3`) array
/// member of a uniform/storage block, located by reflection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BonePalette {
    /// Bind group of the block holding the palette.
    pub group: u32,
    /// Binding index of that block.
    pub binding: u32,
    /// Whether the block is a storage buffer (a `StructuredBuffer` in HLSL)
    /// rather than a uniform block.
    pub storage: bool,
    /// The palette member's name (`unity_SkinBoneMatrices`, ...), or the
    /// binding's when the member is unnamed.
    pub name: String,
    /// Byte offset of the first matrix inside the block.
    pub member_offset: u32,
    /// Matrix columns the shader reads: 4 for `mat4`, 3 for `mat4x3`.
    pub columns: u8,
    /// Palette capacity in bones; `None` for a runtime-sized storage array.
    pub array_len: Option<u32>,
    /// Byte stride between consecutive matrices.
    pub array_stride: u32,
}

impl BonePalette {
    /// One-line description for route labels, e.g.
    /// `unity_SkinBoneMatrices (uniform, 64 mat4)`.
    pub fn label(&self) -> String {
        let kind = if self.storage { "storage" } else { "uniform" };
        let shape = if self.columns == 3 { "mat4x3" } else { "mat4" };
        match self.array_len {
            Some(len) => format!("{} ({kind}, {len} {shape})", self.name),
            None => format!("{} ({kind}, runtime {shape} array)", self.name),
        }
    }

    /// Whether a mesh with `bones` bones fits this palette. A runtime-sized
    /// storage array fits any count the filler has room for (the draw side
    /// caps that); a fixed uniform array is a hard capacity.
    pub fn fits(&self, bones: usize) -> bool {
        self.array_len.is_none_or(|len| bones <= len as usize)
    }
}

/// How a converted program expects skinning to happen (see the module docs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkinningCompat {
    /// No blend inputs and no palette: the engine skins before the draw, so
    /// the program is fed already-skinned vertices (Unity's normal shape).
    PreSkinned,
    /// Blend weight/index inputs plus this palette: the program skins in
    /// its vertex shader and is fed bind-pose vertices and the palette.
    ShaderSkins(BonePalette),
    /// A shape the compatibility layer cannot feed without guessing; the
    /// material falls back to reproduction for this reason.
    Unsupported(String),
}

impl SkinningCompat {
    /// The skinning half of a route label.
    pub fn label(&self) -> String {
        match self {
            SkinningCompat::PreSkinned => "skinning: pre-skinned vertices                 (no blend inputs or bone palette; engine-side skinning, not applied twice)"
                .to_owned(),
            SkinningCompat::ShaderSkins(palette) => format!(
                "skinning: shader skins bind pose via palette {} + blend weight/index inputs",
                palette.label()
            ),
            SkinningCompat::Unsupported(reason) => format!("skinning unsupported: {reason}"),
        }
    }
}

/// Whether a name looks like a bone palette (`unity_SkinBoneMatrices`,
/// `_BoneMatrices`, `_SkinMatrices`, ...). Deliberately name-based: a
/// `mat4` array with any other name is some other per-draw data (instance
/// matrices, light matrices) and must not be filled with bones.
fn is_palette_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("bone") || lower.contains("skin")
}

/// Decide how a converted vertex program skins, from its vertex inputs, the
/// pass's bind channels and the merged bindings. See [`SkinningCompat`].
pub fn classify_skinning(
    inputs: &[VertexInputInfo],
    channels: &[(i64, i64)],
    bindings: &[BindingInfo],
) -> SkinningCompat {
    let mut has_weights = false;
    let mut has_indices = false;
    for input in inputs {
        match blend_channel(input, channels) {
            Some(CHANNEL_BLEND_WEIGHT) => has_weights = true,
            Some(CHANNEL_BLEND_INDICES) => has_indices = true,
            _ => {}
        }
    }
    // Palette candidates: palette-named members (or members of a
    // palette-named block) in uniform/storage blocks. A candidate whose
    // layout is not a writable matrix array is remembered, so the fallback
    // reason names the layout instead of claiming there is no palette.
    let mut palettes: Vec<BonePalette> = Vec::new();
    let mut malformed: Option<String> = None;
    for binding in bindings {
        let storage = match binding.kind {
            BindingKind::UniformBuffer => false,
            BindingKind::StorageBuffer => true,
            _ => continue,
        };
        let binding_name = binding.name.as_deref().unwrap_or("");
        for member in &binding.members {
            let member_name = member.name.as_deref().unwrap_or("");
            if !is_palette_name(member_name) && !is_palette_name(binding_name) {
                continue;
            }
            let name = if member_name.is_empty() {
                binding_name.to_owned()
            } else {
                member_name.to_owned()
            };
            let is_matrix_array = member.scalar == ScalarKind::Float
                && member.components == 4
                && matches!(member.columns, 3 | 4)
                && member.array_stride >= u32::from(member.columns) * 16;
            if !is_matrix_array {
                malformed.get_or_insert_with(|| {
                    format!(
                        "bone palette {name} has an unsupported layout                          ({} column(s) x {} component(s), array stride {});                          expected a mat4/mat4x3 array",
                        member.columns, member.components, member.array_stride
                    )
                });
                continue;
            }
            // Reflection reports a runtime-sized array as length 0.
            let array_len = if member.array_len == 0 {
                None
            } else {
                Some(member.array_len)
            };
            palettes.push(BonePalette {
                group: binding.group,
                binding: binding.binding,
                storage,
                name,
                member_offset: member.offset,
                columns: member.columns,
                array_len,
                array_stride: member.array_stride,
            });
        }
    }
    match (has_weights, has_indices) {
        (false, false) => {
            if let Some(palette) = palettes.first() {
                SkinningCompat::Unsupported(format!(
                    "bone palette {} but no blend weight/index inputs;                      cannot tell how the program fetches bone indices",
                    palette.label()
                ))
            } else if let Some(reason) = malformed {
                SkinningCompat::Unsupported(reason)
            } else {
                SkinningCompat::PreSkinned
            }
        }
        (true, true) => match palettes.len() {
            1 => SkinningCompat::ShaderSkins(palettes.remove(0)),
            0 => SkinningCompat::Unsupported(malformed.unwrap_or_else(|| {
                "blend weight/index inputs but no recognised bone palette binding                  (expected a mat4 array named like unity_SkinBoneMatrices or                  _BoneMatrices in a uniform/storage block); feeding pre-skinned                  vertices would skin twice, bind pose would not move"
                    .to_owned()
            })),
            _ => SkinningCompat::Unsupported(format!(
                "multiple bone palette candidates ({})",
                palettes
                    .iter()
                    .map(BonePalette::label)
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        },
        (true, false) => SkinningCompat::Unsupported(
            "blend weight inputs but no blend index inputs".to_owned(),
        ),
        (false, true) => SkinningCompat::Unsupported(
            "blend index inputs but no blend weight inputs".to_owned(),
        ),
    }
}

/// The role a converted binding plays in the Unity compatibility layer: where the
/// renderer fills it from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnityBindingRole {
    /// `UnityPerDraw`-style block: object matrices and per-draw data, filled per draw.
    PerDrawUniforms,
    /// `UnityPerMaterial`-style block: the material's properties, filled per material.
    PerMaterialUniforms,
    /// A global uniform block (camera, lights, fog, time): filled per frame.
    GlobalUniforms,
    /// A material texture slot, by property name (`_MainTex`).
    MaterialTexture(String),
    /// The sampler paired with a material texture slot, by texture property name.
    MaterialSampler(String),
    /// A renderer-supplied texture (depth, opaque/grab pass, shadow map, ...).
    BuiltinTexture(String),
    /// A standalone bone-palette block, by palette name; filled per skinned
    /// draw (see [`classify_skinning`]). A palette inside a larger block
    /// keeps that block's role.
    BonePalette(String),
    /// Not recognised: the caller must decide, or fall back.
    Unknown,
}

/// A converted binding labelled with its compatibility-layer role.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompatBinding {
    /// The reflected binding.
    pub binding: BindingInfo,
    /// Where the renderer fills it from.
    pub role: UnityBindingRole,
}

/// Unity built-in uniform names (the members of the per-draw / per-camera / global
/// blocks a converted program reads). Recognising them is how the compatibility layer
/// knows a block is filled from renderer state rather than material properties.
pub fn is_unity_builtin_uniform(name: &str) -> bool {
    matches!(
        name,
        "unity_ObjectToWorld"
            | "unity_WorldToObject"
            | "unity_MatrixVP"
            | "unity_MatrixV"
            | "unity_MatrixP"
            | "unity_MatrixInvV"
            | "unity_MatrixInvP"
            | "unity_MatrixInvVP"
            | "unity_MatrixMV"
            | "unity_MatrixMVP"
            | "unity_MatrixTMV"
            | "unity_MatrixTMTMV"
            | "unity_CameraToWorld"
            | "unity_CameraInvProjection"
            | "_WorldSpaceCameraPos"
            | "_ProjectionParams"
            | "_ScreenParams"
            | "_ZBufferParams"
            | "_Time"
            | "_SinTime"
            | "_CosTime"
            | "unity_DeltaTime"
            | "unity_LightColor"
            | "unity_LightPosition"
            | "unity_LightAtten"
            | "unity_SpotDirection"
            | "_WorldSpaceLightPos0"
            | "_LightColor0"
            | "unity_SHAr"
            | "unity_SHAg"
            | "unity_SHAb"
            | "unity_SHBr"
            | "unity_SHBg"
            | "unity_SHBb"
            | "unity_SHC"
            | "unity_FogColor"
            | "unity_FogParams"
            | "unity_AmbientSky"
            | "unity_AmbientEquator"
            | "unity_AmbientGround"
            | "unity_ColorSpaceGrey"
            | "unity_ColorSpaceDouble"
            | "unity_ColorSpaceDielectricSpec"
            | "unity_ColorSpaceLuminance"
            | "_LightMapUV"
            | "unity_LightmapST"
            | "unity_DynamicLightmapST"
            | "unity_LODFade"
            | "unity_WorldTransformParams"
            | "unity_RenderingLayer"
            | "unity_SkinBoneMatrices"
            | "unity_BoneMatrices"
    ) || name.starts_with("unity_")
        || name.starts_with("_Light")
}

/// Renderer-supplied texture names a converted program may sample.
fn is_builtin_texture(name: &str) -> bool {
    matches!(
        name,
        "_CameraDepthTexture"
            | "_CameraDepthNormalsTexture"
            | "_CameraOpaqueTexture"
            | "_GrabTexture"
            | "_CameraColorTexture"
            | "unity_Lightmap"
            | "unity_LightmapInd"
            | "unity_DynamicLightmap"
            | "unity_DynamicDirectionality"
            | "unity_ShadowMask"
            | "_ShadowMapTexture"
            | "unity_SpecCube0"
            | "unity_SpecCube1"
    ) || name.starts_with("unity_")
}

/// Label one converted binding with its compatibility-layer role.
///
/// Uniform blocks are recognised by their well-known names first, then by their
/// members: a block whose members are all Unity built-ins is a global/per-draw block,
/// anything else is treated as material properties. Textures are material slots by
/// property name unless they are renderer-supplied; samplers pair with the texture
/// named after the `sampler_` prefix Unity's compiler emits.
pub fn classify_binding(binding: &BindingInfo) -> UnityBindingRole {
    let name = binding.name.as_deref().unwrap_or("");
    match binding.kind {
        BindingKind::UniformBuffer | BindingKind::StorageBuffer
            if is_palette_name(name)
                && !binding.members.is_empty()
                && binding
                    .members
                    .iter()
                    .all(|m| m.name.as_deref().is_some_and(is_palette_name) && m.columns >= 3) =>
        {
            UnityBindingRole::BonePalette(name.to_owned())
        }
        BindingKind::UniformBuffer | BindingKind::StorageBuffer => match name {
            "UnityPerDraw" | "UnityPerDrawSprite" => UnityBindingRole::PerDrawUniforms,
            "UnityPerMaterial" => UnityBindingRole::PerMaterialUniforms,
            _ if !binding.members.is_empty()
                && binding
                    .members
                    .iter()
                    .all(|m| m.name.as_deref().is_some_and(is_unity_builtin_uniform)) =>
            {
                UnityBindingRole::GlobalUniforms
            }
            _ if name.starts_with("Unity") => UnityBindingRole::GlobalUniforms,
            _ => UnityBindingRole::PerMaterialUniforms,
        },
        BindingKind::SampledTexture | BindingKind::StorageTexture => {
            if is_builtin_texture(name) {
                UnityBindingRole::BuiltinTexture(name.to_owned())
            } else if name.is_empty() {
                UnityBindingRole::Unknown
            } else {
                UnityBindingRole::MaterialTexture(name.to_owned())
            }
        }
        BindingKind::Sampler => {
            // Unity's compiler names the sampler `sampler_MainTex` for texture `_MainTex`:
            // stripping `sampler` (not `sampler_`) leaves the property name intact.
            let texture = name.strip_prefix("sampler").unwrap_or(name);
            if texture.is_empty() {
                UnityBindingRole::Unknown
            } else {
                UnityBindingRole::MaterialSampler(texture.to_owned())
            }
        }
        BindingKind::Other => UnityBindingRole::Unknown,
    }
}

/// Every binding of a converted module, labelled for the compatibility layer.
pub fn compat_bindings(converted: &ConvertedShader) -> Vec<CompatBinding> {
    converted
        .bindings
        .iter()
        .map(|binding| CompatBinding {
            role: classify_binding(binding),
            binding: binding.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn converted(drawable: bool) -> ConvertedShader {
        ConvertedShader {
            wgsl: String::new(),
            entry_points: if drawable {
                vec![
                    EntryPointInfo {
                        name: "main".into(),
                        stage: "vertex".into(),
                    },
                    EntryPointInfo {
                        name: "frag".into(),
                        stage: "fragment".into(),
                    },
                ]
            } else {
                vec![EntryPointInfo {
                    name: "main".into(),
                    stage: "vertex".into(),
                }]
            },
            bindings: Vec::new(),
            vertex_inputs: Vec::new(),
        }
    }

    #[test]
    fn route_decision_falls_back_with_a_reason() {
        let ok = Ok(converted(true));
        let decision = decide_route(ShaderFamily::Toon, true, Some(&ok));
        assert_eq!(decision.route, ShaderRoute::Real);
        assert_eq!(
            decision.debug_label("Body"),
            "[real] Body (converted SPIR-V)"
        );

        let decision = decide_route(ShaderFamily::Toon, false, Some(&ok));
        assert_eq!(decision.route, ShaderRoute::Reproduction);

        let decision = decide_route(ShaderFamily::Toon, true, None);
        assert_eq!(decision.route, ShaderRoute::Reproduction);
        assert!(decision
            .debug_label("Body")
            .starts_with("[repro:Toon] Body ("));

        let err = Err(RealShaderError::Parse("bad magic".into()));
        let decision = decide_route(ShaderFamily::Standard, true, Some(&err));
        assert_eq!(decision.route, ShaderRoute::Reproduction);
        assert!(decision.reason.contains("bad magic"), "{}", decision.reason);

        let half = Ok(converted(false));
        let decision = decide_route(ShaderFamily::Other, true, Some(&half));
        assert_eq!(decision.route, ShaderRoute::Reproduction);
    }

    #[test]
    fn variant_candidate_selection_matches_the_keyword_rule() {
        let candidates = vec![
            VariantCandidate {
                keywords: vec![],
                blob_index: 0,
            },
            VariantCandidate {
                keywords: vec!["SHADOWS".into()],
                blob_index: 1,
            },
            VariantCandidate {
                keywords: vec!["SHADOWS".into(), "FOG".into()],
                blob_index: 2,
            },
        ];
        let pick = |enabled: &[&str]| {
            let enabled: Vec<String> = enabled.iter().map(|s| s.to_string()).collect();
            select_variant_candidate(&candidates, &enabled).map(|c| c.blob_index)
        };
        assert_eq!(pick(&[]), Some(0));
        assert_eq!(pick(&["SHADOWS"]), Some(1));
        assert_eq!(pick(&["FOG", "SHADOWS"]), Some(2));
        assert_eq!(pick(&["FOG"]), Some(0));
    }

    #[test]
    fn skinning_classification_reads_inputs_and_palette() {
        let input = |location: u32, name: &str, scalar: ScalarKind| VertexInputInfo {
            location,
            name: Some(name.to_owned()),
            scalar,
            components: 4,
        };
        let pos = input(0, "in_POSITION0", ScalarKind::Float);
        let weights = input(2, "in_BLENDWEIGHT0", ScalarKind::Float);
        let indices = input(3, "in_BLENDINDICES0", ScalarKind::Uint);
        let palette_binding = |kind: BindingKind, columns: u8, array_len: u32| BindingInfo {
            group: 0,
            binding: 5,
            name: Some("UnityPerDraw".into()),
            kind,
            members: vec![MemberInfo {
                name: Some("unity_SkinBoneMatrices".into()),
                offset: 64,
                size: 64,
                scalar: ScalarKind::Float,
                components: 4,
                columns,
                array_len,
                array_stride: u32::from(columns) * 16,
            }],
            size: 64 + array_len * u32::from(columns) * 16,
            texture: None,
            sampler_comparison: false,
            visibility: 1,
        };

        // Unity's normal shape: no blend inputs, no palette. The engine
        // skins before the draw, so the program gets pre-skinned vertices.
        assert_eq!(
            classify_skinning(std::slice::from_ref(&pos), &[], &[]),
            SkinningCompat::PreSkinned
        );
        // Blend inputs plus a fixed uniform palette: the shader skins.
        let compat = classify_skinning(
            &[pos.clone(), weights.clone(), indices.clone()],
            &[],
            &[palette_binding(BindingKind::UniformBuffer, 4, 64)],
        );
        match &compat {
            SkinningCompat::ShaderSkins(palette) => {
                assert_eq!(palette.name, "unity_SkinBoneMatrices");
                assert_eq!(palette.array_len, Some(64));
                assert!(!palette.storage);
                assert!(palette.fits(64));
                assert!(!palette.fits(65));
            }
            other => panic!("expected ShaderSkins, got {other:?}"),
        }
        assert!(compat.label().contains("unity_SkinBoneMatrices"));
        // Bind channels identify the blend inputs even without names, and a
        // runtime-sized storage array (reflected as length 1) fits any mesh.
        let unnamed = |location: u32, scalar: ScalarKind| VertexInputInfo {
            location,
            name: None,
            scalar,
            components: 4,
        };
        let compat = classify_skinning(
            &[
                unnamed(0, ScalarKind::Float),
                unnamed(2, ScalarKind::Float),
                unnamed(3, ScalarKind::Uint),
            ],
            &[(0, 0), (12, 2), (13, 3)],
            &[palette_binding(BindingKind::StorageBuffer, 4, 0)],
        );
        match &compat {
            SkinningCompat::ShaderSkins(palette) => {
                assert!(palette.storage);
                assert_eq!(palette.array_len, None);
                assert!(palette.fits(10_000));
            }
            other => panic!("expected ShaderSkins, got {other:?}"),
        }
        // A fixed length-1 storage palette is not a runtime array.
        match classify_skinning(
            &[weights.clone(), indices.clone()],
            &[],
            &[palette_binding(BindingKind::StorageBuffer, 4, 1)],
        ) {
            SkinningCompat::ShaderSkins(palette) => {
                assert_eq!(palette.array_len, Some(1));
                assert!(!palette.fits(2));
            }
            other => panic!("expected ShaderSkins, got {other:?}"),
        }
        // mat4x3 palettes are writable too.
        assert!(matches!(
            classify_skinning(
                &[weights.clone(), indices.clone()],
                &[],
                &[palette_binding(BindingKind::UniformBuffer, 3, 32)],
            ),
            SkinningCompat::ShaderSkins(_)
        ));
        // Blend inputs without a palette: guessing either way is wrong.
        match classify_skinning(&[pos.clone(), weights.clone(), indices.clone()], &[], &[]) {
            SkinningCompat::Unsupported(reason) => {
                assert!(reason.contains("no recognised bone palette"), "{reason}")
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
        // A palette without blend inputs is just as unguessable.
        match classify_skinning(
            std::slice::from_ref(&pos),
            &[],
            &[palette_binding(BindingKind::UniformBuffer, 4, 64)],
        ) {
            SkinningCompat::Unsupported(reason) => {
                assert!(reason.contains("no blend weight/index"), "{reason}")
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
        // Half a skinning input set, and a vec4-array "palette" layout.
        assert!(matches!(
            classify_skinning(std::slice::from_ref(&weights), &[], &[]),
            SkinningCompat::Unsupported(_)
        ));
        let mut vec4_palette = palette_binding(BindingKind::UniformBuffer, 1, 192);
        vec4_palette.members[0].array_stride = 16;
        match classify_skinning(&[weights, indices], &[], &[vec4_palette]) {
            SkinningCompat::Unsupported(reason) => {
                assert!(reason.contains("unsupported layout"), "{reason}")
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
        // A standalone palette block classifies by role.
        let mut standalone = palette_binding(BindingKind::StorageBuffer, 4, 0);
        standalone.name = Some("unity_SkinBoneMatrices".into());
        assert_eq!(
            classify_binding(&standalone),
            UnityBindingRole::BonePalette("unity_SkinBoneMatrices".into())
        );
    }

    #[test]
    fn compat_roles_classify_unity_bindings() {
        let binding = |name: &str, kind: BindingKind, members: &[&str]| BindingInfo {
            group: 0,
            binding: 0,
            name: Some(name.to_owned()),
            kind,
            members: members
                .iter()
                .enumerate()
                .map(|(i, m)| MemberInfo {
                    name: Some(m.to_string()),
                    offset: (i * 16) as u32,
                    size: 16,
                    scalar: ScalarKind::Float,
                    components: 4,
                    columns: 1,
                    array_len: 1,
                    array_stride: 0,
                })
                .collect(),
            size: 0,
            texture: None,
            sampler_comparison: false,
            visibility: 3,
        };
        assert_eq!(
            classify_binding(&binding("UnityPerDraw", BindingKind::UniformBuffer, &[])),
            UnityBindingRole::PerDrawUniforms
        );
        assert_eq!(
            classify_binding(&binding(
                "UnityPerMaterial",
                BindingKind::UniformBuffer,
                &["_Color"]
            )),
            UnityBindingRole::PerMaterialUniforms
        );
        assert_eq!(
            classify_binding(&binding(
                "",
                BindingKind::UniformBuffer,
                &["unity_MatrixVP", "_WorldSpaceCameraPos"]
            )),
            UnityBindingRole::GlobalUniforms
        );
        assert_eq!(
            classify_binding(&binding("_MainTex", BindingKind::SampledTexture, &[])),
            UnityBindingRole::MaterialTexture("_MainTex".into())
        );
        assert_eq!(
            classify_binding(&binding("sampler_MainTex", BindingKind::Sampler, &[])),
            UnityBindingRole::MaterialSampler("_MainTex".into())
        );
        assert_eq!(
            classify_binding(&binding(
                "_CameraDepthTexture",
                BindingKind::SampledTexture,
                &[]
            )),
            UnityBindingRole::BuiltinTexture("_CameraDepthTexture".into())
        );
        assert!(is_unity_builtin_uniform("unity_ObjectToWorld"));
        assert!(!is_unity_builtin_uniform("_Color"));
    }

    #[cfg(not(feature = "real-shaders"))]
    #[test]
    fn conversion_without_the_feature_reports_it() {
        assert_eq!(
            convert_spirv_to_wgsl(&[]),
            Err(RealShaderError::FeatureDisabled)
        );
    }
}

/// PoC: a hand-assembled SPIR-V module shaped like a Unity Vulkan program (per-material
/// uniform block, `_MainTex` + `sampler_MainTex`, vertex + fragment entry points in one
/// module) converted to WGSL and drawn with wgpu. This is the Phase 4 real-shader proof:
/// extraction hands over exactly these bytes, and everything after them is this module.
#[cfg(all(test, feature = "real-shaders"))]
mod poc_tests {
    use super::*;

    // SPIR-V opcodes used by the fixture.
    const OP_NAME: u32 = 5;
    const OP_MEMBER_NAME: u32 = 6;
    const OP_MEMORY_MODEL: u32 = 14;
    const OP_ENTRY_POINT: u32 = 15;
    const OP_EXECUTION_MODE: u32 = 16;
    const OP_CAPABILITY: u32 = 17;
    const OP_TYPE_VOID: u32 = 19;
    const OP_TYPE_INT: u32 = 21;
    const OP_TYPE_FLOAT: u32 = 22;
    const OP_TYPE_VECTOR: u32 = 23;
    const OP_TYPE_IMAGE: u32 = 25;
    const OP_TYPE_SAMPLER: u32 = 26;
    const OP_TYPE_SAMPLED_IMAGE: u32 = 27;
    const OP_TYPE_STRUCT: u32 = 30;
    const OP_TYPE_POINTER: u32 = 32;
    const OP_TYPE_FUNCTION: u32 = 33;
    const OP_CONSTANT: u32 = 43;
    const OP_CONSTANT_COMPOSITE: u32 = 44;
    const OP_FUNCTION: u32 = 54;
    const OP_FUNCTION_END: u32 = 56;
    const OP_VARIABLE: u32 = 59;
    const OP_LOAD: u32 = 61;
    const OP_STORE: u32 = 62;
    const OP_ACCESS_CHAIN: u32 = 65;
    const OP_DECORATE: u32 = 71;
    const OP_MEMBER_DECORATE: u32 = 72;
    const OP_COMPOSITE_CONSTRUCT: u32 = 80;
    const OP_COMPOSITE_EXTRACT: u32 = 81;
    const OP_SAMPLED_IMAGE: u32 = 86;
    const OP_IMAGE_SAMPLE_IMPLICIT_LOD: u32 = 87;
    const OP_FMUL: u32 = 133;
    const OP_LABEL: u32 = 248;
    const OP_RETURN: u32 = 253;

    struct Asm {
        words: Vec<u32>,
    }

    impl Asm {
        fn new() -> Asm {
            // Header: magic, version 1.0, generator, bound (patched), schema.
            Asm {
                words: vec![0x0723_0203, 0x0001_0000, 0, 0, 0],
            }
        }
        fn inst(&mut self, op: u32, operands: &[u32]) {
            self.words.push((((operands.len() + 1) as u32) << 16) | op);
            self.words.extend_from_slice(operands);
        }
        fn inst_str(&mut self, op: u32, before: &[u32], text: &str, after: &[u32]) {
            let mut bytes = text.as_bytes().to_vec();
            bytes.push(0);
            while !bytes.len().is_multiple_of(4) {
                bytes.push(0);
            }
            let string_words: Vec<u32> = bytes
                .chunks(4)
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            let mut operands = before.to_vec();
            operands.extend_from_slice(&string_words);
            operands.extend_from_slice(after);
            self.inst(op, &operands);
        }
        fn finish(mut self, bound: u32) -> Vec<u8> {
            self.words[3] = bound;
            self.words.iter().flat_map(|w| w.to_le_bytes()).collect()
        }
    }

    /// `out = texture(_MainTex, vec2(0.5)) * UnityPerMaterial._Color`, with the vertex
    /// stage passing a `vec2` attribute through to `gl_Position`.
    fn fixture_spirv() -> Vec<u8> {
        // Types and constants.
        let (void, int, float, vec2, vec4) = (1, 2, 3, 4, 5);
        let (material_struct, ptr_uniform_struct, ptr_out_vec4, ptr_in_vec2, ptr_uniform_vec4) =
            (6, 7, 8, 9, 10);
        let (image, sampler, sampled_image, ptr_uc_image, ptr_uc_sampler, fn_type) =
            (11, 12, 13, 14, 15, 16);
        let (const_int0, const_0, const_1, const_half, const_uv) = (17, 18, 19, 20, 21);
        // Variables.
        let (in_pos, gl_position, out_color, ubo, tex, samp) = (22, 23, 24, 25, 26, 27);
        // Functions and temporaries.
        let (main_fn, frag_fn) = (28, 29);

        let mut a = Asm::new();
        a.inst(OP_CAPABILITY, &[1]); // Shader
        a.inst(OP_MEMORY_MODEL, &[0, 1]); // Logical, GLSL450
        a.inst_str(
            OP_ENTRY_POINT,
            &[0, main_fn],
            "main",
            &[in_pos, gl_position],
        );
        a.inst_str(OP_ENTRY_POINT, &[4, frag_fn], "frag", &[out_color]);
        a.inst(OP_EXECUTION_MODE, &[frag_fn, 7]); // OriginUpperLeft
        a.inst_str(OP_NAME, &[material_struct], "UnityPerMaterial", &[]);
        a.inst_str(OP_MEMBER_NAME, &[material_struct, 0], "_Color", &[]);
        a.inst_str(OP_NAME, &[ubo], "UnityPerMaterial", &[]);
        a.inst_str(OP_NAME, &[tex], "_MainTex", &[]);
        a.inst_str(OP_NAME, &[samp], "sampler_MainTex", &[]);
        // Decorations: Location=30, BuiltIn=11 (Position=0), DescriptorSet=34,
        // Binding=33, Block=2, Offset=35.
        a.inst(OP_DECORATE, &[in_pos, 30, 0]);
        a.inst(OP_DECORATE, &[gl_position, 11, 0]);
        a.inst(OP_DECORATE, &[out_color, 30, 0]);
        a.inst(OP_DECORATE, &[material_struct, 2]);
        a.inst(OP_MEMBER_DECORATE, &[material_struct, 0, 35, 0]);
        for (var, binding) in [(ubo, 0), (tex, 1), (samp, 2)] {
            a.inst(OP_DECORATE, &[var, 34, 0]);
            a.inst(OP_DECORATE, &[var, 33, binding]);
        }
        // Types. Storage classes: UniformConstant=0, Input=1, Uniform=2, Output=3.
        a.inst(OP_TYPE_VOID, &[void]);
        a.inst(OP_TYPE_INT, &[int, 32, 1]);
        a.inst(OP_TYPE_FLOAT, &[float, 32]);
        a.inst(OP_TYPE_VECTOR, &[vec2, float, 2]);
        a.inst(OP_TYPE_VECTOR, &[vec4, float, 4]);
        a.inst(OP_TYPE_STRUCT, &[material_struct, vec4]);
        a.inst(OP_TYPE_POINTER, &[ptr_uniform_struct, 2, material_struct]);
        a.inst(OP_TYPE_POINTER, &[ptr_out_vec4, 3, vec4]);
        a.inst(OP_TYPE_POINTER, &[ptr_in_vec2, 1, vec2]);
        a.inst(OP_TYPE_POINTER, &[ptr_uniform_vec4, 2, vec4]);
        // Image: sampled float, Dim 2D=1, no depth/array/MS, Sampled=1, format Unknown=0.
        a.inst(OP_TYPE_IMAGE, &[image, float, 1, 0, 0, 0, 1, 0]);
        a.inst(OP_TYPE_SAMPLER, &[sampler]);
        a.inst(OP_TYPE_SAMPLED_IMAGE, &[sampled_image, image]);
        a.inst(OP_TYPE_POINTER, &[ptr_uc_image, 0, image]);
        a.inst(OP_TYPE_POINTER, &[ptr_uc_sampler, 0, sampler]);
        a.inst(OP_TYPE_FUNCTION, &[fn_type, void]);
        a.inst(OP_CONSTANT, &[int, const_int0, 0]);
        a.inst(OP_CONSTANT, &[float, const_0, 0f32.to_bits()]);
        a.inst(OP_CONSTANT, &[float, const_1, 1f32.to_bits()]);
        a.inst(OP_CONSTANT, &[float, const_half, 0.5f32.to_bits()]);
        a.inst(
            OP_CONSTANT_COMPOSITE,
            &[vec2, const_uv, const_half, const_half],
        );
        a.inst(OP_VARIABLE, &[ptr_in_vec2, in_pos, 1]);
        a.inst(OP_VARIABLE, &[ptr_out_vec4, gl_position, 3]);
        a.inst(OP_VARIABLE, &[ptr_out_vec4, out_color, 3]);
        a.inst(OP_VARIABLE, &[ptr_uniform_struct, ubo, 2]);
        a.inst(OP_VARIABLE, &[ptr_uc_image, tex, 0]);
        a.inst(OP_VARIABLE, &[ptr_uc_sampler, samp, 0]);

        // Vertex: gl_Position = vec4(in_pos, 0, 1).
        a.inst(OP_FUNCTION, &[void, main_fn, 0, fn_type]);
        a.inst(OP_LABEL, &[30]);
        a.inst(OP_LOAD, &[vec2, 31, in_pos]);
        a.inst(OP_COMPOSITE_EXTRACT, &[float, 32, 31, 0]);
        a.inst(OP_COMPOSITE_EXTRACT, &[float, 33, 31, 1]);
        a.inst(
            OP_COMPOSITE_CONSTRUCT,
            &[vec4, 34, 32, 33, const_0, const_1],
        );
        a.inst(OP_STORE, &[gl_position, 34]);
        a.inst(OP_RETURN, &[]);
        a.inst(OP_FUNCTION_END, &[]);

        // Fragment: out = texture(_MainTex, 0.5) * _Color.
        a.inst(OP_FUNCTION, &[void, frag_fn, 0, fn_type]);
        a.inst(OP_LABEL, &[35]);
        a.inst(OP_ACCESS_CHAIN, &[ptr_uniform_vec4, 36, ubo, const_int0]);
        a.inst(OP_LOAD, &[vec4, 37, 36]);
        a.inst(OP_LOAD, &[image, 38, tex]);
        a.inst(OP_LOAD, &[sampler, 39, samp]);
        a.inst(OP_SAMPLED_IMAGE, &[sampled_image, 40, 38, 39]);
        a.inst(OP_IMAGE_SAMPLE_IMPLICIT_LOD, &[vec4, 41, 40, const_uv]);
        a.inst(OP_FMUL, &[vec4, 42, 41, 37]);
        a.inst(OP_STORE, &[out_color, 42]);
        a.inst(OP_RETURN, &[]);
        a.inst(OP_FUNCTION_END, &[]);
        a.finish(64)
    }

    #[test]
    fn converts_the_fixture_to_wgsl_with_reflection() {
        let converted = convert_spirv_to_wgsl(&fixture_spirv()).expect("convert");
        assert!(converted.is_drawable(), "{:?}", converted.entry_points);
        assert_eq!(converted.entry_point("vertex").unwrap().name, "main");
        assert_eq!(converted.entry_point("fragment").unwrap().name, "frag");
        assert_eq!(converted.bindings.len(), 3, "{:?}", converted.bindings);
        let roles: Vec<UnityBindingRole> = compat_bindings(&converted)
            .into_iter()
            .map(|c| c.role)
            .collect();
        assert_eq!(
            roles,
            vec![
                UnityBindingRole::PerMaterialUniforms,
                UnityBindingRole::MaterialTexture("_MainTex".into()),
                UnityBindingRole::MaterialSampler("_MainTex".into()),
            ]
        );
        assert_eq!(
            converted.bindings[0].members[0].name.as_deref(),
            Some("_Color")
        );
        assert!(converted.wgsl.contains("fn main"), "{}", converted.wgsl);
        assert!(converted.wgsl.contains("fn frag"), "{}", converted.wgsl);

        // Garbage is a conversion error to fall back from, not a panic.
        assert!(matches!(
            convert_spirv_to_wgsl(b"not spirv at all"),
            Err(RealShaderError::Parse(_))
        ));
    }

    #[test]
    fn converted_wgsl_draws_with_wgpu() {
        let converted = convert_spirv_to_wgsl(&fixture_spirv()).expect("convert");
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let Ok(adapter) =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: false,
                ..Default::default()
            }))
        else {
            // No GPU on this machine: conversion is already proven above.
            return;
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("real-shaders-poc"),
            required_features: wgpu::Features::empty(),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .expect("device");
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("converted-unity-program"),
            source: wgpu::ShaderSource::Wgsl(converted.wgsl.clone().into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("real-shaders-poc"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 8,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x2,
                        offset: 0,
                        shader_location: 0,
                    }],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("frag"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // _Color = (1, 0.5, 0.25, 1); _MainTex = green. Product: (0, 0.5, 0, 1).
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("UnityPerMaterial"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let color: [f32; 4] = [1.0, 0.5, 0.25, 1.0];
        queue.write_buffer(&uniform, 0, bytemuck::cast_slice(&color));
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("_MainTex"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[0, 255, 0, 255],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let view = texture.create_view(&Default::default());
        let sampler = device.create_sampler(&Default::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("real-shaders-poc"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let vertices: [f32; 6] = [-1.0, -1.0, 3.0, -1.0, -1.0, 3.0];
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("triangle"),
            size: 24,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(&vertices));

        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("poc-target"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let target_view = target.create_view(&Default::default());
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("poc-readback"),
            size: 256 * 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("real-shaders-poc"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.set_vertex_buffer(0, vertex_buffer.slice(..));
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(4),
                },
            },
            wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
        let data = slice.get_mapped_range().expect("mapped range");
        // Centre pixel (1, 1): row stride 256, 4 bytes per pixel.
        let pixel = &data[256 + 4..256 + 8];
        assert!(pixel[0] < 10, "red channel: {pixel:?}");
        assert!(pixel[1] > 100, "green channel: {pixel:?}");
        assert!(pixel[2] < 10, "blue channel: {pixel:?}");
        assert_eq!(pixel[3], 255, "alpha: {pixel:?}");
    }
}
