//! The renderer half of the real-shader path: pipelines, bind groups and uniform
//! filling for converted Unity programs (see [`crate::real_shaders`] for the
//! conversion and route decision).
//!
//! A material whose loader resolved a SPIR-V program ([`Material::program`]) is
//! converted at upload; when conversion, binding reflection, vertex-input
//! mapping and a probe pipeline all succeed, the material keeps a
//! [`RealMaterial`] and draws through it whenever the real path is active
//! (feature compiled in, [`Renderer::set_real_shaders_enabled`] on, quality
//! tier above Low, no explicit reproduction shader-mode override). Every other
//! case — no SPIR-V in the bundle (DXBC-only), a conversion error, an
//! unsupported binding or vertex channel, a pipeline wgpu rejects — keeps the
//! material on the reproduction path, with the reason in its route label
//! ([`Renderer::material_route_labels`]).
//!
//! Skinned meshes follow [`crate::real_shaders::classify_skinning`]: a
//! program with no blend inputs or palette (Unity's normal shape — the
//! engine skins before the draw) is fed the CPU-skinned vertex stream the
//! renderer keeps for it, in either [`SkinningMode`]; a program that
//! declares blend weight/index inputs and a recognised bone palette is fed
//! bind-pose vertices, the skin attributes and the mesh's palette, and
//! skins in its own vertex shader. Neither path skins twice, and a shape
//! in between falls back with the reason in the route label. Static meshes
//! drawn by a shader-skinning program get unit weights and an identity
//! palette, so the same program draws them unmoved.
//!
//! Uniform blocks are filled by member name, whatever block they sit in:
//! Unity built-ins from frame/draw state (matrices, camera, key and extra
//! lights, fog, ambient, SH, time), material properties from the loader's
//! property sheet (saved values plus shader defaults, `<name>_ST` from the
//! texture environment), and zeros for anything unrecognised. Every uniform
//! binding is a dynamic-offset buffer with one slot per draw, so per-draw,
//! per-material and global blocks share one mechanism.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;

use unity_render_core::camera::View;
use unity_render_core::math::{self, Mat4};
use unity_render_core::model::{
    BlendFactor, BlendOp, CullMode, DepthCompare, Material, MaterialProperty,
    MaterialPropertyValue, PassRenderState, RenderLayer,
};

use crate::real_shaders::{
    classify_binding, classify_skinning, convert_spirv_to_wgsl, decide_route,
    merge_stage_conversions, BindingInfo, BindingKind, BonePalette, ConvertedShader, RouteDecision,
    SampleKind, ScalarKind, ShaderRoute, SkinningCompat, TextureDimension, UnityBindingRole,
    VertexInputInfo, CHANNEL_BLEND_INDICES, CHANNEL_BLEND_WEIGHT,
};
use crate::renderer::{
    flat_cube_view, world_globals_for, FrameStats, GpuScene, InstanceRecord, Renderer,
    DEPTH_FORMAT, OFFSCREEN_FORMAT,
};
use crate::shaders::QualityTier;

/// One material's converted program, ready to draw.
pub(crate) struct RealMaterial {
    vertex_module: wgpu::ShaderModule,
    fragment_module: wgpu::ShaderModule,
    vertex_entry: String,
    fragment_entry: String,
    pipeline_layout: wgpu::PipelineLayout,
    /// Bind-group layouts in group order (empty layouts fill the gaps).
    layouts: Vec<wgpu::BindGroupLayout>,
    /// Bindings per group, in group order.
    groups: Vec<Vec<RealBinding>>,
    /// Vertex attributes for buffer 0 (interleaved stream), buffer 1 (uv2),
    /// buffer 2 (blend indices) and buffer 3 (blend weights). The skin
    /// buffers are only declared (and bound) for a shader-skinning program.
    vertex_attrs: [Vec<wgpu::VertexAttribute>; 4],
    uses_uv2: bool,
    /// How this program skins (see [`classify_skinning`]); never
    /// `Unsupported` here — that material fell back at assembly.
    skin: SkinningCompat,
    /// Whether the blend-index input reads floats (some programs declare
    /// `BLENDINDICES` as `float4`), so skinned draws need the float copy of
    /// the index stream instead of the `u32` one.
    indices_float: bool,
    /// Identity palette a static draw feeds a shader-skinning program,
    /// sized to the palette capacity (empty for a pre-skinned program).
    identity_palette: Vec<[f32; 16]>,
    state: PassRenderState,
    /// Property sheet and fallbacks uniform filling reads.
    source: UniformSource,
    /// Pipelines by `(target format, mirrored)`; `None` is a remembered
    /// failure, so a rejected pipeline is not retried every frame.
    pipelines: RefCell<HashMap<(wgpu::TextureFormat, bool), Option<wgpu::RenderPipeline>>>,
    /// Dynamic uniform buffers and bind groups, rebuilt when capacity grows.
    dynamic: RefCell<RealDynamic>,
}

/// What uniform filling reads from a material: the loader's property sheet,
/// texture sizes for `<name>_TexelSize`, and reproduction-model fallbacks
/// for properties the sheet does not carry.
#[derive(Default)]
struct UniformSource {
    properties: Vec<MaterialProperty>,
    texture_sizes: HashMap<String, (u32, u32)>,
    color: [f32; 4],
    cutoff: f32,
    metallic: f32,
    smoothness: f32,
    emission_color: [f32; 4],
}

impl RealMaterial {
    /// How this program skins, for the upload side deciding which vertex
    /// streams a mesh using this material needs.
    pub(crate) fn skin_compat(&self) -> &SkinningCompat {
        &self.skin
    }

    /// Whether blend indices must be supplied as floats.
    pub(crate) fn indices_float(&self) -> bool {
        self.indices_float
    }

    fn palette(&self) -> Option<&BonePalette> {
        match &self.skin {
            SkinningCompat::ShaderSkins(palette) => Some(palette),
            _ => None,
        }
    }
}

/// Bones a runtime-sized storage palette is given room for per draw slot.
/// Unity avatars and worlds stay well under this; a mesh over it falls back
/// to reproduction for that draw rather than reading a truncated palette.
pub(crate) const RUNTIME_PALETTE_BONES: usize = 256;

enum RealBinding {
    /// A uniform block, or the storage block holding a bone palette. One
    /// dynamic-offset slot per draw either way.
    Uniform {
        binding: u32,
        info: BindingInfo,
        /// Dynamic-offset stride between draw slots.
        stride: u64,
        /// Bytes bound per slot (the block size, grown for a runtime-sized
        /// palette).
        slot_size: u64,
        storage: bool,
    },
    Texture {
        binding: u32,
        view: wgpu::TextureView,
    },
    Sampler {
        binding: u32,
    },
}

impl RealBinding {
    fn binding(&self) -> u32 {
        match self {
            RealBinding::Uniform { binding, .. }
            | RealBinding::Texture { binding, .. }
            | RealBinding::Sampler { binding } => *binding,
        }
    }
}

#[derive(Default)]
struct RealDynamic {
    capacity: usize,
    /// One buffer per uniform binding, keyed by `(group, binding)`.
    buffers: HashMap<(u32, u32), wgpu::Buffer>,
    /// Bind groups in group order.
    bind_groups: Vec<wgpu::BindGroup>,
}

/// Where a real-path draw's vertices come from.
#[derive(Clone, Copy)]
enum RealSource {
    /// A static geometry (index into `GpuScene::geometries`).
    Static(usize),
    /// A skinned mesh (index into `GpuScene::skinned_meshes`).
    Skinned(usize),
}

/// One real-path draw prepared for a frame.
pub(crate) struct RealDraw {
    material: usize,
    source: RealSource,
    range: Range<u32>,
    slot: u32,
    transparent: bool,
}

/// The real-path draws of one layer pass, plus what they cover (covered
/// submeshes skip the reproduction draw): static coverage is per material,
/// skinned coverage per (mesh, material), because one mesh can exceed a
/// palette capacity another fits.
#[derive(Default)]
pub(crate) struct RealFrame {
    draws: Vec<RealDraw>,
    materials: Vec<bool>,
    skinned: Vec<Vec<bool>>,
}

impl RealFrame {
    pub(crate) fn covers(&self, material: usize) -> bool {
        self.materials.get(material).copied().unwrap_or(false)
    }

    pub(crate) fn covers_skinned(&self, mesh: usize, material: usize) -> bool {
        self.skinned
            .get(mesh)
            .and_then(|materials| materials.get(material))
            .copied()
            .unwrap_or(false)
    }
}

/// Frame state uniform filling reads.
struct FrameUniforms {
    view: View,
    width: u32,
    height: u32,
    time: f32,
    delta: f32,
    key_dir: [f32; 3],
    key_color: [f32; 3],
    key_enabled: bool,
    lights_pos: [[f32; 4]; 8],
    lights_color: [[f32; 4]; 8],
    lights_forward: [[f32; 4]; 8],
    light_count: usize,
    fog_color: [f32; 4],
    fog_params: [f32; 4],
    ambient: [[f32; 4]; 3],
}

/// Per-draw state uniform filling reads, from one instance record.
struct DrawUniforms {
    model: [f32; 16],
    lightmap_st: [f32; 4],
    sh: [[f32; 4]; 7],
    fade: f32,
}

impl DrawUniforms {
    fn from_record(record: &InstanceRecord) -> DrawUniforms {
        let mut model = [0.0; 16];
        model.copy_from_slice(&record[..16]);
        let mut lightmap_st = [0.0; 4];
        lightmap_st.copy_from_slice(&record[16..20]);
        let mut sh = [[0.0; 4]; 7];
        for (i, row) in sh.iter_mut().enumerate() {
            row.copy_from_slice(&record[20 + i * 4..24 + i * 4]);
        }
        DrawUniforms {
            model,
            lightmap_st,
            sh,
            fade: record[48],
        }
    }
}

impl Renderer {
    /// Whether the real-shader path may draw at all in this build and
    /// configuration: the feature is compiled in, the runtime switch is on,
    /// the tier is above Low (Low is the low-spec reproduction path), and no
    /// explicit reproduction shader-mode override is set.
    pub(crate) fn real_shaders_active(&self) -> bool {
        cfg!(feature = "real-shaders")
            && self.real_shaders_enabled.get()
            && self.quality.get() != QualityTier::Low
            && self.shader_override.get().is_none()
    }

    /// Build a material's real-path resources at upload, or decide it stays
    /// on the reproduction path (with the reason kept for the route label).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_real_material(
        &self,
        material: &Material,
        textures: &[wgpu::TextureView],
        texture_sizes: &[(u32, u32)],
        white_srgb: &wgpu::TextureView,
        white_linear: &wgpu::TextureView,
        flat_normal: &wgpu::TextureView,
    ) -> (Option<Box<RealMaterial>>, RouteDecision) {
        let family = material.family;
        let Some(program) = &material.program else {
            return (None, decide_route(family, true, None));
        };
        let converted =
            (|| -> Result<(ConvertedShader, ConvertedShader, ConvertedShader), String> {
                let vertex = convert_spirv_to_wgsl(&program.vertex_spirv)
                    .map_err(|e| format!("vertex conversion failed: {e}"))?;
                let fragment = convert_spirv_to_wgsl(&program.fragment_spirv)
                    .map_err(|e| format!("fragment conversion failed: {e}"))?;
                if vertex.entry_point("vertex").is_none() {
                    return Err("vertex program has no vertex entry point".to_owned());
                }
                if fragment.entry_point("fragment").is_none() {
                    return Err("fragment program has no fragment entry point".to_owned());
                }
                let merged = merge_stage_conversions(&vertex, &fragment)
                    .map_err(|e| format!("stage merge failed: {e}"))?;
                Ok((vertex, fragment, merged))
            })();
        let (vertex, fragment, merged) = match converted {
            Ok(parts) => parts,
            Err(reason) => {
                return (
                    None,
                    RouteDecision {
                        route: ShaderRoute::Reproduction,
                        family,
                        reason,
                    },
                );
            }
        };
        let mut decision = decide_route(family, true, Some(&Ok(merged.clone())));
        if decision.route != ShaderRoute::Real {
            return (None, decision);
        }
        match self.assemble_real_material(
            material,
            &vertex,
            &fragment,
            &merged,
            textures,
            texture_sizes,
            white_srgb,
            white_linear,
            flat_normal,
        ) {
            Ok(real) => {
                decision.reason = format!(
                    "converted SPIR-V ({} / {}); {}",
                    program.shader_name,
                    if program.pass_name.is_empty() {
                        "unnamed pass"
                    } else {
                        &program.pass_name
                    },
                    real.skin.label()
                );
                (Some(Box::new(real)), decision)
            }
            Err(reason) => (
                None,
                RouteDecision {
                    route: ShaderRoute::Reproduction,
                    family,
                    reason,
                },
            ),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble_real_material(
        &self,
        material: &Material,
        vertex: &ConvertedShader,
        fragment: &ConvertedShader,
        merged: &ConvertedShader,
        textures: &[wgpu::TextureView],
        texture_sizes: &[(u32, u32)],
        white_srgb: &wgpu::TextureView,
        white_linear: &wgpu::TextureView,
        flat_normal: &wgpu::TextureView,
    ) -> Result<RealMaterial, String> {
        let program = material.program.as_ref().expect("checked by caller");
        let skin = classify_skinning(&merged.vertex_inputs, &program.channels, &merged.bindings);
        if let SkinningCompat::Unsupported(reason) = &skin {
            return Err(reason.clone());
        }
        let palette = match &skin {
            SkinningCompat::ShaderSkins(palette) => Some(palette.clone()),
            _ => None,
        };
        let max_groups = self.device.limits().max_bind_groups;
        let group_count = merged
            .bindings
            .iter()
            .map(|b| b.group + 1)
            .max()
            .unwrap_or(0);
        if group_count > max_groups {
            return Err(format!(
                "program uses {group_count} bind groups, device allows {max_groups}"
            ));
        }
        let limits = self.device.limits();
        let align = u64::from(limits.min_uniform_buffer_offset_alignment.max(16));
        let storage_align = u64::from(limits.min_storage_buffer_offset_alignment.max(16));
        let mut layouts = Vec::new();
        let mut groups: Vec<Vec<RealBinding>> = Vec::new();
        for group in 0..group_count {
            let mut entries = Vec::new();
            let mut bindings = Vec::new();
            for info in merged.bindings.iter().filter(|b| b.group == group) {
                let visibility = visibility_of(info.visibility);
                let role = classify_binding(info);
                match info.kind {
                    BindingKind::UniformBuffer | BindingKind::StorageBuffer => {
                        let storage = info.kind == BindingKind::StorageBuffer;
                        let is_palette = palette
                            .as_ref()
                            .is_some_and(|p| p.group == info.group && p.binding == info.binding);
                        if storage && !is_palette {
                            return Err(format!(
                                "unsupported storage binding {}.{} ({:?});                                  only a bone palette may be a storage block",
                                info.group, info.binding, info.name
                            ));
                        }
                        // Slot size: the reflected block, grown so a
                        // runtime-sized palette array has room for
                        // RUNTIME_PALETTE_BONES matrices.
                        let mut slot_size = u64::from(info.size);
                        if is_palette {
                            let p = palette.as_ref().expect("checked above");
                            let bones = p.array_len.map_or(RUNTIME_PALETTE_BONES as u64, u64::from);
                            slot_size = slot_size.max(
                                u64::from(p.member_offset) + bones * u64::from(p.array_stride),
                            );
                        }
                        if slot_size == 0 {
                            return Err(format!(
                                "uniform block {}.{} has no reflected size",
                                info.group, info.binding
                            ));
                        }
                        let max_binding = if storage {
                            limits.max_storage_buffer_binding_size
                        } else {
                            limits.max_uniform_buffer_binding_size
                        };
                        if slot_size > max_binding {
                            return Err(format!(
                                "block {}.{} needs {slot_size} bytes per draw,                                  device binding limit is {max_binding}",
                                info.group, info.binding
                            ));
                        }
                        entries.push(wgpu::BindGroupLayoutEntry {
                            binding: info.binding,
                            visibility,
                            ty: wgpu::BindingType::Buffer {
                                ty: if storage {
                                    wgpu::BufferBindingType::Storage { read_only: true }
                                } else {
                                    wgpu::BufferBindingType::Uniform
                                },
                                has_dynamic_offset: true,
                                min_binding_size: std::num::NonZeroU64::new(slot_size),
                            },
                            count: None,
                        });
                        bindings.push(RealBinding::Uniform {
                            binding: info.binding,
                            stride: align_up(
                                slot_size,
                                if storage { storage_align } else { align },
                            ),
                            slot_size,
                            storage,
                            info: info.clone(),
                        });
                    }
                    BindingKind::SampledTexture => {
                        let texture = info.texture.ok_or_else(|| {
                            format!(
                                "texture {}.{} has no reflected shape",
                                info.group, info.binding
                            )
                        })?;
                        if texture.sample != SampleKind::Float
                            || texture.arrayed
                            || texture.multisampled
                            || !matches!(
                                texture.dimension,
                                TextureDimension::D2 | TextureDimension::Cube
                            )
                        {
                            return Err(format!(
                                "unsupported texture {}.{} ({:?})",
                                info.group, info.binding, texture
                            ));
                        }
                        entries.push(wgpu::BindGroupLayoutEntry {
                            binding: info.binding,
                            visibility,
                            ty: wgpu::BindingType::Texture {
                                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                                view_dimension: match texture.dimension {
                                    TextureDimension::Cube => wgpu::TextureViewDimension::Cube,
                                    _ => wgpu::TextureViewDimension::D2,
                                },
                                multisampled: false,
                            },
                            count: None,
                        });
                        let view = self.real_texture_view(
                            &role,
                            texture.dimension,
                            material,
                            textures,
                            white_srgb,
                            white_linear,
                            flat_normal,
                        );
                        bindings.push(RealBinding::Texture {
                            binding: info.binding,
                            view,
                        });
                    }
                    BindingKind::Sampler => {
                        if info.sampler_comparison {
                            return Err(format!(
                                "comparison sampler {}.{} is not supported",
                                info.group, info.binding
                            ));
                        }
                        entries.push(wgpu::BindGroupLayoutEntry {
                            binding: info.binding,
                            visibility,
                            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                            count: None,
                        });
                        bindings.push(RealBinding::Sampler {
                            binding: info.binding,
                        });
                    }
                    other => {
                        return Err(format!(
                            "unsupported binding {}.{} ({other:?})",
                            info.group, info.binding
                        ));
                    }
                }
            }
            entries.sort_by_key(|e| e.binding);
            bindings.sort_by_key(|b| b.binding());
            layouts.push(
                self.device
                    .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                        label: Some("real-shader bind group layout"),
                        entries: &entries,
                    }),
            );
            groups.push(bindings);
        }
        let (vertex_attrs, uses_uv2, indices_float) =
            vertex_attributes(&merged.vertex_inputs, &program.channels)?;
        let vertex_module = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("real-shader vertex"),
                source: wgpu::ShaderSource::Wgsl(vertex.wgsl.clone().into()),
            });
        let fragment_module = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("real-shader fragment"),
                source: wgpu::ShaderSource::Wgsl(fragment.wgsl.clone().into()),
            });
        let layout_refs: Vec<Option<&wgpu::BindGroupLayout>> = layouts.iter().map(Some).collect();
        let pipeline_layout = self
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("real-shader pipeline layout"),
                bind_group_layouts: &layout_refs,
                immediate_size: 0,
            });
        let mut sizes = HashMap::new();
        for property in &material.properties {
            if let MaterialPropertyValue::Texture {
                index: Some(index), ..
            } = property.value
            {
                if let Some(size) = texture_sizes.get(index) {
                    sizes.insert(property.name.clone(), *size);
                }
            }
        }
        let real = RealMaterial {
            vertex_module,
            fragment_module,
            vertex_entry: vertex
                .entry_point("vertex")
                .map(|e| e.name.clone())
                .unwrap_or_else(|| "main".to_owned()),
            fragment_entry: fragment
                .entry_point("fragment")
                .map(|e| e.name.clone())
                .unwrap_or_else(|| "main".to_owned()),
            pipeline_layout,
            layouts,
            groups,
            vertex_attrs,
            uses_uv2,
            identity_palette: match &palette {
                Some(p) => vec![
                    [
                        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0,
                        1.0,
                    ];
                    p.array_len
                        .map_or(RUNTIME_PALETTE_BONES, |len| len as usize)
                ],
                None => Vec::new(),
            },
            skin,
            indices_float,
            state: program.state,
            source: UniformSource {
                properties: material.properties.clone(),
                texture_sizes: sizes,
                color: material.color,
                cutoff: material.cutoff,
                metallic: material.metallic,
                smoothness: material.smoothness,
                emission_color: material.emission_color,
            },
            pipelines: RefCell::new(HashMap::new()),
            dynamic: RefCell::new(RealDynamic::default()),
        };
        // Probe: a pipeline wgpu rejects (invalid WGSL, binding mismatch,
        // vertex format the shader cannot read) must fall back now, at
        // upload, not fail the frame that first draws it.
        self.ensure_real_dynamic(&real, 1);
        if self.real_pipeline(&real, OFFSCREEN_FORMAT, false).is_none() {
            return Err("wgpu rejected the converted pipeline".to_owned());
        }
        Ok(real)
    }

    /// The texture view a converted texture binding samples: the material
    /// property's texture, else the shader's declared default (`white`,
    /// `black`, `gray`, `bump`, `red`), else white. Built-in textures get a
    /// neutral dummy (white 2D, white cube).
    #[allow(clippy::too_many_arguments)]
    fn real_texture_view(
        &self,
        role: &UnityBindingRole,
        dimension: TextureDimension,
        material: &Material,
        textures: &[wgpu::TextureView],
        white_srgb: &wgpu::TextureView,
        white_linear: &wgpu::TextureView,
        flat_normal: &wgpu::TextureView,
    ) -> wgpu::TextureView {
        if dimension == TextureDimension::Cube {
            return flat_cube_view(&self.device, &self.queue, [255, 255, 255, 255]);
        }
        let name = match role {
            UnityBindingRole::MaterialTexture(name) => name.as_str(),
            _ => return white_srgb.clone(),
        };
        if let Some(MaterialPropertyValue::Texture {
            index,
            default_name,
            ..
        }) = material.property(name)
        {
            if let Some(view) = index.and_then(|i| textures.get(i)) {
                return view.clone();
            }
            return match default_name.to_ascii_lowercase().as_str() {
                "black" => self.flat_texture([0, 0, 0, 255], false),
                "gray" | "grey" => self.flat_texture([128, 128, 128, 255], false),
                "bump" => flat_normal.clone(),
                "red" => self.flat_texture([255, 0, 0, 255], false),
                _ => white_srgb.clone(),
            };
        }
        // No property sheet entry: the reproduction slots are the best guess.
        let slot = match name {
            "_MainTex" | "_BaseMap" => material.main_texture,
            "_BumpMap" | "_NormalMap" => material.normal_map,
            "_MetallicGlossMap" | "_MaskMap" | "_SpecGlossMap" => material.mask_map,
            "_EmissionMap" => material.emission_map,
            _ => None,
        };
        match slot.and_then(|i| textures.get(i)) {
            Some(view) => view.clone(),
            None => {
                if name.contains("Bump") || name.contains("Normal") {
                    flat_normal.clone()
                } else if name.contains("Mask") || name.contains("Metallic") {
                    white_linear.clone()
                } else {
                    white_srgb.clone()
                }
            }
        }
    }

    /// The material's pipeline for a target format, created (and probed) on
    /// first use. `None` when wgpu rejected it: the material falls back.
    fn real_pipeline(
        &self,
        real: &RealMaterial,
        format: wgpu::TextureFormat,
        mirrored: bool,
    ) -> Option<wgpu::RenderPipeline> {
        if let Some(cached) = real.pipelines.borrow().get(&(format, mirrored)) {
            return cached.clone();
        }
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut buffers: Vec<Option<wgpu::VertexBufferLayout>> = vec![
            Some(wgpu::VertexBufferLayout {
                array_stride: 44,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &real.vertex_attrs[0],
            }),
            Some(wgpu::VertexBufferLayout {
                array_stride: 8,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &real.vertex_attrs[1],
            }),
        ];
        if matches!(real.skin, SkinningCompat::ShaderSkins(_)) {
            // Blend indices and weights, one vec4 each per vertex.
            for attrs in [&real.vertex_attrs[2], &real.vertex_attrs[3]] {
                buffers.push(Some(wgpu::VertexBufferLayout {
                    array_stride: 16,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: attrs,
                }));
            }
        }
        let state = &real.state;
        let blend = state.blend.map(|blend| wgpu::BlendState {
            color: blend_component(blend),
            alpha: blend_component(state.blend_alpha.unwrap_or(blend)),
        });
        let depth_compare = match state.depth_test {
            Some(DepthCompare::Disabled) => wgpu::CompareFunction::Always,
            Some(compare) => compare_function(compare),
            None => wgpu::CompareFunction::LessEqual,
        };
        let depth_write = match state.depth_write {
            Some(write) => write,
            None => !state.blends(),
        };
        let cull_mode = match state.cull {
            Some(CullMode::Off) => None,
            Some(CullMode::Front) => Some(wgpu::Face::Front),
            Some(CullMode::Back) | None => Some(wgpu::Face::Back),
        };
        let bias = state
            .offset
            .map_or(wgpu::DepthBiasState::default(), |(factor, units)| {
                wgpu::DepthBiasState {
                    constant: units.round() as i32,
                    slope_scale: factor,
                    clamp: 0.0,
                }
            });
        let write_mask = state.color_mask.map_or(wgpu::ColorWrites::ALL, |mask| {
            wgpu::ColorWrites::from_bits_truncate(mask)
        });
        let targets = [Some(wgpu::ColorTargetState {
            format,
            blend,
            write_mask,
        })];
        let pipeline = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("real-shader pipeline"),
                layout: Some(&real.pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &real.vertex_module,
                    entry_point: Some(&real.vertex_entry),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &real.fragment_module,
                    entry_point: Some(&real.fragment_entry),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: if mirrored {
                        wgpu::FrontFace::Cw
                    } else {
                        wgpu::FrontFace::Ccw
                    },
                    cull_mode,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(depth_write),
                    depth_compare: Some(depth_compare),
                    stencil: wgpu::StencilState::default(),
                    bias,
                }),
                multisample: wgpu::MultisampleState {
                    alpha_to_coverage_enabled: state.alpha_to_mask.unwrap_or(false),
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            });
        let failed = pollster::block_on(scope.pop()).is_some();
        let pipeline = if failed { None } else { Some(pipeline) };
        real.pipelines
            .borrow_mut()
            .insert((format, mirrored), pipeline.clone());
        pipeline
    }

    /// Grow a material's dynamic uniform buffers (and rebuild its bind
    /// groups) to hold `capacity` draw slots.
    fn ensure_real_dynamic(&self, real: &RealMaterial, capacity: usize) {
        let mut dynamic = real.dynamic.borrow_mut();
        if dynamic.capacity >= capacity && !dynamic.bind_groups.is_empty() {
            return;
        }
        let capacity = capacity.max(dynamic.capacity).max(1);
        let mut buffers = HashMap::new();
        for (group, bindings) in real.groups.iter().enumerate() {
            for binding in bindings {
                if let RealBinding::Uniform {
                    binding: index,
                    stride,
                    storage,
                    ..
                } = binding
                {
                    buffers.insert(
                        (group as u32, *index),
                        self.device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("real-shader uniforms"),
                            size: stride * capacity as u64,
                            usage: (if *storage {
                                wgpu::BufferUsages::STORAGE
                            } else {
                                wgpu::BufferUsages::UNIFORM
                            }) | wgpu::BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        }),
                    );
                }
            }
        }
        let mut bind_groups = Vec::new();
        for (group, bindings) in real.groups.iter().enumerate() {
            let entries: Vec<wgpu::BindGroupEntry> = bindings
                .iter()
                .map(|binding| {
                    let resource = match binding {
                        RealBinding::Uniform {
                            binding: index,
                            slot_size,
                            ..
                        } => {
                            let buffer = &buffers[&(group as u32, *index)];
                            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer,
                                offset: 0,
                                size: std::num::NonZeroU64::new(*slot_size),
                            })
                        }
                        RealBinding::Texture { view, .. } => {
                            wgpu::BindingResource::TextureView(view)
                        }
                        RealBinding::Sampler { .. } => {
                            wgpu::BindingResource::Sampler(&self.sampler)
                        }
                    };
                    wgpu::BindGroupEntry {
                        binding: binding.binding(),
                        resource,
                    }
                })
                .collect();
            bind_groups.push(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("real-shader bind group"),
                layout: &real.layouts[group],
                entries: &entries,
            }));
        }
        dynamic.capacity = capacity;
        dynamic.buffers = buffers;
        dynamic.bind_groups = bind_groups;
    }

    /// Prepare this layer pass's real-path draws: collect the visible static
    /// instances and skinned submeshes whose material has a converted
    /// program, write their uniform slots (bone palettes included), and
    /// report what the real path covers (covered submeshes then skip the
    /// reproduction draw). A material whose pipeline for this format was
    /// rejected is not covered and falls back, as is a skinned mesh the
    /// program cannot feed (no CPU-skinned stream kept for it, or more
    /// bones than its palette holds).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_real_draws(
        &self,
        scene: &GpuScene,
        view: &View,
        layer: RenderLayer,
        format: wgpu::TextureFormat,
        mirrored: bool,
        width: u32,
        height: u32,
        batch_plans: &[[(u32, u32); 3]],
        skinned_plans: &[(usize, u32)],
    ) -> RealFrame {
        let mut frame = RealFrame {
            draws: Vec::new(),
            materials: vec![false; scene.materials.len()],
            skinned: vec![vec![false; scene.materials.len()]; scene.skinned_meshes.len()],
        };
        if !self.real_shaders_active() {
            return frame;
        }
        // Collect per material: (source, index range, instance record,
        // transparent). The instance records are the planning scratch, in
        // the same order the instanced reproduction draw reads them.
        type Candidate = (RealSource, Range<u32>, InstanceRecord, bool);
        let mut per_material: HashMap<usize, Vec<Candidate>> = HashMap::new();
        {
            let scratch = self.instance_scratch.borrow();
            for (batch_idx, batch) in scene.static_batches.iter().enumerate() {
                if batch.layer != layer {
                    continue;
                }
                let plan = batch_plans[batch_idx];
                if plan.iter().all(|&(_, count)| count == 0) {
                    continue;
                }
                let geo = &scene.geometries[batch.geo_idx];
                for sub in &batch.submeshes {
                    let Some(real) = &scene.materials[sub.material].real else {
                        continue;
                    };
                    if matches!(real.skin, SkinningCompat::ShaderSkins(_))
                        && geo.skin_dummy.is_none()
                    {
                        continue;
                    }
                    let lod_ranges = &geo.submesh_lods[sub.submesh_index];
                    for (lod, &(first, count)) in plan.iter().enumerate() {
                        if count == 0 {
                            continue;
                        }
                        let range = lod_ranges[lod.min(lod_ranges.len() - 1)].clone();
                        for i in 0..count {
                            let record = scratch[(first + i) as usize];
                            per_material.entry(sub.material).or_default().push((
                                RealSource::Static(batch.geo_idx),
                                range.clone(),
                                record,
                                sub.transparent,
                            ));
                        }
                    }
                }
            }
            for &(mesh_idx, first) in skinned_plans {
                let mesh = &scene.skinned_meshes[mesh_idx];
                let record = scratch[first as usize];
                for sub in &mesh.submeshes {
                    let Some(real) = &scene.materials[sub.material].real else {
                        continue;
                    };
                    // The mesh must carry the stream this program reads,
                    // and fit its palette; otherwise this submesh stays on
                    // the reproduction path (the route label carries the
                    // palette capacity it exceeded).
                    let feedable = match &real.skin {
                        SkinningCompat::PreSkinned => mesh.real_skinned_vertex.is_some(),
                        SkinningCompat::ShaderSkins(palette) => {
                            mesh.real_bind_vertex.is_some()
                                && mesh.real_skin_weights.is_some()
                                && (!real.indices_float || mesh.real_indices_f32.is_some())
                                && palette.fits(mesh.bones_data.len())
                                && mesh.bones_data.len() <= RUNTIME_PALETTE_BONES
                        }
                        SkinningCompat::Unsupported(_) => false,
                    };
                    if !feedable {
                        continue;
                    }
                    per_material.entry(sub.material).or_default().push((
                        RealSource::Skinned(mesh_idx),
                        sub.index_start..sub.index_start + sub.index_count,
                        record,
                        sub.transparent,
                    ));
                }
            }
        }
        if per_material.is_empty() {
            return frame;
        }
        let world = world_globals_for(scene, self.quality.get().max_lights());
        let frame_uniforms = FrameUniforms {
            view: *view,
            width,
            height,
            time: self.frame_time.get(),
            delta: self.frame_delta.get(),
            key_dir: scene.key_light.dir,
            key_color: scene.key_light.color,
            key_enabled: scene.key_light.enabled,
            lights_pos: world.lights_pos,
            lights_color: world.lights_color,
            lights_forward: world.lights_forward,
            light_count: world.count_and_flags[0] as usize,
            fog_color: world.fog_color,
            fog_params: world.fog_params,
            ambient: scene.ambient,
        };
        for (material_idx, draws) in per_material {
            let Some(real) = &scene.materials[material_idx].real else {
                continue;
            };
            if self.real_pipeline(real, format, mirrored).is_none() {
                continue;
            }
            self.ensure_real_dynamic(real, draws.len());
            // Fill and write every uniform binding's slots in one write each.
            for (group, bindings) in real.groups.iter().enumerate() {
                for binding in bindings {
                    let RealBinding::Uniform {
                        binding: index,
                        info,
                        stride,
                        slot_size,
                        ..
                    } = binding
                    else {
                        continue;
                    };
                    let mut bytes = vec![0u8; (*stride as usize) * draws.len()];
                    for (slot, (source, _, record, _)) in draws.iter().enumerate() {
                        let draw = DrawUniforms::from_record(record);
                        let start = slot * *stride as usize;
                        // The palette this draw feeds the program: the
                        // mesh's own for a skinned draw, identity for a
                        // static draw of a shader-skinning program.
                        let mesh_palette;
                        let palette: Option<(&BonePalette, &[[f32; 16]])> =
                            match (real.palette(), source) {
                                (Some(palette), RealSource::Skinned(mesh_idx)) => {
                                    mesh_palette = scene.skinned_meshes[*mesh_idx].palette.borrow();
                                    Some((palette, &mesh_palette))
                                }
                                (Some(palette), RealSource::Static(_)) => {
                                    Some((palette, &real.identity_palette))
                                }
                                (None, _) => None,
                            };
                        fill_block(
                            info,
                            &real.source,
                            &frame_uniforms,
                            &draw,
                            palette,
                            &mut bytes[start..start + *slot_size as usize],
                        );
                    }
                    let dynamic = real.dynamic.borrow();
                    if let Some(buffer) = dynamic.buffers.get(&(group as u32, *index)) {
                        self.queue.write_buffer(buffer, 0, &bytes);
                    }
                }
            }
            for (slot, (source, range, _, transparent)) in draws.into_iter().enumerate() {
                match source {
                    RealSource::Static(_) => frame.materials[material_idx] = true,
                    RealSource::Skinned(mesh_idx) => {
                        frame.skinned[mesh_idx][material_idx] = true;
                    }
                }
                frame.draws.push(RealDraw {
                    material: material_idx,
                    source,
                    range,
                    slot: slot as u32,
                    transparent,
                });
            }
        }
        frame
    }

    /// Issue one blend phase's real-path draws, then restore the reproduction
    /// pass's globals/shadow groups the following sections rely on.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_real(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        scene: &GpuScene,
        frame: &RealFrame,
        blend: bool,
        format: wgpu::TextureFormat,
        mirrored: bool,
        stats: &mut FrameStats,
    ) {
        let mut drew = false;
        for draw in frame.draws.iter().filter(|d| d.transparent == blend) {
            let Some(real) = &scene.materials[draw.material].real else {
                continue;
            };
            let Some(pipeline) = self.real_pipeline(real, format, mirrored) else {
                continue;
            };
            pass.set_pipeline(&pipeline);
            let dynamic = real.dynamic.borrow();
            for (group, bind_group) in dynamic.bind_groups.iter().enumerate() {
                // Dynamic offsets in binding order (the layout entries were
                // sorted by binding when the material was assembled).
                let offsets: Vec<u32> = real.groups[group]
                    .iter()
                    .filter_map(|binding| match binding {
                        RealBinding::Uniform { stride, .. } => {
                            Some((draw.slot as u64 * stride) as u32)
                        }
                        _ => None,
                    })
                    .collect();
                pass.set_bind_group(group as u32, bind_group, &offsets);
            }
            // Vertex streams by source and skinning shape: a pre-skinned
            // program reads the CPU-skinned stream, a shader-skinning
            // program the bind pose plus blend indices/weights (unit
            // weights on a static mesh, whose palette slot is identity).
            let (vertex, uv2, index, skin_buffers) = match draw.source {
                RealSource::Static(geo_idx) => {
                    let geo = &scene.geometries[geo_idx];
                    let skin = geo
                        .skin_dummy
                        .as_ref()
                        .map(|(indices, weights)| (indices, weights));
                    (&geo.vertex, &geo.uv2, &geo.index, skin)
                }
                RealSource::Skinned(mesh_idx) => {
                    let mesh = &scene.skinned_meshes[mesh_idx];
                    match &real.skin {
                        SkinningCompat::ShaderSkins(_) => {
                            let indices = if real.indices_float {
                                mesh.real_indices_f32.as_ref()
                            } else {
                                Some(&mesh.bone_attrs.0)
                            };
                            let skin = match (indices, mesh.real_skin_weights.as_ref()) {
                                (Some(indices), Some(weights)) => Some((indices, weights)),
                                _ => None,
                            };
                            (
                                mesh.real_bind_vertex.as_ref().unwrap_or(&mesh.vertex),
                                &mesh.uv2,
                                &mesh.index,
                                skin,
                            )
                        }
                        _ => (
                            mesh.real_skinned_vertex.as_ref().unwrap_or(&mesh.vertex),
                            &mesh.uv2,
                            &mesh.index,
                            None,
                        ),
                    }
                }
            };
            pass.set_vertex_buffer(0, vertex.slice(..));
            if real.uses_uv2 {
                pass.set_vertex_buffer(1, uv2.slice(..));
            }
            if matches!(real.skin, SkinningCompat::ShaderSkins(_)) {
                if let Some((indices, weights)) = skin_buffers {
                    pass.set_vertex_buffer(2, indices.slice(..));
                    pass.set_vertex_buffer(3, weights.slice(..));
                }
            }
            pass.set_index_buffer(index.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(draw.range.clone(), 0, 0..1);
            stats.draw_calls += 1;
            stats.real_draw_calls += 1;
            stats.triangles += (draw.range.end - draw.range.start) / 3;
            drew = true;
        }
        if drew {
            pass.set_bind_group(0, &self.globals_group, &[]);
            pass.set_bind_group(3, &scene.shadow_group, &[]);
        }
    }
}

fn align_up(value: u64, align: u64) -> u64 {
    value.div_ceil(align) * align
}

fn visibility_of(bits: u8) -> wgpu::ShaderStages {
    let mut stages = wgpu::ShaderStages::NONE;
    if bits & 1 != 0 {
        stages |= wgpu::ShaderStages::VERTEX;
    }
    if bits & 2 != 0 {
        stages |= wgpu::ShaderStages::FRAGMENT;
    }
    if stages == wgpu::ShaderStages::NONE {
        stages = wgpu::ShaderStages::VERTEX_FRAGMENT;
    }
    stages
}

fn blend_factor(factor: BlendFactor) -> wgpu::BlendFactor {
    match factor {
        BlendFactor::Zero => wgpu::BlendFactor::Zero,
        BlendFactor::One => wgpu::BlendFactor::One,
        BlendFactor::DstColor => wgpu::BlendFactor::Dst,
        BlendFactor::SrcColor => wgpu::BlendFactor::Src,
        BlendFactor::OneMinusDstColor => wgpu::BlendFactor::OneMinusDst,
        BlendFactor::SrcAlpha => wgpu::BlendFactor::SrcAlpha,
        BlendFactor::OneMinusSrcAlpha => wgpu::BlendFactor::OneMinusSrcAlpha,
        BlendFactor::DstAlpha => wgpu::BlendFactor::DstAlpha,
        BlendFactor::OneMinusDstAlpha => wgpu::BlendFactor::OneMinusDstAlpha,
        BlendFactor::SrcAlphaSaturate => wgpu::BlendFactor::SrcAlphaSaturated,
        BlendFactor::OneMinusSrcColor => wgpu::BlendFactor::OneMinusSrc,
    }
}

fn blend_component(blend: unity_render_core::model::BlendState) -> wgpu::BlendComponent {
    wgpu::BlendComponent {
        src_factor: blend_factor(blend.src),
        dst_factor: blend_factor(blend.dst),
        operation: match blend.op {
            BlendOp::Add => wgpu::BlendOperation::Add,
            BlendOp::Sub => wgpu::BlendOperation::Subtract,
            BlendOp::RevSub => wgpu::BlendOperation::ReverseSubtract,
            BlendOp::Min => wgpu::BlendOperation::Min,
            BlendOp::Max => wgpu::BlendOperation::Max,
        },
    }
}

fn compare_function(compare: DepthCompare) -> wgpu::CompareFunction {
    match compare {
        DepthCompare::Disabled | DepthCompare::Always => wgpu::CompareFunction::Always,
        DepthCompare::Never => wgpu::CompareFunction::Never,
        DepthCompare::Less => wgpu::CompareFunction::Less,
        DepthCompare::Equal => wgpu::CompareFunction::Equal,
        DepthCompare::LessEqual => wgpu::CompareFunction::LessEqual,
        DepthCompare::Greater => wgpu::CompareFunction::Greater,
        DepthCompare::NotEqual => wgpu::CompareFunction::NotEqual,
        DepthCompare::GreaterEqual => wgpu::CompareFunction::GreaterEqual,
    }
}

/// Map the vertex shader's inputs onto the render streams: buffer 0 is the
/// interleaved `position, normal, tangent, uv` stream (44-byte stride),
/// buffer 1 the second UV set, buffer 2 the blend indices and buffer 3 the
/// blend weights (one vec4 each). The pass's bind channels say which mesh
/// channel feeds which input location; without channels (player form) the
/// input name decides, and without a name the location order
/// (position, normal, tangent, uv, uv2) is the last resort. A channel the
/// streams do not carry (colour, TexCoord2+) is an error the material
/// falls back from. Also reports whether blend indices are read as floats.
fn vertex_attributes(
    inputs: &[VertexInputInfo],
    channels: &[(i64, i64)],
) -> Result<([Vec<wgpu::VertexAttribute>; 4], bool, bool), String> {
    // (buffer, offset, available components) per mesh channel.
    let channel_stream = |source: i64| -> Option<(usize, u64, u8)> {
        match source {
            0 => Some((0, 0, 3)),                     // position
            1 => Some((0, 12, 3)),                    // normal
            2 => Some((0, 24, 3)),                    // tangent (xyz; w fills as 1)
            4 => Some((0, 36, 2)),                    // TexCoord0
            5 => Some((1, 0, 2)),                     // TexCoord1
            CHANNEL_BLEND_INDICES => Some((2, 0, 4)), // blend indices
            CHANNEL_BLEND_WEIGHT => Some((3, 0, 4)),  // blend weights
            _ => None,
        }
    };
    let mut attrs: [Vec<wgpu::VertexAttribute>; 4] =
        [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let mut seen = Vec::new();
    let mut indices_float = false;
    for input in inputs {
        if seen.contains(&input.location) {
            return Err(format!(
                "duplicate vertex input location {}",
                input.location
            ));
        }
        seen.push(input.location);
        let from_channels = channels
            .iter()
            .find(|(_, target)| *target == i64::from(input.location))
            .map(|(source, _)| *source);
        let from_name = input.name.as_deref().and_then(channel_from_name);
        let from_location = match input.location {
            0 => Some(0),
            1 => Some(1),
            2 => Some(2),
            3 => Some(4),
            4 => Some(5),
            _ => None,
        };
        let source = from_channels
            .or(from_name)
            .or(from_location)
            .ok_or_else(|| {
                format!(
                    "cannot map vertex input {} ({:?}) to a mesh channel",
                    input.location, input.name
                )
            })?;
        let (buffer, offset, available) = channel_stream(source).ok_or_else(|| {
            format!(
                "vertex channel {source} (input {}) is not in the render stream",
                input.location
            )
        })?;
        // Blend indices may be declared uint/int/float; every other channel
        // the streams carry is float.
        if source == CHANNEL_BLEND_INDICES {
            indices_float = input.scalar == ScalarKind::Float;
            if input.scalar == ScalarKind::Bool {
                return Err(format!("blend index input {} is bool", input.location));
            }
        } else if input.scalar != ScalarKind::Float {
            return Err(format!(
                "vertex input {} is not float ({:?})",
                input.location, input.scalar
            ));
        }
        let components = available.min(input.components.max(1));
        let format = match (source, input.scalar, components) {
            (CHANNEL_BLEND_INDICES, ScalarKind::Uint, 1) => wgpu::VertexFormat::Uint32,
            (CHANNEL_BLEND_INDICES, ScalarKind::Uint, 2) => wgpu::VertexFormat::Uint32x2,
            (CHANNEL_BLEND_INDICES, ScalarKind::Uint, 3) => wgpu::VertexFormat::Uint32x3,
            (CHANNEL_BLEND_INDICES, ScalarKind::Uint, _) => wgpu::VertexFormat::Uint32x4,
            (CHANNEL_BLEND_INDICES, ScalarKind::Int, 1) => wgpu::VertexFormat::Sint32,
            (CHANNEL_BLEND_INDICES, ScalarKind::Int, 2) => wgpu::VertexFormat::Sint32x2,
            (CHANNEL_BLEND_INDICES, ScalarKind::Int, 3) => wgpu::VertexFormat::Sint32x3,
            (CHANNEL_BLEND_INDICES, ScalarKind::Int, _) => wgpu::VertexFormat::Sint32x4,
            (_, _, 1) => wgpu::VertexFormat::Float32,
            (_, _, 2) => wgpu::VertexFormat::Float32x2,
            (_, _, 3) => wgpu::VertexFormat::Float32x3,
            _ => wgpu::VertexFormat::Float32x4,
        };
        attrs[buffer].push(wgpu::VertexAttribute {
            format,
            offset,
            shader_location: input.location,
        });
    }
    let uses_uv2 = !attrs[1].is_empty();
    Ok((attrs, uses_uv2, indices_float))
}

/// Guess a mesh channel from a SPIR-V input name (`in_POSITION0`,
/// `TEXCOORD1`, ...). Colour returns the colour channel, which the caller
/// then rejects as not carried.
fn channel_from_name(name: &str) -> Option<i64> {
    let upper = name.to_ascii_uppercase();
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
    } else if upper.contains("POSITION") {
        Some(0)
    } else if upper.contains("NORMAL") {
        Some(1)
    } else if upper.contains("TANGENT") {
        Some(2)
    } else if upper.contains("COLOR") || upper.contains("COLOUR") {
        Some(3)
    } else if upper.contains("TEXCOORD1") || upper.contains("UV1") {
        Some(5)
    } else if upper.contains("TEXCOORD") || upper.contains("UV") {
        Some(4)
    } else {
        None
    }
}

/// Fill one uniform/storage block's bytes by member name. When the block
/// holds the bone palette, `palette` carries its layout and this draw's
/// matrices (the mesh's, or identity for a static draw); the palette member
/// is written from those, never from a material property of the same name.
fn fill_block(
    info: &BindingInfo,
    real: &UniformSource,
    frame: &FrameUniforms,
    draw: &DrawUniforms,
    palette: Option<(&BonePalette, &[[f32; 16]])>,
    out: &mut [u8],
) {
    let palette = palette.filter(|(p, _)| p.group == info.group && p.binding == info.binding);
    for member in &info.members {
        if let Some((p, _)) = palette {
            if member.offset == p.member_offset && member.name.as_deref() == Some(p.name.as_str()) {
                continue;
            }
        }
        let Some(name) = member.name.as_deref() else {
            continue;
        };
        let Some(values) = uniform_values(name, real, frame, draw) else {
            continue;
        };
        let columns = usize::from(member.columns.max(1));
        for element in 0..member.array_len.max(1) as usize {
            for column in 0..columns {
                let Some(value) = values.get(element * columns + column) else {
                    continue;
                };
                let base =
                    member.offset as usize + element * member.array_stride as usize + column * 16;
                let components = usize::from(member.components.min(4));
                for (component, &component_value) in value.iter().take(components).enumerate() {
                    let at = base + component * 4;
                    if at + 4 > out.len() {
                        continue;
                    }
                    let bits = match member.scalar {
                        ScalarKind::Float => component_value.to_bits(),
                        ScalarKind::Int => component_value.round() as i32 as u32,
                        ScalarKind::Uint | ScalarKind::Bool => {
                            component_value.round().max(0.0) as u32
                        }
                    };
                    out[at..at + 4].copy_from_slice(&bits.to_le_bytes());
                }
            }
        }
    }
    if let Some((p, matrices)) = palette {
        for (bone, matrix) in matrices.iter().enumerate() {
            // A fixed palette was capacity-checked before the draw was
            // collected; a runtime one is capped by the slot size. Either
            // way, never write past the slot.
            if p.array_len.is_some_and(|len| bone >= len as usize) {
                break;
            }
            for column in 0..usize::from(p.columns) {
                let at = p.member_offset as usize + bone * p.array_stride as usize + column * 16;
                if at + 16 > out.len() {
                    break;
                }
                for row in 0..4 {
                    let value = matrix[column * 4 + row];
                    out[at + row * 4..at + row * 4 + 4].copy_from_slice(&value.to_le_bytes());
                }
            }
        }
    }
}

fn mat4_columns(m: [f32; 16]) -> Vec<[f32; 4]> {
    (0..4)
        .map(|c| [m[c * 4], m[c * 4 + 1], m[c * 4 + 2], m[c * 4 + 3]])
        .collect()
}

fn transpose(m: [f32; 16]) -> [f32; 16] {
    let mut out = [0.0; 16];
    for c in 0..4 {
        for r in 0..4 {
            out[c * 4 + r] = m[r * 4 + c];
        }
    }
    out
}

/// The value of one uniform member as a list of vec4s (matrix columns, array
/// elements), or `None` to leave it zero.
fn uniform_values(
    name: &str,
    real: &UniformSource,
    frame: &FrameUniforms,
    draw: &DrawUniforms,
) -> Option<Vec<[f32; 4]>> {
    let view = &frame.view;
    let model = Mat4(draw.model);
    let one = |v: [f32; 4]| Some(vec![v]);
    match name {
        "unity_ObjectToWorld" => return Some(mat4_columns(draw.model)),
        "unity_WorldToObject" => return Some(mat4_columns(model.inverse().0)),
        "unity_MatrixVP" => return Some(mat4_columns(view.view_projection)),
        "unity_MatrixV" => return Some(mat4_columns(view.view)),
        "unity_MatrixP" => return Some(mat4_columns(view.projection)),
        "unity_MatrixInvV" | "unity_CameraToWorld" => {
            return Some(mat4_columns(Mat4(view.view).inverse().0));
        }
        "unity_MatrixInvP" | "unity_CameraInvProjection" => {
            return Some(mat4_columns(Mat4(view.projection).inverse().0));
        }
        "unity_MatrixInvVP" => {
            return Some(mat4_columns(Mat4(view.view_projection).inverse().0));
        }
        "unity_MatrixMV" => return Some(mat4_columns(Mat4(view.view).mul(&model).0)),
        "unity_MatrixMVP" => {
            return Some(mat4_columns(Mat4(view.view_projection).mul(&model).0));
        }
        "unity_MatrixTMV" => {
            return Some(mat4_columns(transpose(Mat4(view.view).mul(&model).0)));
        }
        "unity_MatrixTMTMV" => {
            return Some(mat4_columns(transpose(
                Mat4(view.view).mul(&model).inverse().0,
            )));
        }
        "_WorldSpaceCameraPos" => {
            return one([view.eye[0], view.eye[1], view.eye[2], 1.0]);
        }
        "_ProjectionParams" => {
            let (near, far) = near_far(view.projection);
            return one([1.0, near, far, 1.0 / far]);
        }
        "_ZBufferParams" => {
            let (near, far) = near_far(view.projection);
            let ratio = far / near.max(1e-6);
            return one([1.0 - ratio, ratio, (1.0 - ratio) / far, ratio / far]);
        }
        "_ScreenParams" => {
            let (w, h) = (frame.width.max(1) as f32, frame.height.max(1) as f32);
            return one([w, h, 1.0 + 1.0 / w, 1.0 + 1.0 / h]);
        }
        "_Time" => {
            let t = frame.time;
            return one([t / 20.0, t, t * 2.0, t * 3.0]);
        }
        "_SinTime" => {
            let t = frame.time;
            return one([(t / 8.0).sin(), (t / 4.0).sin(), (t / 2.0).sin(), t.sin()]);
        }
        "_CosTime" => {
            let t = frame.time;
            return one([(t / 8.0).cos(), (t / 4.0).cos(), (t / 2.0).cos(), t.cos()]);
        }
        "unity_DeltaTime" => {
            let dt = frame.delta.max(1e-6);
            return one([dt, 1.0 / dt, 0.0, 0.0]);
        }
        "_WorldSpaceLightPos0" => {
            return one(if frame.key_enabled {
                [-frame.key_dir[0], -frame.key_dir[1], -frame.key_dir[2], 0.0]
            } else {
                [0.0, 0.0, 1.0, 0.0]
            });
        }
        "_LightColor0" => {
            return one(if frame.key_enabled {
                [
                    frame.key_color[0],
                    frame.key_color[1],
                    frame.key_color[2],
                    1.0,
                ]
            } else {
                [0.0, 0.0, 0.0, 1.0]
            });
        }
        "unity_LightColor" => return Some(light_colors(frame)),
        "unity_LightPosition" => return Some(light_positions(frame)),
        "unity_LightAtten" => return Some(light_atten(frame)),
        "unity_SpotDirection" => return Some(spot_directions(frame)),
        "unity_FogColor" => {
            return one(if frame.fog_color[3] > 0.0 {
                frame.fog_color
            } else {
                [0.0, 0.0, 0.0, 0.0]
            });
        }
        "unity_FogParams" => return one(fog_params(frame)),
        "unity_AmbientSky" => return one(frame.ambient[0]),
        "unity_AmbientEquator" => return one(frame.ambient[1]),
        "unity_AmbientGround" => return one(frame.ambient[2]),
        "unity_LightmapST" | "unity_DynamicLightmapST" => return one(draw.lightmap_st),
        "unity_LODFade" => return one([draw.fade, 0.0, 0.0, 0.0]),
        "unity_WorldTransformParams" => {
            let det = math::dot(
                [draw.model[0], draw.model[1], draw.model[2]],
                math::cross(
                    [draw.model[4], draw.model[5], draw.model[6]],
                    [draw.model[8], draw.model[9], draw.model[10]],
                ),
            );
            return one([0.0, 0.0, 0.0, if det < 0.0 { -1.0 } else { 1.0 }]);
        }
        "unity_RenderingLayer" => return one([1.0, 0.0, 0.0, 0.0]),
        "unity_ColorSpaceGrey" => return one([0.214_041_14; 4]),
        "unity_ColorSpaceDouble" => return one([4.594_793, 4.594_793, 4.594_793, 1.0]),
        "unity_ColorSpaceDielectricSpec" => return one([0.04, 0.04, 0.04, 0.96]),
        "unity_ColorSpaceLuminance" => {
            return one([0.212_672_9, 0.715_152_2, 0.072_175, 0.0]);
        }
        _ => {}
    }
    // Light-probe SH, in pack_sh order.
    const SH_NAMES: [&str; 7] = [
        "unity_SHAr",
        "unity_SHAg",
        "unity_SHAb",
        "unity_SHBr",
        "unity_SHBg",
        "unity_SHBb",
        "unity_SHC",
    ];
    if let Some(index) = SH_NAMES.iter().position(|n| *n == name) {
        return one(draw.sh[index]);
    }
    // Material properties, then texture-environment companions.
    if let Some(property) = real.properties.iter().find(|p| p.name == name) {
        return match property.value {
            MaterialPropertyValue::Float(v) => one([v, 0.0, 0.0, 0.0]),
            MaterialPropertyValue::Int(v) => one([v as f32, 0.0, 0.0, 0.0]),
            MaterialPropertyValue::Color(c) => one(c),
            MaterialPropertyValue::Texture { .. } => None,
        };
    }
    if let Some(base) = name.strip_suffix("_ST") {
        if let Some(property) = real.properties.iter().find(|p| p.name == base) {
            if let MaterialPropertyValue::Texture { scale, offset, .. } = property.value {
                return one([scale[0], scale[1], offset[0], offset[1]]);
            }
        }
        return one([1.0, 1.0, 0.0, 0.0]);
    }
    if name.ends_with("_HDR") {
        return one([1.0, 1.0, 0.0, 0.0]);
    }
    if let Some(base) = name.strip_suffix("_TexelSize") {
        let (w, h) = real.texture_sizes.get(base).copied().unwrap_or((1, 1));
        return one([
            1.0 / w.max(1) as f32,
            1.0 / h.max(1) as f32,
            w as f32,
            h as f32,
        ]);
    }
    // Reproduction-model fallbacks for the common properties.
    match name {
        "_Color" | "_BaseColor" | "_TintColor" => one(real.color),
        "_Cutoff" => one([real.cutoff, 0.0, 0.0, 0.0]),
        "_Metallic" => one([real.metallic, 0.0, 0.0, 0.0]),
        "_Glossiness" | "_Smoothness" => one([real.smoothness, 0.0, 0.0, 0.0]),
        "_EmissionColor" => one(real.emission_color),
        _ => None,
    }
}

/// Near/far planes from a right-handed perspective projection
/// (`m[10] = far/(near-far)`, `m[14] = far*near/(near-far)`).
fn near_far(projection: [f32; 16]) -> (f32, f32) {
    let m10 = projection[10];
    if m10 == 0.0 || (1.0 + m10).abs() < 1e-9 {
        return (0.1, 1000.0);
    }
    let near = projection[14] / m10;
    let far = m10 * near / (1.0 + m10);
    if near > 0.0 && far > near {
        (near, far)
    } else {
        (0.1, 1000.0)
    }
}

/// `unity_LightColor[8]`: the key light first, then the extra lights.
fn light_colors(frame: &FrameUniforms) -> Vec<[f32; 4]> {
    let mut out = vec![[0.0; 4]; 8];
    if frame.key_enabled {
        out[0] = [
            frame.key_color[0],
            frame.key_color[1],
            frame.key_color[2],
            1.0,
        ];
    }
    for i in 0..frame.light_count.min(7) {
        let color = frame.lights_color[i];
        out[i + 1] = [color[0], color[1], color[2], 1.0];
    }
    out
}

/// `unity_LightPosition[8]`: xyz is the position (or the direction to a
/// directional light), w is 0 for directional and 1 otherwise.
fn light_positions(frame: &FrameUniforms) -> Vec<[f32; 4]> {
    let mut out = vec![[0.0, 0.0, 1.0, 0.0]; 8];
    if frame.key_enabled {
        out[0] = [-frame.key_dir[0], -frame.key_dir[1], -frame.key_dir[2], 0.0];
    }
    for i in 0..frame.light_count.min(7) {
        let pos = frame.lights_pos[i];
        // WorldGlobals kind flag: 0 spot, 1 directional, 2 point, 3 rectangle.
        out[i + 1] = if pos[3] == 1.0 {
            let forward = frame.lights_forward[i];
            [-forward[0], -forward[1], -forward[2], 0.0]
        } else {
            [pos[0], pos[1], pos[2], 1.0]
        };
    }
    out
}

/// `unity_LightAtten[8]`: quadratic attenuation coefficient from the range.
fn light_atten(frame: &FrameUniforms) -> Vec<[f32; 4]> {
    let mut out = vec![[0.0, 0.0, 0.0, 1.0]; 8];
    for i in 0..frame.light_count.min(7) {
        let range = frame.lights_color[i][3];
        if range > 0.0 {
            out[i + 1] = [0.0, 0.0, 1.0 / (range * range), 1.0];
        }
    }
    out
}

/// `unity_SpotDirection[8]`.
fn spot_directions(frame: &FrameUniforms) -> Vec<[f32; 4]> {
    let mut out = vec![[0.0, 0.0, 1.0, 0.0]; 8];
    out[0] = [frame.key_dir[0], frame.key_dir[1], frame.key_dir[2], 0.0];
    for i in 0..frame.light_count.min(7) {
        let forward = frame.lights_forward[i];
        out[i + 1] = [forward[0], forward[1], forward[2], 0.0];
    }
    out
}

/// `unity_FogParams`: Unity's packed coefficients
/// `(density/sqrt(ln2), density/ln2, -1/(end-start), end/(end-start))`.
/// Fog off packs a factor of exactly 1 in every mode.
fn fog_params(frame: &FrameUniforms) -> [f32; 4] {
    if frame.fog_color[3] <= 0.0 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let density = frame.fog_params[0];
    let (start, end) = (frame.fog_params[1], frame.fog_params[2]);
    let span = (end - start).abs().max(1e-6);
    [
        density * 1.201_122,
        density * std::f32::consts::LOG2_E,
        -1.0 / span,
        end / span,
    ]
}

#[cfg(all(test, feature = "real-shaders"))]
mod tests {
    use super::*;
    use crate::renderer::SkinningMode;
    use unity_render_core::camera::Camera;
    use unity_render_core::model::{
        Animation, BlendShape, BlendShapeDelta, BlendShapeFrame, BlendShapeKey, BlendShapeTrack,
        Bone, CullMode as CoreCullMode, MaterialProperty, RealShaderPass, RenderScene,
        ShaderFamily, SkinWeights, Texture,
    };
    use unity_render_core::primitives::{self, Primitive};

    // --- hand-assembled SPIR-V, shaped like a Unity Vulkan program ---

    struct Asm {
        words: Vec<u32>,
    }

    impl Asm {
        fn new() -> Asm {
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
    const OP_TYPE_MATRIX: u32 = 24;
    const OP_TYPE_IMAGE: u32 = 25;
    const OP_TYPE_SAMPLER: u32 = 26;
    const OP_TYPE_SAMPLED_IMAGE: u32 = 27;
    const OP_TYPE_STRUCT: u32 = 30;
    const OP_TYPE_POINTER: u32 = 32;
    const OP_TYPE_FUNCTION: u32 = 33;
    const OP_CONSTANT: u32 = 43;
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
    const OP_MATRIX_TIMES_VECTOR: u32 = 144;
    const OP_LABEL: u32 = 248;
    const OP_RETURN: u32 = 253;

    /// Vertex: `gl_Position = UnityPerDraw.unity_MatrixMVP * in_POSITION0`,
    /// passing `in_TEXCOORD0` through. The position input is a vec4 reading
    /// the stream's vec3 (w fills as 1).
    fn vertex_spirv() -> Vec<u8> {
        let (void, int, float, vec2, vec4, mat4) = (1, 2, 3, 4, 5, 6);
        let (draw_struct, ptr_uniform_struct, ptr_uniform_mat4) = (7, 8, 9);
        let (ptr_in_vec4, ptr_in_vec2, ptr_out_vec4, ptr_out_vec2, fn_type) = (10, 11, 12, 13, 14);
        let const_int0 = 15;
        let (in_pos, in_uv, gl_position, out_uv, ubo, main_fn) = (16, 17, 18, 19, 20, 21);
        let mut a = Asm::new();
        a.inst(OP_CAPABILITY, &[1]);
        a.inst(OP_MEMORY_MODEL, &[0, 1]);
        a.inst_str(
            OP_ENTRY_POINT,
            &[0, main_fn],
            "main",
            &[in_pos, in_uv, gl_position, out_uv],
        );
        a.inst_str(OP_NAME, &[draw_struct], "UnityPerDraw", &[]);
        a.inst_str(OP_MEMBER_NAME, &[draw_struct, 0], "unity_MatrixMVP", &[]);
        a.inst_str(OP_NAME, &[ubo], "UnityPerDraw", &[]);
        a.inst_str(OP_NAME, &[in_pos], "in_POSITION0", &[]);
        a.inst_str(OP_NAME, &[in_uv], "in_TEXCOORD0", &[]);
        a.inst(OP_DECORATE, &[in_pos, 30, 0]);
        a.inst(OP_DECORATE, &[in_uv, 30, 1]);
        a.inst(OP_DECORATE, &[out_uv, 30, 0]);
        a.inst(OP_DECORATE, &[gl_position, 11, 0]);
        a.inst(OP_DECORATE, &[draw_struct, 2]); // Block
        a.inst(OP_MEMBER_DECORATE, &[draw_struct, 0, 35, 0]); // Offset
        a.inst(OP_MEMBER_DECORATE, &[draw_struct, 0, 5]); // ColMajor
        a.inst(OP_MEMBER_DECORATE, &[draw_struct, 0, 7, 16]); // MatrixStride
        a.inst(OP_DECORATE, &[ubo, 34, 0]);
        a.inst(OP_DECORATE, &[ubo, 33, 0]);
        a.inst(OP_TYPE_VOID, &[void]);
        a.inst(OP_TYPE_INT, &[int, 32, 1]);
        a.inst(OP_TYPE_FLOAT, &[float, 32]);
        a.inst(OP_TYPE_VECTOR, &[vec2, float, 2]);
        a.inst(OP_TYPE_VECTOR, &[vec4, float, 4]);
        a.inst(OP_TYPE_MATRIX, &[mat4, vec4, 4]);
        a.inst(OP_TYPE_STRUCT, &[draw_struct, mat4]);
        a.inst(OP_TYPE_POINTER, &[ptr_uniform_struct, 2, draw_struct]);
        a.inst(OP_TYPE_POINTER, &[ptr_uniform_mat4, 2, mat4]);
        a.inst(OP_TYPE_POINTER, &[ptr_in_vec4, 1, vec4]);
        a.inst(OP_TYPE_POINTER, &[ptr_in_vec2, 1, vec2]);
        a.inst(OP_TYPE_POINTER, &[ptr_out_vec4, 3, vec4]);
        a.inst(OP_TYPE_POINTER, &[ptr_out_vec2, 3, vec2]);
        a.inst(OP_TYPE_FUNCTION, &[fn_type, void]);
        a.inst(OP_CONSTANT, &[int, const_int0, 0]);
        a.inst(OP_VARIABLE, &[ptr_in_vec4, in_pos, 1]);
        a.inst(OP_VARIABLE, &[ptr_in_vec2, in_uv, 1]);
        a.inst(OP_VARIABLE, &[ptr_out_vec4, gl_position, 3]);
        a.inst(OP_VARIABLE, &[ptr_out_vec2, out_uv, 3]);
        a.inst(OP_VARIABLE, &[ptr_uniform_struct, ubo, 2]);
        a.inst(OP_FUNCTION, &[void, main_fn, 0, fn_type]);
        a.inst(OP_LABEL, &[30]);
        a.inst(OP_ACCESS_CHAIN, &[ptr_uniform_mat4, 31, ubo, const_int0]);
        a.inst(OP_LOAD, &[mat4, 32, 31]);
        a.inst(OP_LOAD, &[vec4, 33, in_pos]);
        a.inst(OP_MATRIX_TIMES_VECTOR, &[vec4, 34, 32, 33]);
        a.inst(OP_STORE, &[gl_position, 34]);
        a.inst(OP_LOAD, &[vec2, 35, in_uv]);
        a.inst(OP_STORE, &[out_uv, 35]);
        a.inst(OP_RETURN, &[]);
        a.inst(OP_FUNCTION_END, &[]);
        a.finish(64)
    }

    /// Fragment: `out = texture(_MainTex, uv) * UnityPerMaterial._Color *
    /// $Globals._Gain.x`. Two dynamic uniform blocks in group 0 (bindings 1
    /// and 4) exercise the dynamic-offset order.
    fn fragment_spirv() -> Vec<u8> {
        let (void, int, float, vec2, vec4) = (1, 2, 3, 4, 5);
        let (material_struct, globals_struct) = (6, 7);
        let (ptr_uniform_material, ptr_uniform_globals, ptr_uniform_vec4) = (8, 9, 10);
        let (image, sampler, sampled_image, ptr_uc_image, ptr_uc_sampler) = (11, 12, 13, 14, 15);
        let (ptr_in_vec2, ptr_out_vec4, fn_type, const_int0) = (16, 17, 18, 19);
        let (in_uv, out_color, material_ubo, globals_ubo, tex, samp, frag_fn) =
            (20, 21, 22, 23, 24, 25, 26);
        let mut a = Asm::new();
        a.inst(OP_CAPABILITY, &[1]);
        a.inst(OP_MEMORY_MODEL, &[0, 1]);
        a.inst_str(OP_ENTRY_POINT, &[4, frag_fn], "frag", &[in_uv, out_color]);
        a.inst(OP_EXECUTION_MODE, &[frag_fn, 7]);
        a.inst_str(OP_NAME, &[material_struct], "UnityPerMaterial", &[]);
        a.inst_str(OP_MEMBER_NAME, &[material_struct, 0], "_Color", &[]);
        a.inst_str(OP_NAME, &[globals_struct], "$Globals", &[]);
        a.inst_str(OP_MEMBER_NAME, &[globals_struct, 0], "_Gain", &[]);
        a.inst_str(OP_NAME, &[material_ubo], "UnityPerMaterial", &[]);
        a.inst_str(OP_NAME, &[globals_ubo], "$Globals", &[]);
        a.inst_str(OP_NAME, &[tex], "_MainTex", &[]);
        a.inst_str(OP_NAME, &[samp], "sampler_MainTex", &[]);
        a.inst(OP_DECORATE, &[in_uv, 30, 0]);
        a.inst(OP_DECORATE, &[out_color, 30, 0]);
        for struct_id in [material_struct, globals_struct] {
            a.inst(OP_DECORATE, &[struct_id, 2]);
            a.inst(OP_MEMBER_DECORATE, &[struct_id, 0, 35, 0]);
        }
        for (var, binding) in [(material_ubo, 1), (tex, 2), (samp, 3), (globals_ubo, 4)] {
            a.inst(OP_DECORATE, &[var, 34, 0]);
            a.inst(OP_DECORATE, &[var, 33, binding]);
        }
        a.inst(OP_TYPE_VOID, &[void]);
        a.inst(OP_TYPE_INT, &[int, 32, 1]);
        a.inst(OP_TYPE_FLOAT, &[float, 32]);
        a.inst(OP_TYPE_VECTOR, &[vec2, float, 2]);
        a.inst(OP_TYPE_VECTOR, &[vec4, float, 4]);
        a.inst(OP_TYPE_STRUCT, &[material_struct, vec4]);
        a.inst(OP_TYPE_STRUCT, &[globals_struct, vec4]);
        a.inst(OP_TYPE_POINTER, &[ptr_uniform_material, 2, material_struct]);
        a.inst(OP_TYPE_POINTER, &[ptr_uniform_globals, 2, globals_struct]);
        a.inst(OP_TYPE_POINTER, &[ptr_uniform_vec4, 2, vec4]);
        a.inst(OP_TYPE_IMAGE, &[image, float, 1, 0, 0, 0, 1, 0]);
        a.inst(OP_TYPE_SAMPLER, &[sampler]);
        a.inst(OP_TYPE_SAMPLED_IMAGE, &[sampled_image, image]);
        a.inst(OP_TYPE_POINTER, &[ptr_uc_image, 0, image]);
        a.inst(OP_TYPE_POINTER, &[ptr_uc_sampler, 0, sampler]);
        a.inst(OP_TYPE_POINTER, &[ptr_in_vec2, 1, vec2]);
        a.inst(OP_TYPE_POINTER, &[ptr_out_vec4, 3, vec4]);
        a.inst(OP_TYPE_FUNCTION, &[fn_type, void]);
        a.inst(OP_CONSTANT, &[int, const_int0, 0]);
        a.inst(OP_VARIABLE, &[ptr_in_vec2, in_uv, 1]);
        a.inst(OP_VARIABLE, &[ptr_out_vec4, out_color, 3]);
        a.inst(OP_VARIABLE, &[ptr_uniform_material, material_ubo, 2]);
        a.inst(OP_VARIABLE, &[ptr_uniform_globals, globals_ubo, 2]);
        a.inst(OP_VARIABLE, &[ptr_uc_image, tex, 0]);
        a.inst(OP_VARIABLE, &[ptr_uc_sampler, samp, 0]);
        a.inst(OP_FUNCTION, &[void, frag_fn, 0, fn_type]);
        a.inst(OP_LABEL, &[30]);
        a.inst(
            OP_ACCESS_CHAIN,
            &[ptr_uniform_vec4, 31, material_ubo, const_int0],
        );
        a.inst(OP_LOAD, &[vec4, 32, 31]);
        a.inst(
            OP_ACCESS_CHAIN,
            &[ptr_uniform_vec4, 33, globals_ubo, const_int0],
        );
        a.inst(OP_LOAD, &[vec4, 34, 33]);
        a.inst(OP_COMPOSITE_EXTRACT, &[float, 35, 34, 0]);
        a.inst(OP_COMPOSITE_CONSTRUCT, &[vec4, 36, 35, 35, 35, 35]);
        a.inst(OP_LOAD, &[vec2, 37, in_uv]);
        a.inst(OP_LOAD, &[image, 38, tex]);
        a.inst(OP_LOAD, &[sampler, 39, samp]);
        a.inst(OP_SAMPLED_IMAGE, &[sampled_image, 40, 38, 39]);
        a.inst(OP_IMAGE_SAMPLE_IMPLICIT_LOD, &[vec4, 41, 40, 37]);
        a.inst(OP_FMUL, &[vec4, 42, 41, 32]);
        a.inst(OP_FMUL, &[vec4, 43, 42, 36]);
        a.inst(OP_STORE, &[out_color, 43]);
        a.inst(OP_RETURN, &[]);
        a.inst(OP_FUNCTION_END, &[]);
        a.finish(64)
    }

    fn real_material(vertex: Vec<u8>, fragment: Vec<u8>) -> Material {
        Material {
            name: "Body".into(),
            color: [1.0, 0.0, 0.0, 1.0],
            family: ShaderFamily::Toon,
            program: Some(RealShaderPass {
                shader_name: "Test/Real".into(),
                pass_name: "FORWARD".into(),
                keywords: Vec::new(),
                vertex_spirv: vertex,
                fragment_spirv: fragment,
                channels: vec![(0, 0), (4, 1)],
                state: PassRenderState {
                    cull: Some(CoreCullMode::Off),
                    ..Default::default()
                },
            }),
            properties: vec![
                MaterialProperty {
                    name: "_Color".into(),
                    value: MaterialPropertyValue::Color([0.0, 1.0, 0.0, 1.0]),
                },
                MaterialProperty {
                    name: "_Gain".into(),
                    value: MaterialPropertyValue::Color([0.5, 0.0, 0.0, 0.0]),
                },
                MaterialProperty {
                    name: "_MainTex".into(),
                    value: MaterialPropertyValue::Texture {
                        index: Some(0),
                        scale: [1.0, 1.0],
                        offset: [0.0, 0.0],
                        default_name: "white".into(),
                    },
                },
            ],
            ..Default::default()
        }
    }

    fn quad_scene(material: Material) -> RenderScene {
        let mut scene = RenderScene {
            name: "real".into(),
            materials: vec![material],
            textures: vec![Texture {
                width: 1,
                height: 1,
                data: vec![255, 255, 255, 255],
                name: "white".into(),
                srgb: true,
            }],
            ..Default::default()
        };
        scene.meshes.push(primitives::make_mesh(
            Primitive::Quad,
            0,
            Mat4::from_trs([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [2.0, 2.0, 1.0]),
        ));
        scene
    }

    const OP_TYPE_ARRAY: u32 = 28;
    const OP_TYPE_RUNTIME_ARRAY: u32 = 29;

    /// Vertex program that skins in the shader:
    /// `gl_Position = MVP * (palette[BLENDINDICES.x] * POSITION * BLENDWEIGHT.x)`.
    /// `mode`: 0 = palette as a `mat4[4]` member of `UnityPerDraw`,
    /// 1 = palette as a runtime-sized storage array in its own block,
    /// 2 = blend inputs but no palette at all.
    fn skinning_vertex_spirv(mode: u8) -> Vec<u8> {
        let (void, int, uint, float, vec2, vec4, uvec4, mat4) = (1, 2, 3, 4, 5, 6, 7, 8);
        let (draw_struct, palette_struct, array_ty) = (9, 10, 11);
        let (ptr_uniform_draw, ptr_uniform_mat4) = (12, 13);
        let (ptr_in_vec4, ptr_in_vec2, ptr_in_uvec4) = (14, 15, 16);
        let (ptr_out_vec4, ptr_out_vec2) = (17, 18);
        let (ptr_palette_struct, ptr_palette_mat4, fn_type) = (19, 20, 21);
        let (const_int0, const_int1, const_len4) = (22, 23, 24);
        let (in_pos, in_uv, in_weights, in_indices) = (25, 26, 27, 28);
        let (gl_position, out_uv, ubo, palette_ubo, main_fn) = (29, 30, 31, 32, 33);
        let mut a = Asm::new();
        a.inst(OP_CAPABILITY, &[1]);
        a.inst(OP_MEMORY_MODEL, &[0, 1]);
        a.inst_str(
            OP_ENTRY_POINT,
            &[0, main_fn],
            "main",
            &[in_pos, in_uv, in_weights, in_indices, gl_position, out_uv],
        );
        a.inst_str(OP_NAME, &[draw_struct], "UnityPerDraw", &[]);
        a.inst_str(OP_MEMBER_NAME, &[draw_struct, 0], "unity_MatrixMVP", &[]);
        if mode == 0 {
            a.inst_str(
                OP_MEMBER_NAME,
                &[draw_struct, 1],
                "unity_SkinBoneMatrices",
                &[],
            );
        }
        if mode == 1 {
            a.inst_str(OP_NAME, &[palette_struct], "unity_SkinBoneMatrices", &[]);
            a.inst_str(
                OP_MEMBER_NAME,
                &[palette_struct, 0],
                "unity_SkinBoneMatrices",
                &[],
            );
            a.inst_str(OP_NAME, &[palette_ubo], "unity_SkinBoneMatrices", &[]);
        }
        a.inst_str(OP_NAME, &[ubo], "UnityPerDraw", &[]);
        a.inst_str(OP_NAME, &[in_pos], "in_POSITION0", &[]);
        a.inst_str(OP_NAME, &[in_uv], "in_TEXCOORD0", &[]);
        a.inst_str(OP_NAME, &[in_weights], "in_BLENDWEIGHT0", &[]);
        a.inst_str(OP_NAME, &[in_indices], "in_BLENDINDICES0", &[]);
        a.inst(OP_DECORATE, &[in_pos, 30, 0]);
        a.inst(OP_DECORATE, &[in_uv, 30, 1]);
        a.inst(OP_DECORATE, &[in_weights, 30, 2]);
        a.inst(OP_DECORATE, &[in_indices, 30, 3]);
        a.inst(OP_DECORATE, &[out_uv, 30, 0]);
        a.inst(OP_DECORATE, &[gl_position, 11, 0]);
        a.inst(OP_DECORATE, &[draw_struct, 2]); // Block
        a.inst(OP_MEMBER_DECORATE, &[draw_struct, 0, 35, 0]); // Offset
        a.inst(OP_MEMBER_DECORATE, &[draw_struct, 0, 5]); // ColMajor
        a.inst(OP_MEMBER_DECORATE, &[draw_struct, 0, 7, 16]); // MatrixStride
        if mode == 0 {
            a.inst(OP_MEMBER_DECORATE, &[draw_struct, 1, 35, 64]);
            a.inst(OP_MEMBER_DECORATE, &[draw_struct, 1, 5]);
            a.inst(OP_MEMBER_DECORATE, &[draw_struct, 1, 7, 16]);
            a.inst(OP_DECORATE, &[array_ty, 6, 64]); // ArrayStride
        }
        if mode == 1 {
            a.inst(OP_DECORATE, &[palette_struct, 3]); // BufferBlock
            a.inst(OP_MEMBER_DECORATE, &[palette_struct, 0, 35, 0]);
            a.inst(OP_MEMBER_DECORATE, &[palette_struct, 0, 5]);
            a.inst(OP_MEMBER_DECORATE, &[palette_struct, 0, 7, 16]);
            a.inst(OP_DECORATE, &[array_ty, 6, 64]); // ArrayStride
            a.inst(OP_DECORATE, &[palette_ubo, 34, 0]);
            a.inst(OP_DECORATE, &[palette_ubo, 33, 1]);
        }
        a.inst(OP_DECORATE, &[ubo, 34, 0]);
        a.inst(OP_DECORATE, &[ubo, 33, 0]);
        a.inst(OP_TYPE_VOID, &[void]);
        a.inst(OP_TYPE_INT, &[int, 32, 1]);
        a.inst(OP_TYPE_INT, &[uint, 32, 0]);
        a.inst(OP_TYPE_FLOAT, &[float, 32]);
        a.inst(OP_TYPE_VECTOR, &[vec2, float, 2]);
        a.inst(OP_TYPE_VECTOR, &[vec4, float, 4]);
        a.inst(OP_TYPE_VECTOR, &[uvec4, uint, 4]);
        a.inst(OP_TYPE_MATRIX, &[mat4, vec4, 4]);
        a.inst(OP_CONSTANT, &[int, const_len4, 4]);
        match mode {
            0 => a.inst(OP_TYPE_ARRAY, &[array_ty, mat4, const_len4]),
            1 => a.inst(OP_TYPE_RUNTIME_ARRAY, &[array_ty, mat4]),
            _ => {}
        }
        if mode == 0 {
            a.inst(OP_TYPE_STRUCT, &[draw_struct, mat4, array_ty]);
        } else {
            a.inst(OP_TYPE_STRUCT, &[draw_struct, mat4]);
        }
        if mode == 1 {
            a.inst(OP_TYPE_STRUCT, &[palette_struct, array_ty]);
            a.inst(OP_TYPE_POINTER, &[ptr_palette_struct, 2, palette_struct]);
            a.inst(OP_TYPE_POINTER, &[ptr_palette_mat4, 2, mat4]);
        }
        a.inst(OP_TYPE_POINTER, &[ptr_uniform_draw, 2, draw_struct]);
        a.inst(OP_TYPE_POINTER, &[ptr_uniform_mat4, 2, mat4]);
        a.inst(OP_TYPE_POINTER, &[ptr_in_vec4, 1, vec4]);
        a.inst(OP_TYPE_POINTER, &[ptr_in_vec2, 1, vec2]);
        a.inst(OP_TYPE_POINTER, &[ptr_in_uvec4, 1, uvec4]);
        a.inst(OP_TYPE_POINTER, &[ptr_out_vec4, 3, vec4]);
        a.inst(OP_TYPE_POINTER, &[ptr_out_vec2, 3, vec2]);
        a.inst(OP_TYPE_FUNCTION, &[fn_type, void]);
        a.inst(OP_CONSTANT, &[int, const_int0, 0]);
        a.inst(OP_CONSTANT, &[int, const_int1, 1]);
        a.inst(OP_VARIABLE, &[ptr_in_vec4, in_pos, 1]);
        a.inst(OP_VARIABLE, &[ptr_in_vec2, in_uv, 1]);
        a.inst(OP_VARIABLE, &[ptr_in_vec4, in_weights, 1]);
        a.inst(OP_VARIABLE, &[ptr_in_uvec4, in_indices, 1]);
        a.inst(OP_VARIABLE, &[ptr_out_vec4, gl_position, 3]);
        a.inst(OP_VARIABLE, &[ptr_out_vec2, out_uv, 3]);
        a.inst(OP_VARIABLE, &[ptr_uniform_draw, ubo, 2]);
        if mode == 1 {
            a.inst(OP_VARIABLE, &[ptr_palette_struct, palette_ubo, 2]);
        }
        a.inst(OP_FUNCTION, &[void, main_fn, 0, fn_type]);
        a.inst(OP_LABEL, &[40]);
        a.inst(OP_LOAD, &[vec4, 41, in_pos]);
        a.inst(OP_LOAD, &[vec4, 42, in_weights]);
        a.inst(OP_COMPOSITE_EXTRACT, &[float, 43, 42, 0]);
        a.inst(OP_COMPOSITE_CONSTRUCT, &[vec4, 44, 43, 43, 43, 43]);
        let skinned = if mode == 2 {
            a.inst(OP_FMUL, &[vec4, 45, 41, 44]);
            45
        } else {
            a.inst(OP_LOAD, &[uvec4, 46, in_indices]);
            a.inst(OP_COMPOSITE_EXTRACT, &[uint, 47, 46, 0]);
            if mode == 0 {
                a.inst(
                    OP_ACCESS_CHAIN,
                    &[ptr_uniform_mat4, 48, ubo, const_int1, 47],
                );
            } else {
                a.inst(
                    OP_ACCESS_CHAIN,
                    &[ptr_palette_mat4, 48, palette_ubo, const_int0, 47],
                );
            }
            a.inst(OP_LOAD, &[mat4, 49, 48]);
            a.inst(OP_MATRIX_TIMES_VECTOR, &[vec4, 50, 49, 41]);
            a.inst(OP_FMUL, &[vec4, 51, 50, 44]);
            51
        };
        a.inst(OP_ACCESS_CHAIN, &[ptr_uniform_mat4, 52, ubo, const_int0]);
        a.inst(OP_LOAD, &[mat4, 53, 52]);
        a.inst(OP_MATRIX_TIMES_VECTOR, &[vec4, 54, 53, skinned]);
        a.inst(OP_STORE, &[gl_position, 54]);
        a.inst(OP_LOAD, &[vec2, 55, in_uv]);
        a.inst(OP_STORE, &[out_uv, 55]);
        a.inst(OP_RETURN, &[]);
        a.inst(OP_FUNCTION_END, &[]);
        a.finish(64)
    }

    fn skinning_material(vertex: Vec<u8>) -> Material {
        let mut material = real_material(vertex, fragment_spirv());
        material.program.as_mut().unwrap().channels = vec![(0, 0), (4, 1), (12, 2), (13, 3)];
        material
    }

    /// The quad scene with the quad skinned to `bone_count` bones; bone 0
    /// translates +x by 1.5 in the pose, so a correctly skinned draw leaves
    /// the centre empty and covers the right side, while a bind-pose draw
    /// covers the centre.
    fn skinned_quad_scene(material: Material, bone_count: usize) -> RenderScene {
        let mut scene = quad_scene(material);
        let mesh = &mut scene.meshes[0];
        let identity = Mat4::identity().0;
        let mut translated = identity;
        translated[12] = 1.5;
        mesh.bones = (0..bone_count)
            .map(|i| Bone {
                parent: u32::MAX,
                name: format!("bone{i}"),
                path: String::new(),
                bind_local: if i == 0 { translated } else { identity },
            })
            .collect();
        mesh.bind_poses = vec![identity; bone_count];
        let vertices = mesh.vertex_count as usize;
        mesh.skin = Some(SkinWeights {
            indices: vec![0; vertices * 4],
            weights: (0..vertices).flat_map(|_| [1.0, 0.0, 0.0, 0.0]).collect(),
        });
        scene
    }

    fn sample(pixels: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
        let at = (y * width + x) * 4;
        [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
    }

    fn centre(pixels: &[u8], width: usize, height: usize) -> [u8; 4] {
        let at = ((height / 2) * width + width / 2) * 4;
        [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
    }

    fn camera() -> Camera {
        Camera {
            target: [0.0, 0.0, 0.0],
            yaw: 0.0,
            pitch: 0.0,
            distance: 3.0,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 100.0,
            ..Default::default()
        }
    }

    #[test]
    fn converted_program_draws_through_the_renderer() {
        let Ok(renderer) = Renderer::new() else {
            return; // no GPU adapter on this machine
        };
        renderer.set_quality(QualityTier::Medium);
        let scene = quad_scene(real_material(vertex_spirv(), fragment_spirv()));
        let gpu = renderer.upload(&scene).unwrap();
        let labels = renderer.material_route_labels(&gpu);
        assert!(
            labels[0].starts_with("[real] Body (converted SPIR-V"),
            "{labels:?}"
        );
        let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
        assert_eq!(renderer.last_stats().real_draw_calls, 1);
        // White texture * green _Color * 0.5 gain, in sRGB.
        let pixel = centre(&pixels, 64, 64);
        assert!(pixel[0] < 10, "red: {pixel:?}");
        assert!(pixel[1] > 150, "green: {pixel:?}");
        assert!(pixel[2] < 10, "blue: {pixel:?}");

        // Low tier is the reproduction path: the same quad shades red.
        renderer.set_quality(QualityTier::Low);
        let labels = renderer.material_route_labels(&gpu);
        assert!(labels[0].starts_with("[repro:Toon] Body"), "{labels:?}");
        let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
        assert_eq!(renderer.last_stats().real_draw_calls, 0);
        let pixel = centre(&pixels, 64, 64);
        assert!(pixel[0] > pixel[1], "repro red-dominant: {pixel:?}");

        // The runtime switch does the same at Medium.
        renderer.set_quality(QualityTier::Medium);
        renderer.set_real_shaders_enabled(false);
        let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
        assert_eq!(renderer.last_stats().real_draw_calls, 0);
        let pixel = centre(&pixels, 64, 64);
        assert!(pixel[0] > pixel[1], "switched-off red: {pixel:?}");
    }

    #[test]
    fn unusable_programs_fall_back_with_a_reason() {
        let Ok(renderer) = Renderer::new() else {
            return;
        };
        renderer.set_quality(QualityTier::Medium);
        // Garbage SPIR-V: conversion fails, reproduction draws.
        let scene = quad_scene(real_material(b"not spirv".to_vec(), fragment_spirv()));
        let gpu = renderer.upload(&scene).unwrap();
        let labels = renderer.material_route_labels(&gpu);
        assert!(labels[0].contains("vertex conversion failed"), "{labels:?}");
        let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
        assert_eq!(renderer.last_stats().real_draw_calls, 0);
        let pixel = centre(&pixels, 64, 64);
        assert!(pixel[0] > pixel[1], "fallback red: {pixel:?}");

        // No program at all (DXBC-only bundle): same fallback, other reason.
        let mut material = real_material(vertex_spirv(), fragment_spirv());
        material.program = None;
        let scene = quad_scene(material);
        let gpu = renderer.upload(&scene).unwrap();
        let labels = renderer.material_route_labels(&gpu);
        assert!(labels[0].contains("no SPIR-V program"), "{labels:?}");
    }

    #[test]
    fn pre_skinned_program_draws_skinned_mesh_in_pose() {
        let Ok(renderer) = Renderer::new() else {
            return;
        };
        renderer.set_quality(QualityTier::Medium);
        // The existing fixture program: no blend inputs, no palette, which
        // is Unity's normal shape. The skinned mesh must reach it already
        // skinned, in either skinning mode, and not skin twice.
        let scene = skinned_quad_scene(real_material(vertex_spirv(), fragment_spirv()), 1);
        let gpu = renderer.upload(&scene).unwrap();
        let labels = renderer.material_route_labels(&gpu);
        assert!(labels[0].starts_with("[real] Body"), "{labels:?}");
        assert!(labels[0].contains("pre-skinned vertices"), "{labels:?}");
        for mode in [SkinningMode::Gpu, SkinningMode::Cpu, SkinningMode::Gpu] {
            renderer.set_skinning_mode(mode);
            let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
            assert_eq!(renderer.last_stats().real_draw_calls, 1, "{mode:?}");
            let centre = centre(&pixels, 64, 64);
            assert!(
                centre[1] < 80,
                "centre must be empty in pose ({mode:?}): {centre:?}"
            );
            let right = sample(&pixels, 64, 56, 32);
            assert!(
                right[1] > 150,
                "right side green in pose ({mode:?}): {right:?}"
            );
            assert!(right[0] < 10 && right[2] < 10, "{right:?}");
        }
        // Switched off, the same mesh draws through reproduction (red).
        renderer.set_real_shaders_enabled(false);
        let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
        assert_eq!(renderer.last_stats().real_draw_calls, 0);
        let right = sample(&pixels, 64, 56, 32);
        assert!(right[0] > right[1], "repro red in pose: {right:?}");
        // And back on at the same time: the pre-skinned stream is refreshed
        // even though the reproduction pose never changed.
        renderer.set_real_shaders_enabled(true);
        let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
        assert_eq!(renderer.last_stats().real_draw_calls, 1);
        assert!(sample(&pixels, 64, 56, 32)[1] > 150);
    }

    /// The skinned quad with a blend shape that cancels the bone's +1.5x
    /// pose translation at weight 100: weight 0 draws right-of-centre,
    /// weight 100 draws centred, in every path.
    fn blend_shape_quad_scene(material: Material) -> RenderScene {
        let mut scene = skinned_quad_scene(material, 1);
        let mesh = &mut scene.meshes[0];
        let vertices = mesh.vertex_count;
        mesh.blend_shapes = vec![BlendShape {
            name: "cancel".to_owned(),
            frames: vec![BlendShapeFrame {
                weight: 100.0,
                deltas: (0..vertices)
                    .map(|index| BlendShapeDelta {
                        index,
                        position: [-1.5, 0.0, 0.0],
                        normal: [0.0; 3],
                        tangent: [0.0; 3],
                    })
                    .collect(),
            }],
        }];
        mesh.blend_shape_weights = vec![0.0];
        scene
    }

    #[test]
    fn blend_shape_weight_moves_vertices_in_every_path() {
        let Ok(renderer) = Renderer::new() else {
            return;
        };
        renderer.set_quality(QualityTier::Medium);

        // Pre-skinned real program (green) and reproduction (red), in both
        // skinning modes, with runtime weight changes at a fixed time.
        let scene = blend_shape_quad_scene(real_material(vertex_spirv(), fragment_spirv()));
        let mut gpu = renderer.upload(&scene).unwrap();
        assert_eq!(gpu.blend_shape_names(0), vec!["cancel"]);
        assert_eq!(gpu.blend_shape_weight(0, 0), Some(0.0));
        for mode in [SkinningMode::Gpu, SkinningMode::Cpu] {
            renderer.set_skinning_mode(mode);
            // Weight 0: the pose alone, right of centre, in both paths.
            assert!(gpu.set_blend_shape_weight_by_name(0, "cancel", 0.0));
            let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
            assert!(
                centre(&pixels, 64, 64)[1] < 80,
                "real centre empty ({mode:?})"
            );
            assert!(
                sample(&pixels, 64, 56, 32)[1] > 150,
                "real right ({mode:?})"
            );
            renderer.set_real_shaders_enabled(false);
            let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
            assert!(
                centre(&pixels, 64, 64)[0] < 80,
                "repro centre empty ({mode:?})"
            );
            assert!(
                sample(&pixels, 64, 56, 32)[0] > 80,
                "repro right ({mode:?})"
            );
            // Weight 100: the morph cancels the pose, centred in both paths.
            assert!(gpu.set_blend_shape_weight(0, 0, 100.0));
            let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
            assert!(centre(&pixels, 64, 64)[0] > 80, "repro centre ({mode:?})");
            renderer.set_real_shaders_enabled(true);
            let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
            assert!(centre(&pixels, 64, 64)[1] > 150, "real centre ({mode:?})");
        }
        assert!(!gpu.set_blend_shape_weight(0, 1, 10.0));
        assert!(!gpu.set_blend_shape_weight_by_name(0, "missing", 10.0));

        // Shader-skinning real program: the morphed bind stream is what
        // its palette skins.
        let scene = blend_shape_quad_scene(skinning_material(skinning_vertex_spirv(0)));
        let mut gpu = renderer.upload(&scene).unwrap();
        renderer.set_skinning_mode(SkinningMode::Gpu);
        let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
        assert!(centre(&pixels, 64, 64)[1] < 80, "shader-skins centre empty");
        assert!(gpu.set_blend_shape_weight(0, 0, 100.0));
        let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
        assert!(
            centre(&pixels, 64, 64)[1] > 150,
            "shader-skins centre morphed"
        );
    }

    #[test]
    fn animated_blend_shape_weight_follows_the_clip_time() {
        let Ok(renderer) = Renderer::new() else {
            return;
        };
        renderer.set_quality(QualityTier::Medium);
        renderer.set_real_shaders_enabled(false);

        // The cancel shape driven by a clip curve: weight 0 at t=0 rising
        // linearly to 100 at t=1, so the quad moves from right-of-centre
        // (pose only) to centred (morph cancels the pose) as time passes,
        // and back when time rewinds — the dirty re-upload both ways.
        let mut scene = blend_shape_quad_scene(real_material(vertex_spirv(), fragment_spirv()));
        scene.meshes[0].animations = vec![Animation {
            name: "cancel".to_owned(),
            length: 1.0,
            tracks: Vec::new(),
            muscle_tracks: Vec::new(),
            root_track: None,
            blend_shape_tracks: vec![BlendShapeTrack {
                channel: 0,
                keys: vec![
                    BlendShapeKey {
                        time: 0.0,
                        coeff: [0.0, 0.0, 100.0, 0.0],
                    },
                    BlendShapeKey {
                        time: 1.0,
                        coeff: [0.0, 0.0, 0.0, 100.0],
                    },
                ],
            }],
        }];
        let gpu = renderer.upload(&scene).unwrap();
        assert_eq!(gpu.animation_length(), 1.0);
        for mode in [SkinningMode::Gpu, SkinningMode::Cpu] {
            renderer.set_skinning_mode(mode);
            let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
            assert_eq!(gpu.blend_shape_weight(0, 0), Some(0.0));
            assert!(
                centre(&pixels, 64, 64)[0] < 80,
                "centre empty at t=0 ({mode:?})"
            );
            assert!(
                sample(&pixels, 64, 56, 32)[0] > 80,
                "right at t=0 ({mode:?})"
            );
            let pixels = renderer.render(&gpu, &camera(), 1.0, 64, 64).unwrap();
            assert_eq!(gpu.blend_shape_weight(0, 0), Some(100.0));
            assert!(
                centre(&pixels, 64, 64)[0] > 80,
                "centre morphed at t=1 ({mode:?})"
            );
            // Rewinding time morphs back.
            let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
            assert_eq!(gpu.blend_shape_weight(0, 0), Some(0.0));
            assert!(
                centre(&pixels, 64, 64)[0] < 80,
                "centre empty again at t=0 ({mode:?})"
            );
        }
    }

    #[test]
    fn shader_skinning_program_uses_palette_and_blend_inputs() {
        let Ok(renderer) = Renderer::new() else {
            return;
        };
        renderer.set_quality(QualityTier::Medium);
        for (mode, label_part) in [(0u8, "uniform, 4 mat4"), (1, "storage, runtime mat4 array")] {
            let scene = skinned_quad_scene(skinning_material(skinning_vertex_spirv(mode)), 1);
            let gpu = renderer.upload(&scene).unwrap();
            let labels = renderer.material_route_labels(&gpu);
            assert!(
                labels[0].starts_with("[real] Body"),
                "mode {mode}: {labels:?}"
            );
            assert!(
                labels[0].contains("shader skins bind pose via palette unity_SkinBoneMatrices"),
                "mode {mode}: {labels:?}"
            );
            assert!(labels[0].contains(label_part), "mode {mode}: {labels:?}");
            for skinning in [SkinningMode::Gpu, SkinningMode::Cpu] {
                renderer.set_skinning_mode(skinning);
                let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
                assert_eq!(
                    renderer.last_stats().real_draw_calls,
                    1,
                    "mode {mode} {skinning:?}"
                );
                let centre = centre(&pixels, 64, 64);
                assert!(
                    centre[1] < 80,
                    "centre empty in pose (mode {mode}): {centre:?}"
                );
                let right = sample(&pixels, 64, 56, 32);
                assert!(
                    right[1] > 150,
                    "right green in pose (mode {mode}): {right:?}"
                );
            }
            renderer.set_skinning_mode(SkinningMode::Gpu);
            // The same program on a static mesh: unit weights and an
            // identity palette leave the quad centred.
            let scene = quad_scene(skinning_material(skinning_vertex_spirv(mode)));
            let gpu = renderer.upload(&scene).unwrap();
            let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
            assert_eq!(
                renderer.last_stats().real_draw_calls,
                1,
                "static mode {mode}"
            );
            assert!(
                centre(&pixels, 64, 64)[1] > 150,
                "static centre green (mode {mode})"
            );
        }
    }

    #[test]
    fn blend_inputs_without_palette_fall_back_with_a_reason() {
        let Ok(renderer) = Renderer::new() else {
            return;
        };
        renderer.set_quality(QualityTier::Medium);
        let scene = skinned_quad_scene(skinning_material(skinning_vertex_spirv(2)), 1);
        let gpu = renderer.upload(&scene).unwrap();
        let labels = renderer.material_route_labels(&gpu);
        assert!(labels[0].starts_with("[repro:Toon] Body"), "{labels:?}");
        assert!(
            labels[0].contains("no recognised bone palette"),
            "{labels:?}"
        );
        let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
        assert_eq!(renderer.last_stats().real_draw_calls, 0);
        // Reproduction still draws the mesh in pose (red, shifted right).
        let right = sample(&pixels, 64, 56, 32);
        assert!(right[0] > right[1], "repro red in pose: {right:?}");
        assert!(centre(&pixels, 64, 64)[0] < 80, "centre empty in pose");
    }

    #[test]
    fn mesh_over_palette_capacity_falls_back_with_a_reason() {
        let Ok(renderer) = Renderer::new() else {
            return;
        };
        renderer.set_quality(QualityTier::Medium);
        // The uniform palette holds 4 bones; this mesh has 5.
        let scene = skinned_quad_scene(skinning_material(skinning_vertex_spirv(0)), 5);
        let gpu = renderer.upload(&scene).unwrap();
        let labels = renderer.material_route_labels(&gpu);
        assert!(labels[0].starts_with("[real] Body"), "{labels:?}");
        assert!(
            labels[0].contains("over the palette capacity") && labels[0].contains("5 bones > 4"),
            "{labels:?}"
        );
        let pixels = renderer.render(&gpu, &camera(), 0.0, 64, 64).unwrap();
        assert_eq!(renderer.last_stats().real_draw_calls, 0);
        let right = sample(&pixels, 64, 56, 32);
        assert!(right[0] > right[1], "repro red in pose: {right:?}");
    }

    #[test]
    fn vertex_inputs_map_from_channels_names_and_locations() {
        let input = |location: u32, name: Option<&str>, components: u8| VertexInputInfo {
            location,
            name: name.map(str::to_owned),
            scalar: ScalarKind::Float,
            components,
        };
        // Channels win: location 5 reads TexCoord0.
        let (attrs, uses_uv2, _) =
            vertex_attributes(&[input(5, Some("in_NORMAL"), 2)], &[(4, 5)]).unwrap();
        assert!(!uses_uv2);
        assert_eq!(attrs[0][0].offset, 36);
        // Names next (player form has no channels).
        let (attrs, uses_uv2, _) = vertex_attributes(
            &[
                input(0, Some("in_POSITION0"), 4),
                input(1, Some("in_TEXCOORD1"), 2),
            ],
            &[],
        )
        .unwrap();
        assert!(uses_uv2);
        assert_eq!(attrs[0][0].format, wgpu::VertexFormat::Float32x3);
        assert_eq!(attrs[1][0].shader_location, 1);
        // Colour is not in the render stream.
        assert!(vertex_attributes(&[input(0, Some("in_COLOR0"), 4)], &[]).is_err());

        // Blend weight/index inputs map to the skin streams, by channel or
        // by name; indices keep the scalar kind the program declares.
        let skin_input = |location: u32, name: &str, scalar: ScalarKind| VertexInputInfo {
            location,
            name: Some(name.to_owned()),
            scalar,
            components: 4,
        };
        let (attrs, _, indices_float) = vertex_attributes(
            &[
                skin_input(2, "in_BLENDWEIGHT0", ScalarKind::Float),
                skin_input(3, "in_BLENDINDICES0", ScalarKind::Uint),
            ],
            &[],
        )
        .unwrap();
        assert!(!indices_float);
        assert_eq!(attrs[3][0].format, wgpu::VertexFormat::Float32x4);
        assert_eq!(attrs[3][0].shader_location, 2);
        assert_eq!(attrs[2][0].format, wgpu::VertexFormat::Uint32x4);
        assert_eq!(attrs[2][0].shader_location, 3);
        // Channels 12/13 without names, float indices.
        let (attrs, _, indices_float) = vertex_attributes(
            &[
                skin_input(6, "a", ScalarKind::Float),
                skin_input(7, "b", ScalarKind::Float),
            ],
            &[(12, 6), (13, 7)],
        )
        .unwrap();
        assert!(indices_float);
        assert_eq!(attrs[2][0].format, wgpu::VertexFormat::Float32x4);
        assert_eq!(attrs[3][0].shader_location, 6);
    }

    #[test]
    fn uniform_filling_writes_builtins_and_properties() {
        use crate::real_shaders::MemberInfo;
        let member = |name: &str, offset: u32, columns: u8| MemberInfo {
            name: Some(name.into()),
            offset,
            size: 16,
            scalar: ScalarKind::Float,
            components: 4,
            columns,
            array_len: 1,
            array_stride: 0,
        };
        let info = BindingInfo {
            group: 0,
            binding: 0,
            name: Some("UnityPerDraw".into()),
            kind: BindingKind::UniformBuffer,
            members: vec![
                member("unity_MatrixMVP", 0, 4),
                member("_Color", 64, 1),
                member("_MainTex_ST", 80, 1),
                member("_Unknown", 96, 1),
            ],
            size: 112,
            texture: None,
            sampler_comparison: false,
            visibility: 1,
        };
        let source = UniformSource {
            properties: vec![
                MaterialProperty {
                    name: "_Color".into(),
                    value: MaterialPropertyValue::Color([0.25, 0.5, 0.75, 1.0]),
                },
                MaterialProperty {
                    name: "_MainTex".into(),
                    value: MaterialPropertyValue::Texture {
                        index: None,
                        scale: [2.0, 3.0],
                        offset: [0.1, 0.2],
                        default_name: "white".into(),
                    },
                },
            ],
            ..Default::default()
        };
        let frame = FrameUniforms {
            view: View::from_view_projection([0.0, 0.0, 3.0], Mat4::identity().0),
            width: 64,
            height: 64,
            time: 0.0,
            delta: 1.0 / 60.0,
            key_dir: [0.0, -1.0, 0.0],
            key_color: [1.0, 1.0, 1.0],
            key_enabled: true,
            lights_pos: [[0.0; 4]; 8],
            lights_color: [[0.0; 4]; 8],
            lights_forward: [[0.0; 4]; 8],
            light_count: 0,
            fog_color: [0.0; 4],
            fog_params: [0.0; 4],
            ambient: [[0.0; 4]; 3],
        };
        let mut record = [0.0f32; 52];
        record[..16].copy_from_slice(&Mat4::identity().0);
        let draw = DrawUniforms::from_record(&record);
        let mut bytes = vec![0u8; 112];
        fill_block(&info, &source, &frame, &draw, None, &mut bytes);
        let floats: Vec<f32> = bytes
            .chunks(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        assert_eq!(floats[0], 1.0, "MVP identity column 0");
        assert_eq!(floats[5], 1.0, "MVP identity column 1");
        assert_eq!(&floats[16..20], &[0.25, 0.5, 0.75, 1.0], "_Color");
        assert_eq!(&floats[20..24], &[2.0, 3.0, 0.1, 0.2], "_MainTex_ST");
        assert_eq!(&floats[24..28], &[0.0; 4], "unknown stays zero");
    }

    #[test]
    fn palette_filling_writes_matrices_at_the_reflected_layout() {
        use crate::real_shaders::MemberInfo;
        let member = |name: &str, offset: u32, columns: u8, array_len: u32| MemberInfo {
            name: Some(name.into()),
            offset,
            size: 16,
            scalar: ScalarKind::Float,
            components: 4,
            columns,
            array_len,
            array_stride: if array_len > 1 { 64 } else { 0 },
        };
        let info = BindingInfo {
            group: 0,
            binding: 0,
            name: Some("UnityPerDraw".into()),
            kind: BindingKind::UniformBuffer,
            members: vec![
                member("unity_MatrixMVP", 0, 4, 1),
                member("unity_SkinBoneMatrices", 64, 4, 2),
            ],
            size: 192,
            texture: None,
            sampler_comparison: false,
            visibility: 1,
        };
        let palette = BonePalette {
            group: 0,
            binding: 0,
            storage: false,
            name: "unity_SkinBoneMatrices".into(),
            member_offset: 64,
            columns: 4,
            array_len: Some(2),
            array_stride: 64,
        };
        let source = UniformSource::default();
        let frame = FrameUniforms {
            view: View::from_view_projection([0.0, 0.0, 3.0], Mat4::identity().0),
            width: 64,
            height: 64,
            time: 0.0,
            delta: 1.0 / 60.0,
            key_dir: [0.0, -1.0, 0.0],
            key_color: [1.0, 1.0, 1.0],
            key_enabled: true,
            lights_pos: [[0.0; 4]; 8],
            lights_color: [[0.0; 4]; 8],
            lights_forward: [[0.0; 4]; 8],
            light_count: 0,
            fog_color: [0.0; 4],
            fog_params: [0.0; 4],
            ambient: [[0.0; 4]; 3],
        };
        let mut record = [0.0f32; 52];
        record[..16].copy_from_slice(&Mat4::identity().0);
        let draw = DrawUniforms::from_record(&record);
        // Bone 0 translates +x by 1.5, bone 1 is identity; a third matrix
        // over the fixed capacity must not be written.
        let mut bone0 = Mat4::identity().0;
        bone0[12] = 1.5;
        let matrices = [bone0, Mat4::identity().0, bone0];
        let mut bytes = vec![0u8; 192];
        fill_block(
            &info,
            &source,
            &frame,
            &draw,
            Some((&palette, &matrices)),
            &mut bytes,
        );
        let floats: Vec<f32> = bytes
            .chunks(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        assert_eq!(floats[16], 1.0, "palette bone 0 column 0");
        assert_eq!(floats[16 + 12], 1.5, "palette bone 0 translation");
        assert_eq!(floats[32], 1.0, "palette bone 1 column 0");
        assert_eq!(floats[32 + 12], 0.0, "palette bone 1 translation");
    }
}
