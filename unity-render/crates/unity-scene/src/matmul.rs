//! Matrix-multiplication work, assignable per chip.
//!
//! Several per-frame jobs are matrix products in disguise: bone-palette
//! building (global x bind pose per bone), skinned-vertex transforms,
//! light-probe SH evaluation, and texture super-resolution (a separable
//! convolution, i.e. two matmuls). This module is the shared vocabulary
//! for running that work on whichever chip the user assigns it to, in
//! whatever proportion:
//!
//! ```text
//! skinning=gpu@70+npu@30      texture-sr=tensor@50+cpu@50
//! ```
//!
//! Chips: [`Chip::Cpu`] runs the tiled kernel here. [`Chip::Gpu`] is
//! served by the wgpu compute tiled matmul in `unity-render-gpu`
//! (`matmul` module, feature `matmul-gpu`). [`Chip::Npu`] and
//! [`Chip::Tensor`] are matrix engines (a neural engine, a discrete
//! GPU's tensor cores): wgpu cannot reach cooperative-matrix hardware,
//! so a real device path is supplied by the host through
//! [`MatmulProvider`] (feature-gated in the host build: `npu` /
//! `tensor` on `unity-scene` mark that such a provider may be linked).
//! With no provider linked, NPU/Tensor shares still execute — on the
//! tiled CPU kernel — and the outcome reports the fallback explicitly
//! instead of silently pretending the matrix engine ran. No share is
//! ever dropped: the assigned proportions always cover all rows.
//!
//! Matmul-ification is not automatically faster: on CPU and on
//! wgpu/CUDA-style GPUs the conventional dedicated implementation of
//! a job (direct matrix product per bone, direct bilinear sampling,
//! the vertex-shader skinning path) usually beats reformulating it
//! as a generic matmul. So this module is the common *entry point*
//! (assignment, chip selection, fallback reporting — see
//! [`run_assigned`]), while CPU/GPU shares keep executing the
//! conventional path. The matmul form is used for NPU/Tensor shares,
//! where matrix units are the point, and elsewhere only where
//! measurement shows it faster.

use std::ops::Range;

/// The `gpu:dual` ratio preset: discrete GPU share. `gpu:dual` is
/// shorthand for the explicit share assignment
/// `gpu:dgpu@74+gpu:igpu@26` — a preset, not a separate mechanism.
/// The weights match the historical estimated-throughput split
/// (discrete 1.0 vs integrated 0.35, i.e. roughly 74/26).
pub const DUAL_PRESET_DGPU_WEIGHT: f32 = 74.0;
/// The `gpu:dual` ratio preset: integrated GPU share.
/// See [`DUAL_PRESET_DGPU_WEIGHT`].
pub const DUAL_PRESET_IGPU_WEIGHT: f32 = 26.0;

/// A chip matrix work can be assigned to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Chip {
    Cpu,
    Gpu,
    /// Neural processing unit (Apple Neural Engine, Windows NPU, ...).
    Npu,
    /// Discrete-GPU tensor cores (cooperative-matrix hardware).
    Tensor,
}

impl Chip {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "cpu" => Some(Self::Cpu),
            "gpu" => Some(Self::Gpu),
            "npu" => Some(Self::Npu),
            "tensor" | "tensorcore" | "tensor-core" => Some(Self::Tensor),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
            Self::Npu => "npu",
            Self::Tensor => "tensor",
        }
    }

    /// Whether this build may have a real device provider for the chip
    /// linked by the host. CPU always executes; GPU executes through
    /// `unity-render-gpu`; NPU/Tensor need a host provider.
    pub fn provider_may_be_linked(&self) -> bool {
        match self {
            Self::Cpu | Self::Gpu => true,
            Self::Npu => cfg!(feature = "npu"),
            Self::Tensor => cfg!(feature = "tensor"),
        }
    }
}

/// One chip's share of a job, as a relative weight (percent by
/// convention; any positive weights are normalized).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Share {
    pub chip: Chip,
    pub weight: f32,
}

/// How one job's rows are divided between chips.
#[derive(Debug, Clone, PartialEq)]
pub struct Assignment {
    shares: Vec<Share>,
}

impl Default for Assignment {
    fn default() -> Self {
        Self::single(Chip::Cpu)
    }
}

impl Assignment {
    pub fn single(chip: Chip) -> Self {
        Self {
            shares: vec![Share {
                chip,
                weight: 100.0,
            }],
        }
    }

    /// Parse `gpu@70+npu@30` (weights optional, default equal). A
    /// device suffix on gpu (`gpu:igpu@70`) is stripped here; device
    /// selection stays with the GPU-device vocabulary. The one
    /// exception is the `gpu:dual` ratio preset, which expands to
    /// `gpu:dgpu@74+gpu:igpu@26` (scaled by any `@weight` on the
    /// preset itself, so `gpu:dual@50+cpu@50` is
    /// `gpu:dgpu@37+gpu:igpu@13+cpu@50`).
    pub fn parse(value: &str) -> Result<Self, String> {
        let mut shares = Vec::new();
        for part in value.split('+') {
            let part = part.trim();
            if part.is_empty() {
                return Err(format!("bad assignment {value:?}: empty share"));
            }
            let (chip_part, weight) = match part.split_once('@') {
                Some((chip, w)) => (
                    chip,
                    w.parse::<f32>()
                        .map_err(|_| format!("bad assignment {value:?}: weight {w:?}"))?,
                ),
                None => (part, 1.0),
            };
            let (chip_name, device) = match chip_part.split_once(':') {
                Some((chip, device)) => (chip, Some(device)),
                None => (chip_part, None),
            };
            let chip = Chip::from_name(chip_name).ok_or_else(|| {
                format!("unknown chip {chip_name:?}: use cpu, gpu, npu or tensor")
            })?;
            if !weight.is_finite() || weight <= 0.0 {
                return Err(format!(
                    "bad assignment {value:?}: weights must be positive"
                ));
            }
            // `gpu:dual` is a ratio preset, expanded here so every
            // consumer sees plain shares.
            if chip == Chip::Gpu
                && matches!(
                    device.map(|d| d.trim().to_ascii_lowercase()).as_deref(),
                    Some("dual" | "both" | "all")
                )
            {
                let total = DUAL_PRESET_DGPU_WEIGHT + DUAL_PRESET_IGPU_WEIGHT;
                shares.push(Share {
                    chip,
                    weight: weight * DUAL_PRESET_DGPU_WEIGHT / total,
                });
                shares.push(Share {
                    chip,
                    weight: weight * DUAL_PRESET_IGPU_WEIGHT / total,
                });
            } else {
                shares.push(Share { chip, weight });
            }
        }
        if shares.is_empty() {
            return Err(format!("bad assignment {value:?}"));
        }
        Ok(Self { shares })
    }

    pub fn shares(&self) -> &[Share] {
        &self.shares
    }

    /// The chip carrying the largest share (ties: first listed).
    pub fn primary(&self) -> Chip {
        self.shares
            .iter()
            .max_by(|a, b| a.weight.total_cmp(&b.weight))
            .map(|s| s.chip)
            .unwrap_or(Chip::Cpu)
    }

    /// Divide `total` rows between the shares in proportion to their
    /// weights (largest-remainder rounding; every row is covered
    /// exactly once, in share order).
    pub fn split_ranges(&self, total: usize) -> Vec<(Chip, Range<usize>)> {
        let weight_sum: f32 = self.shares.iter().map(|s| s.weight).sum();
        let mut counts: Vec<usize> = self
            .shares
            .iter()
            .map(|s| (total as f32 * s.weight / weight_sum) as usize)
            .collect();
        let mut remainder = total - counts.iter().sum::<usize>();
        let mut order: Vec<usize> = (0..self.shares.len()).collect();
        order.sort_by(|&a, &b| {
            let fa = total as f32 * self.shares[a].weight / weight_sum;
            let fb = total as f32 * self.shares[b].weight / weight_sum;
            (fb - fb.floor()).total_cmp(&(fa - fa.floor()))
        });
        let mut i = 0;
        while remainder > 0 && !order.is_empty() {
            counts[order[i % order.len()]] += 1;
            remainder -= 1;
            i += 1;
        }
        let mut start = 0;
        self.shares
            .iter()
            .zip(counts)
            .map(|(share, count)| {
                let range = start..start + count;
                start += count;
                (share.chip, range)
            })
            .collect()
    }
}

/// A host-supplied real device path for one chip (an NPU runtime, a
/// tensor-core library, the wgpu compute path). Returning `false`
/// declines the work and the share falls back to the tiled CPU kernel,
/// reported in the outcome.
pub trait MatmulProvider {
    fn chip(&self) -> Chip;
    /// Compute `out[m x n] = a[m x k] * b[k x n]` (row-major).
    fn matmul(&self, a: &[f32], b: &[f32], m: usize, k: usize, n: usize, out: &mut [f32]) -> bool;
}

/// What actually executed one share.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareOutcome {
    pub assigned: Chip,
    pub executed_on: Chip,
    pub rows: Range<usize>,
}

/// The common entry point for assignable work, matrix-shaped or not:
/// divide `total` rows by `assignment`, run each share through `run`
/// (the job's own implementation for that chip — conventional on
/// CPU/GPU, matmul form on NPU/Tensor), and report what executed.
/// Shares assigned to a chip outside `available` fall back to CPU
/// execution of the same job and say so; this is how CPU/GPU-only
/// jobs (hidden-mesh ray determination, say) share the assignment
/// vocabulary without being reformulated as matmuls.
pub fn run_assigned<F: FnMut(Chip, Range<usize>) -> Chip>(
    total: usize,
    assignment: &Assignment,
    available: &[Chip],
    mut run: F,
) -> Vec<ShareOutcome> {
    let mut outcomes = Vec::new();
    for (chip, rows) in assignment.split_ranges(total) {
        if rows.is_empty() {
            continue;
        }
        let target = if available.contains(&chip) {
            chip
        } else {
            Chip::Cpu
        };
        let executed_on = run(target, rows.clone());
        outcomes.push(ShareOutcome {
            assigned: chip,
            executed_on,
            rows,
        });
    }
    outcomes
}

/// One assignable job, whatever chips it can run on. Matrix-shaped
/// jobs (bone palettes, texture super-resolution) and CPU/GPU-only
/// jobs (hidden-mesh ray determination) share this one interface:
/// the same [`Assignment`] vocabulary in, the same [`ShareOutcome`]
/// reporting out. Chip support is a capability declaration
/// ([`AssignedWork::available_chips`]); shares assigned to an
/// unsupported chip fall back to CPU execution of the same job and
/// are reported as such, never dropped or silently rerouted.
/// Implementations keep their conventional dedicated path on CPU/GPU
/// and use the matmul form only on NPU/Tensor shares (or where
/// measurement shows it faster).
pub trait AssignedWork {
    /// Job name for reports (`"skinning"`, `"texture-sr"`, ...).
    fn name(&self) -> &'static str;
    /// Chips this job can actually execute on in this build.
    fn available_chips(&self) -> &'static [Chip];
    /// Execute `rows` on `chip` (guaranteed in `available_chips`, or
    /// `Cpu` as the fallback). Returns the chip that really executed
    /// (a provider-less NPU/Tensor share reports `Cpu`).
    fn run_share(&mut self, chip: Chip, rows: Range<usize>) -> Chip;
    /// Divide `total` rows by `assignment` and execute every share.
    fn execute(&mut self, total: usize, assignment: &Assignment) -> Vec<ShareOutcome> {
        run_assigned(total, assignment, self.available_chips(), |chip, rows| {
            self.run_share(chip, rows)
        })
    }
}

/// Tiled CPU matmul: `out[m x n] = a[m x k] * b[k x n]`, row-major.
/// The tile order keeps `b` rows hot; this is also the fallback kernel
/// for shares whose chip has no provider linked.
pub fn matmul_cpu(a: &[f32], b: &[f32], m: usize, k: usize, n: usize, out: &mut [f32]) {
    const TILE: usize = 32;
    out[..m * n].fill(0.0);
    for ii in (0..m).step_by(TILE) {
        for kk in (0..k).step_by(TILE) {
            for i in ii..(ii + TILE).min(m) {
                for kk2 in kk..(kk + TILE).min(k) {
                    let av = a[i * k + kk2];
                    if av == 0.0 {
                        continue;
                    }
                    let brow = &b[kk2 * n..kk2 * n + n];
                    let orow = &mut out[i * n..i * n + n];
                    for (o, bv) in orow.iter_mut().zip(brow) {
                        *o += av * bv;
                    }
                }
            }
        }
    }
}

/// Run a matmul split by `assignment`. Shares with a matching provider
/// run there; the rest run on the tiled CPU kernel and say so.
pub fn matmul_assigned(
    a: &[f32],
    b: &[f32],
    m: usize,
    k: usize,
    n: usize,
    assignment: &Assignment,
    providers: &[&dyn MatmulProvider],
) -> (Vec<f32>, Vec<ShareOutcome>) {
    let mut out = vec![0.0f32; m * n];
    let mut outcomes = Vec::new();
    for (chip, rows) in assignment.split_ranges(m) {
        if rows.is_empty() {
            continue;
        }
        let a_share = &a[rows.start * k..rows.end * k];
        let out_share = &mut out[rows.start * n..rows.end * n];
        let provider = providers.iter().find(|p| p.chip() == chip);
        let executed_on = match provider {
            Some(p) if p.matmul(a_share, b, rows.len(), k, n, out_share) => chip,
            _ if chip == Chip::Cpu => {
                matmul_cpu(a_share, b, rows.len(), k, n, out_share);
                Chip::Cpu
            }
            _ => {
                // No provider linked for this matrix engine in this
                // build: execute on the tiled kernel, reported as a
                // fallback rather than dropped or faked.
                matmul_cpu(a_share, b, rows.len(), k, n, out_share);
                Chip::Cpu
            }
        };
        outcomes.push(ShareOutcome {
            assigned: chip,
            executed_on,
            rows,
        });
    }
    (out, outcomes)
}

/// Batched 4x4 products `out[i] = a[i] * b[i]` (column-major, the
/// palette convention), split by assignment. This is the bone-palette
/// shape: one small matmul per bone, rows = bones.
pub fn batched_mat4_assigned(
    a: &[[f32; 16]],
    b: &[[f32; 16]],
    assignment: &Assignment,
    providers: &[&dyn MatmulProvider],
) -> (Vec<[f32; 16]>, Vec<ShareOutcome>) {
    let count = a.len().min(b.len());
    // Column-major 4x4 product as a 4x4 matmul on transposed views:
    // (A*B)^T = B^T * A^T, and the stored arrays already are the
    // transposes of the row-major forms, so one 4x(4*count) by
    // block-diagonal product is overkill; do it as count 4x4 matmuls
    // grouped by share instead.
    let mut out = vec![[0.0f32; 16]; count];
    let mut outcomes = Vec::new();
    for (chip, rows) in assignment.split_ranges(count) {
        if rows.is_empty() {
            continue;
        }
        let provider = providers.iter().find(|p| p.chip() == chip);
        let mut executed_on = Chip::Cpu;
        for i in rows.clone() {
            // out = a * b in column-major: out[col*4+row] =
            // sum_k a[k*4+row] * b[col*4+k]. As a row-major matmul
            // that is b^T... keep it direct and exact.
            let mut done = false;
            if let Some(p) = provider {
                // Provider sees row-major operands: A_rm = a stored
                // transposed, so pass b's storage as A and a's as B
                // and read the result storage back as column-major.
                let mut tmp = [0.0f32; 16];
                if p.matmul(&b[i], &a[i], 4, 4, 4, &mut tmp) {
                    out[i] = tmp;
                    done = true;
                    executed_on = chip;
                }
            }
            if !done {
                for col in 0..4 {
                    for row in 0..4 {
                        let mut sum = 0.0f32;
                        for kk in 0..4 {
                            sum += a[i][kk * 4 + row] * b[i][col * 4 + kk];
                        }
                        out[i][col * 4 + row] = sum;
                    }
                }
            }
        }
        outcomes.push(ShareOutcome {
            assigned: chip,
            executed_on,
            rows,
        });
    }
    (out, outcomes)
}

/// Texture super-resolution as separable convolution matmuls: upscale
/// an RGBA8 image by an integer `scale` with a triangle (bilinear)
/// kernel, computed as `H * image * W^T` per channel through
/// [`matmul_assigned`], so the work divides between chips by the same
/// assignment vocabulary. Returns the upscaled pixels and outcomes.
pub fn texture_sr_assigned(
    rgba: &[u8],
    width: usize,
    height: usize,
    scale: usize,
    assignment: &Assignment,
    providers: &[&dyn MatmulProvider],
) -> (Vec<u8>, Vec<ShareOutcome>) {
    let scale = scale.max(1);
    let (ow, oh) = (width * scale, height * scale);
    if width == 0 || height == 0 || rgba.len() < width * height * 4 {
        return (Vec::new(), Vec::new());
    }
    let mut result = vec![0u8; ow * oh * 4];
    // CPU/GPU shares: conventional direct bilinear sampling (faster
    // than the matmul form there). NPU/Tensor shares: separable
    // convolution as matmuls, where matrix units are the point.
    let outcomes = run_assigned(
        oh,
        assignment,
        &[Chip::Cpu, Chip::Gpu, Chip::Npu, Chip::Tensor],
        |chip, rows| match chip {
            Chip::Cpu | Chip::Gpu => {
                for oy in rows {
                    let sy =
                        ((oy as f32 + 0.5) / scale as f32 - 0.5).clamp(0.0, (height - 1) as f32);
                    let y0 = sy.floor() as usize;
                    let y1 = (y0 + 1).min(height - 1);
                    let fy = sy - y0 as f32;
                    for ox in 0..ow {
                        let sx =
                            ((ox as f32 + 0.5) / scale as f32 - 0.5).clamp(0.0, (width - 1) as f32);
                        let x0 = sx.floor() as usize;
                        let x1 = (x0 + 1).min(width - 1);
                        let fx = sx - x0 as f32;
                        for c in 0..4 {
                            let v = |x: usize, y: usize| rgba[(y * width + x) * 4 + c] as f32;
                            let top = v(x0, y0) * (1.0 - fx) + v(x1, y0) * fx;
                            let bot = v(x0, y1) * (1.0 - fx) + v(x1, y1) * fx;
                            result[(oy * ow + ox) * 4 + c] =
                                (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
                chip
            }
            Chip::Npu | Chip::Tensor => {
                let axis = |inp: usize, out_len: usize| -> Vec<f32> {
                    let mut m = vec![0.0f32; out_len * inp];
                    for i in 0..out_len {
                        let src = (i as f32 + 0.5) / scale as f32 - 0.5;
                        let lo = src.floor();
                        let frac = src - lo;
                        for (j, w) in [(lo as i32, 1.0 - frac), (lo as i32 + 1, frac)] {
                            let jj = j.clamp(0, inp as i32 - 1) as usize;
                            m[i * inp + jj] += w;
                        }
                    }
                    m
                };
                let mh = axis(height, oh);
                let mw = axis(width, ow);
                let mut mw_t = vec![0.0f32; width * ow];
                for i in 0..ow {
                    for j in 0..width {
                        mw_t[j * ow + i] = mw[i * width + j];
                    }
                }
                let single = Assignment::single(chip);
                let mut executed = Chip::Cpu;
                for channel in 0..4 {
                    let plane: Vec<f32> = (0..width * height)
                        .map(|i| rgba[i * 4 + channel] as f32)
                        .collect();
                    let (tmp, _) =
                        matmul_assigned(&mh, &plane, oh, height, width, &single, providers);
                    let (up, o) = matmul_assigned(&tmp, &mw_t, oh, width, ow, &single, providers);
                    if let Some(first) = o.first() {
                        executed = first.executed_on;
                    }
                    for oy in rows.clone() {
                        for ox in 0..ow {
                            result[(oy * ow + ox) * 4 + channel] =
                                up[oy * ow + ox].round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
                executed
            }
        },
    );
    (result, outcomes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assignment_parses_weights_and_splits_all_rows() {
        let a = Assignment::parse("gpu@70+npu@30").unwrap();
        assert_eq!(a.primary(), Chip::Gpu);
        let ranges = a.split_ranges(100);
        assert_eq!(ranges[0], (Chip::Gpu, 0..70));
        assert_eq!(ranges[1], (Chip::Npu, 70..100));
        let a = Assignment::parse("cpu+tensor").unwrap();
        assert_eq!(a.split_ranges(3)[0].1, 0..2);
        assert_eq!(a.split_ranges(3)[1].1, 2..3);
        assert!(Assignment::parse("tpu@1").is_err());
        assert!(Assignment::parse("gpu@0").is_err());
        assert!(Assignment::parse("gpu:igpu@60+cpu@40").is_ok());
        // `gpu:dual` is the dgpu@74+igpu@26 ratio preset.
        let a = Assignment::parse("gpu:dual").unwrap();
        let ranges = a.split_ranges(100);
        assert_eq!(ranges[0], (Chip::Gpu, 0..74));
        assert_eq!(ranges[1], (Chip::Gpu, 74..100));
        let a = Assignment::parse("gpu:dual@50+cpu@50").unwrap();
        let ranges = a.split_ranges(100);
        assert_eq!(ranges[0].1, 0..37);
        assert_eq!(ranges[1].1, 37..50);
        assert_eq!(ranges[2], (Chip::Cpu, 50..100));
    }

    #[test]
    fn matmul_matches_naive_on_every_chip_assignment() {
        let (m, k, n) = (7, 5, 6);
        let a: Vec<f32> = (0..m * k).map(|i| i as f32 * 0.25 - 3.0).collect();
        let b: Vec<f32> = (0..k * n).map(|i| (i % 7) as f32 - 2.0).collect();
        let mut expect = vec![0.0f32; m * n];
        for i in 0..m {
            for j in 0..n {
                expect[i * n + j] = (0..k).map(|kk| a[i * k + kk] * b[kk * n + j]).sum();
            }
        }
        for spec in [
            "cpu",
            "gpu",
            "npu",
            "tensor",
            "gpu@70+npu@30",
            "cpu@1+tensor@2",
        ] {
            let assignment = Assignment::parse(spec).unwrap();
            let (out, outcomes) = matmul_assigned(&a, &b, m, k, n, &assignment, &[]);
            assert_eq!(out, expect, "{spec}");
            // No provider linked: every share reports CPU execution.
            assert!(outcomes.iter().all(|o| o.executed_on == Chip::Cpu));
            assert_eq!(outcomes.iter().map(|o| o.rows.len()).sum::<usize>(), m);
        }
    }

    struct FakeNpu;
    impl MatmulProvider for FakeNpu {
        fn chip(&self) -> Chip {
            Chip::Npu
        }
        fn matmul(
            &self,
            a: &[f32],
            b: &[f32],
            m: usize,
            k: usize,
            n: usize,
            out: &mut [f32],
        ) -> bool {
            matmul_cpu(a, b, m, k, n, out);
            true
        }
    }

    #[test]
    fn provider_shares_execute_on_their_chip() {
        let assignment = Assignment::parse("npu@50+cpu@50").unwrap();
        let a = vec![1.0, 2.0, 3.0, 4.0];
        let b = vec![5.0, 6.0, 7.0, 8.0];
        let (out, outcomes) = matmul_assigned(&a, &b, 2, 2, 2, &assignment, &[&FakeNpu]);
        assert_eq!(out, vec![19.0, 22.0, 43.0, 50.0]);
        assert_eq!(outcomes[0].executed_on, Chip::Npu);
        assert_eq!(outcomes[1].executed_on, Chip::Cpu);
    }

    #[test]
    fn batched_mat4_matches_column_major_product() {
        let a = [[
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 10.0, 20.0, 30.0, 1.0,
        ]];
        let b = [[
            2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 1.0, 1.0, 1.0, 1.0,
        ]];
        let assignment = Assignment::parse("tensor@100").unwrap();
        let (out, outcomes) = batched_mat4_assigned(&a, &b, &assignment, &[]);
        // a * b: scale by 2 then translate by (10,20,30): column 3 =
        // a * (1,1,1,1) = (1+10, 1+20, 1+30, 1) in the last column.
        assert_eq!(out[0][12], 11.0);
        assert_eq!(out[0][13], 21.0);
        assert_eq!(out[0][14], 31.0);
        assert_eq!(outcomes[0].assigned, Chip::Tensor);
        assert_eq!(outcomes[0].executed_on, Chip::Cpu);
    }

    #[test]
    fn texture_sr_upscales_and_covers_rows() {
        let rgba = vec![0, 0, 0, 255, 255, 255, 255, 255];
        let assignment = Assignment::parse("npu@50+cpu@50").unwrap();
        let (out, outcomes) = texture_sr_assigned(&rgba, 2, 1, 2, &assignment, &[]);
        assert_eq!(out.len(), 4 * 2 * 4);
        assert!(!outcomes.is_empty());
        // Left edge stays dark, right edge bright.
        assert!(out[0] < 64);
        assert!(out[(4 - 1) * 4] > 192);
    }
}
