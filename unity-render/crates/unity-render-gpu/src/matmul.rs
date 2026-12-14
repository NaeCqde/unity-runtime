//! GPU tiled matmul compute (feature `matmul-gpu`).
//!
//! This is the [`unity_scene::matmul::Chip::Gpu`] execution path, and
//! also the stand-in execution for tensor-core shares on a discrete
//! GPU: wgpu exposes no cooperative-matrix (tensor core) operation,
//! so a `tensor` share assigned to the discrete GPU runs this tiled
//! compute kernel on that GPU and reports `executed_on: Gpu` — the
//! work really runs on the discrete GPU, just not on its matrix
//! units. A host with a real tensor-core library supplies it through
//! [`unity_scene::matmul::MatmulProvider`] instead.

use unity_scene::matmul::{Chip, MatmulProvider};

const WGSL: &str = r#"
struct Params { m: u32, k: u32, n: u32, _pad: u32 }
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> a: array<f32>;
@group(0) @binding(2) var<storage, read> b: array<f32>;
@group(0) @binding(3) var<storage, read_write> out: array<f32>;

const TILE: u32 = 16u;
var<workgroup> ta: array<array<f32, 16>, 16>;
var<workgroup> tb: array<array<f32, 16>, 16>;

@compute @workgroup_size(16, 16)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let row = wg.y * TILE + lid.y;
    let col = wg.x * TILE + lid.x;
    var sum = 0.0;
    for (var t = 0u; t < params.k; t += TILE) {
        let ak = t + lid.x;
        ta[lid.y][lid.x] = select(0.0, a[row * params.k + ak], row < params.m && ak < params.k);
        let bk = t + lid.y;
        tb[lid.y][lid.x] = select(0.0, b[bk * params.n + col], bk < params.k && col < params.n);
        workgroupBarrier();
        for (var i = 0u; i < TILE; i++) {
            sum += ta[lid.y][i] * tb[i][lid.x];
        }
        workgroupBarrier();
    }
    if (row < params.m && col < params.n) {
        out[row * params.n + col] = sum;
    }
}
"#;

/// A wgpu device+queue as a matmul provider for one chip label
/// (`Gpu`, or `Tensor` when the device is the discrete GPU and the
/// share was assigned to its tensor cores).
pub struct GpuMatmulProvider {
    device: wgpu::Device,
    queue: wgpu::Queue,
    chip: Chip,
}

impl GpuMatmulProvider {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, chip: Chip) -> Self {
        Self {
            device,
            queue,
            chip,
        }
    }

    /// Open the adapter `selector` names and build a provider for it.
    /// `None` when no adapter matches / device creation fails; the
    /// caller then lets shares fall back, reported in the outcome.
    pub fn open(selector: &crate::GpuDeviceSelector, chip: Chip) -> Option<Self> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapters = crate::gpu_devices::enumerate_adapters(&instance);
        let infos = crate::list_gpu_adapters();
        let (index, _warning) = crate::resolve_adapter_index(&infos, selector);
        let index = index?;
        let adapter = adapters.into_iter().nth(index)?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
        Some(Self::new(device, queue, chip))
    }
}

impl MatmulProvider for GpuMatmulProvider {
    fn chip(&self) -> Chip {
        self.chip
    }

    fn matmul(&self, a: &[f32], b: &[f32], m: usize, k: usize, n: usize, out: &mut [f32]) -> bool {
        use wgpu::util::DeviceExt;
        if m == 0 || k == 0 || n == 0 {
            return true;
        }
        let device = &self.device;
        let params = [m as u32, k as u32, n as u32, 0];
        let params_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("matmul params"),
            contents: bytemuck::cast_slice(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let a_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("matmul a"),
            contents: bytemuck::cast_slice(a),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let b_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("matmul b"),
            contents: bytemuck::cast_slice(b),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let out_size = (m * n * 4) as u64;
        let out_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("matmul out"),
            size: out_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("matmul staging"),
            size: out_size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("matmul"),
            source: wgpu::ShaderSource::Wgsl(WGSL.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("matmul"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("matmul"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: a_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: b_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: out_buf.as_entire_binding(),
                },
            ],
        });
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("matmul"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups((n as u32).div_ceil(16), (m as u32).div_ceil(16), 1);
        }
        encoder.copy_buffer_to_buffer(&out_buf, 0, &staging, 0, out_size);
        self.queue.submit([encoder.finish()]);
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        if device.poll(wgpu::PollType::wait_indefinitely()).is_err() {
            return false;
        }
        match rx.recv() {
            Ok(Ok(())) => {}
            _ => return false,
        }
        let Ok(data) = slice.get_mapped_range() else {
            return false;
        };
        out[..m * n].copy_from_slice(bytemuck::cast_slice(&data));
        drop(data);
        staging.unmap();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unity_scene::matmul::{matmul_assigned, Assignment};

    #[test]
    fn gpu_matmul_matches_cpu_when_adapter_exists() {
        let Some(provider) = GpuMatmulProvider::open(&crate::GpuDeviceSelector::Auto, Chip::Gpu)
        else {
            return; // headless CI without an adapter: nothing to check
        };
        let (m, k, n) = (33, 17, 19);
        let a: Vec<f32> = (0..m * k).map(|i| (i % 13) as f32 * 0.5 - 3.0).collect();
        let b: Vec<f32> = (0..k * n).map(|i| (i % 7) as f32 - 2.0).collect();
        let assignment = Assignment::parse("gpu@60+cpu@40").unwrap();
        let (out, outcomes) = matmul_assigned(&a, &b, m, k, n, &assignment, &[&provider]);
        let (expect, _) = matmul_assigned(&a, &b, m, k, n, &Assignment::single(Chip::Cpu), &[]);
        for (got, want) in out.iter().zip(&expect) {
            assert!((got - want).abs() < 1e-3, "{got} vs {want}");
        }
        assert_eq!(outcomes[0].executed_on, Chip::Gpu);
    }
}
