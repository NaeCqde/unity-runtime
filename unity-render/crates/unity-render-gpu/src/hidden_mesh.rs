//! GPU backend for hidden-mesh closing, plus backend selection.
//!
//! The visibility determination (escape rays per triangle against every
//! occluder triangle) is embarrassingly parallel: each triangle's verdict
//! is independent, with early exit on the first escaping ray. For large
//! avatars (tens of thousands of triangles against a similar occluder
//! count) a wgpu compute pass is much faster than the CPU loop; for small
//! meshes the CPU wins because device creation, upload and readback
//! dominate. [`HiddenMeshBackend::Auto`] picks by problem size.
//!
//! # Why not the NPU?
//!
//! NPUs (Apple Neural Engine, Intel/AMD AI engines, Qualcomm Hexagon) are
//! built for dense tensor math: fixed-shape matrix multiply-accumulate for
//! ML inference, reached through CoreML / DirectML / ONNX Runtime. Ray
//! casting is the opposite shape of work — irregular branching, data-
//! dependent early exit, pointer-chasing over triangle lists — and none of
//! those runtimes expose a general compute kernel an NPU would run this
//! on. Reformulating visibility as a dense tensor problem would waste
//! more time padding and transferring than it saves. So
//! [`HiddenMeshBackend::Npu`] exists as an explicit option for API
//! completeness, but it honestly falls back to the CPU with a warning in
//! the outcome; it never pretends to run on an NPU. If a future runtime
//! exposes suitable kernels, this is the seam to implement it behind.

#[cfg(any(feature = "backend-gpu", not(feature = "backend-cpu")))]
use anyhow::{Context, Result};
#[cfg(any(feature = "backend-cpu", not(feature = "backend-gpu")))]
use unity_render_core::lightweight::close_hidden_mesh;
#[cfg(all(
    any(feature = "backend-cpu", not(feature = "backend-gpu")),
    any(feature = "backend-gpu", not(feature = "backend-cpu"))
))]
use unity_render_core::lightweight::compute_hidden_mesh_visibility_cpu;
#[cfg(any(feature = "backend-gpu", not(feature = "backend-cpu")))]
use unity_render_core::lightweight::{
    close_hidden_mesh_with_visibility, HiddenMeshVisibilityProblem,
};
use unity_render_core::lightweight::{
    hidden_mesh_visibility_problem, HiddenMeshCloseOptions, HiddenMeshCloseStats,
};
use unity_render_core::model::RenderMesh;
#[cfg(any(feature = "backend-gpu", not(feature = "backend-cpu")))]
use wgpu::util::DeviceExt;

use crate::gpu_devices::GpuDeviceSelector;
#[cfg(any(feature = "backend-gpu", not(feature = "backend-cpu")))]
use crate::gpu_devices::{
    adapter_info, dual_adapter_indices, dual_preset_weight, enumerate_adapters,
    resolve_adapter_index, split_ranges, DUAL_PRESET_DGPU_WEIGHT,
};

/// Whether the CPU ray loop is compiled in (`backend-cpu`, or neither
/// backend feature). A CPU-only build has no GPU compute code; a
/// GPU-only build has no CPU ray loop. Requests for an excluded
/// backend fall back to the compiled one with a warning.
pub const CPU_BACKEND_COMPILED: bool =
    cfg!(any(feature = "backend-cpu", not(feature = "backend-gpu")));
/// Whether the GPU compute path is compiled in (`backend-gpu`, or
/// neither backend feature).
pub const GPU_BACKEND_COMPILED: bool =
    cfg!(any(feature = "backend-gpu", not(feature = "backend-cpu")));

/// Which engine runs the visibility determination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HiddenMeshBackend {
    /// The CPU loop in `unity-render-core`.
    Cpu,
    /// A wgpu compute pass; falls back to the CPU (with a warning in the
    /// outcome) when no usable adapter exists.
    Gpu,
    /// GPU for large problems, CPU for small ones (see module docs).
    #[default]
    Auto,
    /// Requested NPU execution. Not viable for ray casting (see module
    /// docs): falls back to the CPU with a warning, never faked.
    Npu,
}

/// What a backend run did, including any fallback that happened.
#[derive(Debug, Clone)]
pub struct HiddenMeshBackendOutcome {
    pub stats: HiddenMeshCloseStats,
    /// The backend that actually ran (`Cpu` or `Gpu`).
    pub backend_used: HiddenMeshBackend,
    /// GPU adapters that ran chunks, by description; empty on CPU.
    /// Two entries mean the work was split across both GPUs.
    pub devices_used: Vec<String>,
    /// Set when the requested backend fell back, saying why.
    pub warning: Option<String>,
}

/// Problem size (target triangles × occluder triangles) above which
/// [`HiddenMeshBackend::Auto`] chooses the GPU. Below it, upload/readback
/// and device setup cost more than the CPU loop saves.
const AUTO_GPU_MIN_WORK: u64 = 4_000_000;

/// Close hidden triangles of `mesh` (see
/// `unity_render_core::lightweight::close_hidden_mesh`) with the chosen
/// backend for the visibility determination. Margin dilation, boundary
/// capping and vertex compaction always run on the CPU; only the ray
/// casting moves.
pub fn close_hidden_mesh_with_backend(
    mesh: &mut RenderMesh,
    occluders: &[&RenderMesh],
    options: HiddenMeshCloseOptions,
    backend: HiddenMeshBackend,
) -> HiddenMeshBackendOutcome {
    close_hidden_mesh_with_devices(mesh, occluders, options, backend, &[])
}

/// Like [`close_hidden_mesh_with_backend`], with explicit GPU device
/// assignment. An empty `devices` (or `[Dual]`) is the `dual` ratio
/// preset — `gpu:dgpu@74+gpu:igpu@26` — splitting the ray casting
/// across discrete + integrated GPUs concurrently when both exist;
/// one selector pins the work to that device (background compute on
/// the iGPU while the dGPU renders, say); several selectors split
/// across exactly those, in proportion to estimated throughput. A
/// selector matching nothing falls back with a warning; one GPU
/// total is the plain single-device path. For explicit proportions
/// use [`close_hidden_mesh_with_weighted_devices`].
pub fn close_hidden_mesh_with_devices(
    mesh: &mut RenderMesh,
    occluders: &[&RenderMesh],
    options: HiddenMeshCloseOptions,
    backend: HiddenMeshBackend,
    devices: &[GpuDeviceSelector],
) -> HiddenMeshBackendOutcome {
    // Empty means the dual preset; the preset expands into its
    // weighted shares during adapter resolution below, where the
    // actual discrete/integrated pair is known.
    let weighted: Vec<(GpuDeviceSelector, Option<f64>)> = if devices.is_empty() {
        vec![(GpuDeviceSelector::Dual, None)]
    } else {
        devices
            .iter()
            .map(|selector| (selector.clone(), None))
            .collect()
    };
    close_hidden_mesh_weighted(mesh, occluders, options, backend, &weighted)
}

/// Like [`close_hidden_mesh_with_devices`], with explicit share
/// weights per device — the general form the `dual` preset expands
/// to (`[(Discrete, 74.0), (Integrated, 26.0)]`). An empty list is
/// that preset. Weights are relative; rows divide in proportion.
pub fn close_hidden_mesh_with_weighted_devices(
    mesh: &mut RenderMesh,
    occluders: &[&RenderMesh],
    options: HiddenMeshCloseOptions,
    backend: HiddenMeshBackend,
    devices: &[(GpuDeviceSelector, f64)],
) -> HiddenMeshBackendOutcome {
    let weighted: Vec<(GpuDeviceSelector, Option<f64>)> = if devices.is_empty() {
        vec![(GpuDeviceSelector::Dual, None)]
    } else {
        devices
            .iter()
            .map(|(selector, weight)| (selector.clone(), Some(*weight)))
            .collect()
    };
    close_hidden_mesh_weighted(mesh, occluders, options, backend, &weighted)
}

#[allow(unused_variables)] // devices/want_gpu unused in a CPU-only build
#[allow(clippy::needless_return)] // cfg branches: the CPU return is load-bearing in GPU-only builds
fn close_hidden_mesh_weighted(
    mesh: &mut RenderMesh,
    occluders: &[&RenderMesh],
    options: HiddenMeshCloseOptions,
    backend: HiddenMeshBackend,
    devices: &[(GpuDeviceSelector, Option<f64>)],
) -> HiddenMeshBackendOutcome {
    let problem = hidden_mesh_visibility_problem(mesh, occluders, options);
    let work = problem.target_triangles.len() as u64 * problem.occluder_triangles.len() as u64;
    let want_gpu = match backend {
        HiddenMeshBackend::Cpu => false,
        HiddenMeshBackend::Gpu => true,
        HiddenMeshBackend::Auto => work >= AUTO_GPU_MIN_WORK,
        HiddenMeshBackend::Npu => false,
    };
    // Run on the GPU when wanted and compiled in; in a GPU-only build
    // every request lands here (CPU/NPU/Auto-small included), with a
    // warning when the request named something else.
    #[cfg(any(feature = "backend-gpu", not(feature = "backend-cpu")))]
    if want_gpu || !CPU_BACKEND_COMPILED {
        let excluded_warning = (!want_gpu).then(|| {
            format!(
                "{backend:?} backend is not compiled into this build \
                 (GPU-only); ran on GPU instead"
            )
        });
        match compute_visibility_gpu_distributed(&problem, devices) {
            Ok((visible, devices_used, warning)) => {
                let stats = close_hidden_mesh_with_visibility(mesh, occluders, options, &visible);
                return HiddenMeshBackendOutcome {
                    stats,
                    backend_used: HiddenMeshBackend::Gpu,
                    devices_used,
                    warning: warning.or(excluded_warning),
                };
            }
            Err(e) => {
                #[cfg(any(feature = "backend-cpu", not(feature = "backend-gpu")))]
                {
                    let visible = compute_hidden_mesh_visibility_cpu(&problem);
                    let stats =
                        close_hidden_mesh_with_visibility(mesh, occluders, options, &visible);
                    return HiddenMeshBackendOutcome {
                        stats,
                        backend_used: HiddenMeshBackend::Cpu,
                        devices_used: Vec::new(),
                        warning: Some(format!("GPU backend unavailable ({e:#}); ran on CPU")),
                    };
                }
                #[cfg(not(any(feature = "backend-cpu", not(feature = "backend-gpu"))))]
                {
                    // GPU-only build and no usable adapter: leave the
                    // mesh untouched rather than linking the CPU loop.
                    return HiddenMeshBackendOutcome {
                        stats: HiddenMeshCloseStats {
                            triangles_before: problem.target_triangles.len(),
                            triangles_after: problem.target_triangles.len(),
                            vertices_before: mesh.vertex_count as usize,
                            vertices_after: mesh.vertex_count as usize,
                            ..Default::default()
                        },
                        backend_used: HiddenMeshBackend::Gpu,
                        devices_used: Vec::new(),
                        warning: Some(format!(
                            "GPU backend unavailable ({e:#}) and no CPU backend \
                             is compiled into this build; mesh left unchanged"
                        )),
                    };
                }
            }
        }
    }
    // CPU path: requested, Auto-small, NPU fallback, or a CPU-only
    // build where a GPU request falls back with a warning.
    #[cfg(any(feature = "backend-cpu", not(feature = "backend-gpu")))]
    {
        let warning = match backend {
            HiddenMeshBackend::Npu => Some(
                "NPU backend is not viable for irregular ray casting (NPUs run dense \
                 tensor inference via CoreML/DirectML/ONNX, with no general compute \
                 kernel for this); ran on CPU instead"
                    .to_string(),
            ),
            HiddenMeshBackend::Gpu if !GPU_BACKEND_COMPILED => Some(
                "GPU backend is not compiled into this build (CPU-only); ran on CPU instead"
                    .to_string(),
            ),
            _ => None,
        };
        let stats = close_hidden_mesh(mesh, occluders, options);
        return HiddenMeshBackendOutcome {
            stats,
            backend_used: HiddenMeshBackend::Cpu,
            devices_used: Vec::new(),
            warning,
        };
    }
    #[cfg(not(any(feature = "backend-cpu", not(feature = "backend-gpu"))))]
    unreachable!("GPU-only build returns from the GPU branch above")
}

#[cfg(any(feature = "backend-gpu", not(feature = "backend-cpu")))]
const SHADER: &str = r#"
struct Params {
    tri_count: u32,
    occ_count: u32,
    dir_count: u32,
    self_occluder: i32,
    epsilon: f32,
    tri_offset: u32,
    _pad1: u32,
    _pad2: u32,
}
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> target_pos: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> target_tris: array<vec4<u32>>;
@group(0) @binding(3) var<storage, read> occ_pos: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read> occ_tags: array<vec2<u32>>;
@group(0) @binding(5) var<storage, read> dirs: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read_write> visible_out: array<u32>;

fn ray_hits(origin: vec3<f32>, dir: vec3<f32>, a: vec3<f32>, b: vec3<f32>, c: vec3<f32>) -> bool {
    let e1 = b - a;
    let e2 = c - a;
    let p = cross(dir, e2);
    let det = dot(e1, p);
    if (abs(det) < 1e-12) { return false; }
    let inv = 1.0 / det;
    let t = origin - a;
    let u = dot(t, p) * inv;
    if (u < 0.0 || u > 1.0) { return false; }
    let q = cross(t, e1);
    let v = dot(dir, q) * inv;
    if (v < 0.0 || u + v > 1.0) { return false; }
    return dot(e2, q) * inv > 0.0;
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let ti = gid.x + params.tri_offset;
    if (ti >= params.tri_count) { return; }
    let tri = target_tris[ti];
    let a = target_pos[tri.x].xyz;
    let b = target_pos[tri.y].xyz;
    let c = target_pos[tri.z].xyz;
    let centroid = (a + b + c) / 3.0;
    var samples: array<vec3<f32>, 4>;
    samples[0] = centroid;
    samples[1] = (a * 2.0 + centroid) / 3.0;
    samples[2] = (b * 2.0 + centroid) / 3.0;
    samples[3] = (c * 2.0 + centroid) / 3.0;
    var visible = 0u;
    for (var s = 0u; s < 4u && visible == 0u; s++) {
        for (var d = 0u; d < params.dir_count && visible == 0u; d++) {
            let dir = dirs[d].xyz;
            let origin = samples[s] + dir * params.epsilon;
            var blocked = false;
            for (var o = 0u; o < params.occ_count; o++) {
                let tag = occ_tags[o];
                if (params.self_occluder >= 0 && i32(tag.x) == params.self_occluder && tag.y == ti) {
                    continue;
                }
                if (ray_hits(origin, dir,
                        occ_pos[o * 3u].xyz, occ_pos[o * 3u + 1u].xyz, occ_pos[o * 3u + 2u].xyz)) {
                    blocked = true;
                    break;
                }
            }
            if (!blocked) { visible = 1u; }
        }
    }
    visible_out[ti - params.tri_offset] = visible;
}
"#;

/// Run the visibility determination on the GPU. Brute force over occluder
/// triangles with early exit, mirroring the CPU semantics exactly (same
/// sample points, directions, epsilon and self-occlusion exemption).
#[cfg(all(test, any(feature = "backend-gpu", not(feature = "backend-cpu"))))]
fn compute_visibility_gpu(problem: &HiddenMeshVisibilityProblem) -> Result<Vec<bool>> {
    Ok(compute_visibility_gpu_distributed(problem, &[])?.0)
}

/// Split the target triangles across the selected adapters and run the
/// chunks concurrently, one thread per device. `devices` are weighted
/// shares (the `dual` preset arrives already expanded to
/// dgpu@74+igpu@26); a `None` weight means estimated throughput.
/// Empty means the dual preset. Returns the merged visibility, the
/// devices that ran, and any fallback warning.
#[cfg(any(feature = "backend-gpu", not(feature = "backend-cpu")))]
fn compute_visibility_gpu_distributed(
    problem: &HiddenMeshVisibilityProblem,
    devices: &[(GpuDeviceSelector, Option<f64>)],
) -> Result<(Vec<bool>, Vec<String>, Option<String>)> {
    let tri_count = problem.target_triangles.len();
    if tri_count == 0 {
        return Ok((Vec::new(), Vec::new(), None));
    }
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapters = enumerate_adapters(&instance);
    if adapters.is_empty() {
        anyhow::bail!("no usable GPU adapter");
    }
    let infos: Vec<_> = adapters
        .iter()
        .enumerate()
        .map(|(index, adapter)| adapter_info(index, adapter))
        .collect();
    let mut warnings: Vec<String> = Vec::new();
    // Resolve weighted shares to adapters. A `Dual` share expands to
    // its ratio preset over whichever adapters dual picks (discrete +
    // integrated when both exist); duplicate adapters merge weights.
    let shares: Vec<(GpuDeviceSelector, Option<f64>)> = if devices.is_empty() {
        vec![(GpuDeviceSelector::Dual, None)]
    } else {
        devices.to_vec()
    };
    let mut picked: Vec<(usize, f64)> = Vec::new();
    let add_share = |picked: &mut Vec<(usize, f64)>, index: usize, weight: f64| {
        if let Some(existing) = picked.iter_mut().find(|(i, _)| *i == index) {
            existing.1 += weight;
        } else {
            picked.push((index, weight));
        }
    };
    for (selector, weight) in &shares {
        if *selector == GpuDeviceSelector::Dual {
            // Preset over the dual adapter pair, scaled by the
            // share's own weight when one was given.
            let scale = weight.map(|w| w / 100.0).unwrap_or(1.0);
            for index in dual_adapter_indices(&infos) {
                let w = dual_preset_weight(infos[index].kind) * scale;
                add_share(&mut picked, index, w);
            }
            continue;
        }
        let (index, warning) = resolve_adapter_index(&infos, selector);
        if let Some(warning) = warning {
            warnings.push(warning);
        }
        if let Some(index) = index {
            // Unweighted shares use estimated throughput, scaled onto
            // the preset's percent scale so mixed lists stay sane.
            let w = weight
                .unwrap_or_else(|| infos[index].kind.estimated_weight() * DUAL_PRESET_DGPU_WEIGHT);
            add_share(&mut picked, index, w);
        }
    }
    if picked.is_empty() {
        anyhow::bail!("no usable GPU adapter");
    }
    let indices: Vec<usize> = picked.iter().map(|(index, _)| *index).collect();
    // One device, or too little work to split: plain single-device run.
    if indices.len() == 1 || tri_count < 512 {
        let index = indices[0];
        let visible = compute_visibility_gpu_chunk(&adapters[index], problem, 0..tri_count)?;
        return Ok((
            visible,
            vec![infos[index].describe()],
            (!warnings.is_empty()).then(|| warnings.join("; ")),
        ));
    }
    let weights: Vec<f64> = picked.iter().map(|(_, weight)| *weight).collect();
    let ranges = split_ranges(tri_count, &weights);
    let chunks: Vec<(usize, std::ops::Range<usize>)> = indices
        .iter()
        .copied()
        .zip(ranges)
        .filter(|(_, range)| !range.is_empty())
        .collect();
    let results: Vec<Result<(std::ops::Range<usize>, Vec<bool>)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = chunks
            .iter()
            .map(|(index, range)| {
                let adapter = adapters[*index].clone();
                let range = range.clone();
                scope.spawn(move || {
                    let visible = compute_visibility_gpu_chunk(&adapter, problem, range.clone())?;
                    Ok((range, visible))
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .map_err(|_| anyhow::anyhow!("GPU worker thread panicked"))?
            })
            .collect()
    });
    let mut visible = vec![false; tri_count];
    let mut devices_used = Vec::new();
    for ((index, _), result) in chunks.iter().zip(results) {
        let (range, chunk) = result?;
        visible[range].copy_from_slice(&chunk);
        devices_used.push(infos[*index].describe());
    }
    Ok((
        visible,
        devices_used,
        (!warnings.is_empty()).then(|| warnings.join("; ")),
    ))
}

/// Run one chunk of target triangles on one adapter.
#[cfg(any(feature = "backend-gpu", not(feature = "backend-cpu")))]
fn compute_visibility_gpu_chunk(
    adapter: &wgpu::Adapter,
    problem: &HiddenMeshVisibilityProblem,
    range: std::ops::Range<usize>,
) -> Result<Vec<bool>> {
    let tri_count = range.len();
    if tri_count == 0 {
        return Ok(Vec::new());
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("hidden-mesh-close"),
        required_features: wgpu::Features::empty(),
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .context("request GPU device")?;

    let vec4s = |pts: &[[f32; 3]]| -> Vec<[f32; 4]> {
        pts.iter().map(|p| [p[0], p[1], p[2], 0.0]).collect()
    };
    let target_pos = vec4s(&problem.target_positions);
    let target_tris: Vec<[u32; 4]> = problem
        .target_triangles
        .iter()
        .map(|t| [t[0], t[1], t[2], 0])
        .collect();
    let occ_flat: Vec<[f32; 3]> = problem
        .occluder_triangles
        .iter()
        .flat_map(|t| t.iter().copied())
        .collect();
    let occ_pos = vec4s(&occ_flat);
    let occ_tags: Vec<[u32; 2]> = problem
        .occluder_tags
        .iter()
        .map(|&(oi, ti)| [oi as u32, ti as u32])
        .collect();
    let dirs = vec4s(&problem.directions);
    // Storage buffers must be non-empty; pad with one dummy element.
    let occ_pos = if occ_pos.is_empty() {
        vec![[0.0; 4]]
    } else {
        occ_pos
    };
    let occ_tags = if occ_tags.is_empty() {
        vec![[0; 2]]
    } else {
        occ_tags
    };
    let params: [u32; 8] = [
        problem.target_triangles.len() as u32,
        problem.occluder_triangles.len() as u32,
        problem.directions.len() as u32,
        problem.self_occluder.map(|i| i as u32).unwrap_or(u32::MAX),
        problem.epsilon.to_bits(),
        range.start as u32,
        0,
        0,
    ];

    let storage = |label: &str, bytes: &[u8]| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytes,
            usage: wgpu::BufferUsages::STORAGE,
        })
    };
    let params_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("hidden-mesh-params"),
        contents: bytemuck::cast_slice(&params),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let target_pos_buf = storage("hidden-mesh-target-pos", bytemuck::cast_slice(&target_pos));
    let target_tris_buf = storage(
        "hidden-mesh-target-tris",
        bytemuck::cast_slice(&target_tris),
    );
    let occ_pos_buf = storage("hidden-mesh-occ-pos", bytemuck::cast_slice(&occ_pos));
    let occ_tags_buf = storage("hidden-mesh-occ-tags", bytemuck::cast_slice(&occ_tags));
    let dirs_buf = storage("hidden-mesh-dirs", bytemuck::cast_slice(&dirs));
    let out_size = (tri_count * 4) as u64;
    let out_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("hidden-mesh-visible"),
        size: out_size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("hidden-mesh-readback"),
        size: out_size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("hidden-mesh-close"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("hidden-mesh-close"),
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("hidden-mesh-close"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: target_pos_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: target_tris_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: occ_pos_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: occ_tags_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: dirs_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: out_buf.as_entire_binding(),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("hidden-mesh-close"),
    });
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("hidden-mesh-close"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups((tri_count as u32).div_ceil(64), 1, 1);
    }
    encoder.copy_buffer_to_buffer(&out_buf, 0, &staging, 0, out_size);
    queue.submit([encoder.finish()]);
    let slice = staging.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| anyhow::anyhow!("GPU poll failed: {e:?}"))?;
    rx.recv()
        .context("GPU readback channel closed")?
        .map_err(|e| anyhow::anyhow!("GPU readback map failed: {e:?}"))?;
    let data = slice
        .get_mapped_range()
        .map_err(|e| anyhow::anyhow!("GPU mapped range failed: {e:?}"))?;
    let flags: &[u32] = bytemuck::cast_slice(&data);
    Ok(flags.iter().map(|&f| f != 0).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use unity_render_core::model::SubMesh;

    fn box_mesh(half: f32) -> RenderMesh {
        let p: [[f32; 3]; 8] = [
            [-half, -half, -half],
            [half, -half, -half],
            [half, half, -half],
            [-half, half, -half],
            [-half, -half, half],
            [half, -half, half],
            [half, half, half],
            [-half, half, half],
        ];
        let idx: [u32; 36] = [
            0, 1, 2, 0, 2, 3, 4, 6, 5, 4, 7, 6, 0, 4, 5, 0, 5, 1, 2, 6, 7, 2, 7, 3, 0, 3, 7, 0, 7,
            4, 1, 5, 6, 1, 6, 2,
        ];
        let mut vertex_data = Vec::new();
        for v in p {
            vertex_data
                .extend_from_slice(&[v[0], v[1], v[2], 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
        }
        RenderMesh {
            vertex_count: 8,
            vertex_data,
            indices: idx.to_vec(),
            submeshes: vec![SubMesh {
                index_start: 0,
                index_count: 36,
                material: 0,
            }],
            ..Default::default()
        }
    }

    #[cfg(all(
        any(feature = "backend-cpu", not(feature = "backend-gpu")),
        any(feature = "backend-gpu", not(feature = "backend-cpu"))
    ))]
    #[test]
    fn gpu_visibility_matches_cpu_when_adapter_exists() {
        let outer = box_mesh(2.0);
        let inner = box_mesh(0.5);
        let options = HiddenMeshCloseOptions::default();
        let problem = hidden_mesh_visibility_problem(&inner, &[&outer], options);
        let cpu = compute_hidden_mesh_visibility_cpu(&problem);
        match compute_visibility_gpu(&problem) {
            Ok(gpu) => assert_eq!(gpu, cpu, "GPU/CPU visibility parity"),
            Err(e) => eprintln!("skipping GPU parity test, no adapter: {e:#}"),
        }
    }

    #[cfg(any(feature = "backend-cpu", not(feature = "backend-gpu")))]
    #[test]
    fn npu_backend_falls_back_to_cpu_with_warning() {
        let outer = box_mesh(2.0);
        let mut inner = box_mesh(0.5);
        let outcome = close_hidden_mesh_with_backend(
            &mut inner,
            &[&outer],
            HiddenMeshCloseOptions::default(),
            HiddenMeshBackend::Npu,
        );
        assert_eq!(outcome.backend_used, HiddenMeshBackend::Cpu);
        assert!(outcome.warning.is_some());
        assert_eq!(outcome.stats.triangles_after, 0);
    }

    #[cfg(any(feature = "backend-cpu", not(feature = "backend-gpu")))]
    #[test]
    fn auto_backend_small_problem_uses_cpu() {
        let outer = box_mesh(2.0);
        let mut inner = box_mesh(0.5);
        let outcome = close_hidden_mesh_with_backend(
            &mut inner,
            &[&outer],
            HiddenMeshCloseOptions::default(),
            HiddenMeshBackend::Auto,
        );
        assert_eq!(outcome.backend_used, HiddenMeshBackend::Cpu);
        assert_eq!(outcome.stats.triangles_removed, 12);
    }
}
