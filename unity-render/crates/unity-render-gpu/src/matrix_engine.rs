//! The matrix-engine fallback chain for [`Chip::Tensor`] shares.
//!
//! Order: NVIDIA Tensor cores (mma PTX, feature `tensor`) -> Radeon
//! matrix units (rocBLAS WMMA/MFMA, feature `radeon`) -> DirectML
//! GEMM on Windows (feature `directml`) -> decline, so the share
//! runs on the CPU tiled kernel and the outcome reports it.
//!
//! Every fallback is warned about on **stderr** (never stdout,
//! which stays reserved for normal output): when a dedicated path
//! is unavailable and a later path is used, when no path is usable
//! and shares fall back to CPU, and when a provider declines a
//! share at run time. Warnings are emitted once per transition per
//! process, so per-share/per-frame work does not flood stderr; the
//! executed path is always also available programmatically via
//! [`MatrixEngineProvider::backend_name`].

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use unity_scene::matmul::{Chip, MatmulProvider};

#[cfg(feature = "directml")]
use crate::directml::DirectMLMatmulProvider;
#[cfg(feature = "radeon")]
use crate::radeon::RadeonMatmulProvider;
#[cfg(feature = "tensor")]
use crate::tensor::TensorMatmulProvider;

/// One execution path in the fallback chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MatrixBackend {
    /// NVIDIA Tensor cores via the driver-loaded mma kernel.
    NvidiaTensor,
    /// Radeon matrix units via rocBLAS (WMMA/MFMA).
    RadeonRocblas,
    /// Windows DirectML GEMM.
    DirectMl,
}

impl MatrixBackend {
    /// Stable name for reporting (`backend_name`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::NvidiaTensor => "nvidia-tensor-mma",
            Self::RadeonRocblas => "radeon-rocblas",
            Self::DirectMl => "directml",
        }
    }

    fn describe(&self) -> &'static str {
        match self {
            Self::NvidiaTensor => "NVIDIA Tensor (mma)",
            Self::RadeonRocblas => "Radeon rocBLAS (WMMA/MFMA)",
            Self::DirectMl => "DirectML GEMM",
        }
    }
}

/// The fallback order: dedicated paths first, DirectML next, then
/// decline to the CPU kernel.
pub const FALLBACK_ORDER: [MatrixBackend; 3] = [
    MatrixBackend::NvidiaTensor,
    MatrixBackend::RadeonRocblas,
    MatrixBackend::DirectMl,
];

/// Pick the first available backend in [`FALLBACK_ORDER`].
/// `available` is indexed by position in `FALLBACK_ORDER`.
fn choose_backend(available: [bool; 3]) -> Option<MatrixBackend> {
    FALLBACK_ORDER
        .iter()
        .zip(available)
        .find(|(_, ok)| *ok)
        .map(|(backend, _)| *backend)
}

/// The stderr warning for falling back past `skipped` to `chosen`
/// (`None` = CPU). Pure, so the wording is unit-testable.
fn fallback_message(skipped: &[MatrixBackend], chosen: Option<MatrixBackend>) -> String {
    let skipped: Vec<&str> = skipped.iter().map(|b| b.describe()).collect();
    match chosen {
        Some(backend) => format!(
            "warning: matrix-engine fallback: {} unavailable; using {}",
            skipped.join(" and "),
            backend.describe()
        ),
        None => format!(
            "warning: matrix-engine fallback: {} unavailable; \
             tensor shares fall back to the CPU tiled kernel",
            skipped.join(" and ")
        ),
    }
}

// One bit per warned transition, so each distinct fallback warns
// exactly once per process instead of once per share.
static WARNED: AtomicU64 = AtomicU64::new(0);

fn warn_once(key: u32, message: &str) {
    let bit = 1u64 << (key % 64);
    if WARNED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        eprintln!("{message}");
    }
}

/// The chained [`Chip::Tensor`] provider: NVIDIA mma -> Radeon
/// rocBLAS -> DirectML -> decline (CPU fallback, warned on stderr).
///
/// `open()` probes the compiled-in paths in order and warns on
/// stderr about any fallback it settles on, including settling on
/// none — in that case it still returns a provider whose `matmul`
/// declines, so the caller's CPU fallback is the warned, reported
/// one rather than a silent absence. Callers that only want to
/// probe can check [`Self::selected_backend`].
pub struct MatrixEngineProvider {
    #[cfg(feature = "tensor")]
    nvidia: Option<TensorMatmulProvider>,
    #[cfg(feature = "radeon")]
    radeon: Option<RadeonMatmulProvider>,
    #[cfg(feature = "directml")]
    directml: Option<DirectMLMatmulProvider>,
    selected: Option<MatrixBackend>,
    last_executed: Mutex<Option<MatrixBackend>>,
}

impl MatrixEngineProvider {
    /// Probe the chain in fallback order, warning on stderr about
    /// the fallback taken (once per process per transition).
    pub fn open() -> Self {
        #[cfg(feature = "tensor")]
        let nvidia = TensorMatmulProvider::open();
        #[cfg(feature = "radeon")]
        let radeon = RadeonMatmulProvider::open();
        #[cfg(feature = "directml")]
        let directml = DirectMLMatmulProvider::open();
        let available = [
            #[cfg(feature = "tensor")]
            nvidia.is_some(),
            #[cfg(not(feature = "tensor"))]
            false,
            #[cfg(feature = "radeon")]
            radeon.is_some(),
            #[cfg(not(feature = "radeon"))]
            false,
            #[cfg(feature = "directml")]
            directml.is_some(),
            #[cfg(not(feature = "directml"))]
            false,
        ];
        let selected = choose_backend(available);
        // Warn whenever the first-choice dedicated path is not the
        // one that will run — including falling all the way to CPU.
        if selected != Some(MatrixBackend::NvidiaTensor) {
            let skipped_count = match selected {
                Some(MatrixBackend::RadeonRocblas) => 1,
                Some(MatrixBackend::DirectMl) => 2,
                _ => 3,
            };
            // Keys 0..=2: settled on radeon / directml / cpu.
            warn_once(
                (skipped_count - 1) as u32,
                &fallback_message(&FALLBACK_ORDER[..skipped_count], selected),
            );
        }
        Self {
            #[cfg(feature = "tensor")]
            nvidia,
            #[cfg(feature = "radeon")]
            radeon,
            #[cfg(feature = "directml")]
            directml,
            selected,
            last_executed: Mutex::new(None),
        }
    }

    /// The backend `open()` settled on, if any (`None` = CPU
    /// fallback for every share).
    pub fn selected_backend(&self) -> Option<MatrixBackend> {
        self.selected
    }

    /// The backend that executed the most recent share, if any has
    /// run yet.
    pub fn last_backend(&self) -> Option<MatrixBackend> {
        *self.last_executed.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Name of the path that last executed, else the selected path,
    /// else `"cpu-fallback"`.
    pub fn backend_name(&self) -> &'static str {
        self.last_backend()
            .or(self.selected)
            .map(|b| b.as_str())
            .unwrap_or("cpu-fallback")
    }

    #[allow(clippy::too_many_arguments)] // matmul shape signature
    fn try_backend(
        &self,
        backend: MatrixBackend,
        a: &[f32],
        b: &[f32],
        m: usize,
        k: usize,
        n: usize,
        out: &mut [f32],
    ) -> bool {
        match backend {
            MatrixBackend::NvidiaTensor => {
                #[cfg(feature = "tensor")]
                {
                    self.nvidia
                        .as_ref()
                        .is_some_and(|p| p.matmul(a, b, m, k, n, out))
                }
                #[cfg(not(feature = "tensor"))]
                {
                    let _ = (a, b, m, k, n, out);
                    false
                }
            }
            MatrixBackend::RadeonRocblas => {
                #[cfg(feature = "radeon")]
                {
                    self.radeon
                        .as_ref()
                        .is_some_and(|p| p.matmul(a, b, m, k, n, out))
                }
                #[cfg(not(feature = "radeon"))]
                {
                    let _ = (a, b, m, k, n, out);
                    false
                }
            }
            MatrixBackend::DirectMl => {
                #[cfg(feature = "directml")]
                {
                    self.directml
                        .as_ref()
                        .is_some_and(|p| p.matmul(a, b, m, k, n, out))
                }
                #[cfg(not(feature = "directml"))]
                {
                    let _ = (a, b, m, k, n, out);
                    false
                }
            }
        }
    }
}

impl MatmulProvider for MatrixEngineProvider {
    fn chip(&self) -> Chip {
        Chip::Tensor
    }

    fn matmul(&self, a: &[f32], b: &[f32], m: usize, k: usize, n: usize, out: &mut [f32]) -> bool {
        if m == 0 || k == 0 || n == 0 {
            return true;
        }
        for (index, backend) in FALLBACK_ORDER.iter().enumerate() {
            if self.try_backend(*backend, a, b, m, k, n, out) {
                if Some(*backend) != self.selected {
                    // A later path ran because the selected one
                    // declined/failed at run time: warn (once).
                    // Keys 8..=10: ran on radeon/directml after a
                    // runtime decline (index 1/2), key 8 unused.
                    warn_once(
                        8 + index as u32,
                        &fallback_message(&FALLBACK_ORDER[..index], Some(*backend)),
                    );
                }
                *self.last_executed.lock().unwrap_or_else(|e| e.into_inner()) = Some(*backend);
                return true;
            }
        }
        // Every path declined (too small, or a runtime failure):
        // the share falls back to CPU. Warn once (key 16); the
        // outcome reporting carries it per share.
        warn_once(
            16,
            "warning: matrix-engine fallback: no matrix-engine path accepted the share \
             (too small or execution failed); falling back to the CPU tiled kernel",
        );
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_order_is_nvidia_radeon_directml() {
        assert_eq!(
            FALLBACK_ORDER,
            [
                MatrixBackend::NvidiaTensor,
                MatrixBackend::RadeonRocblas,
                MatrixBackend::DirectMl
            ]
        );
        assert_eq!(
            choose_backend([true, true, true]),
            Some(MatrixBackend::NvidiaTensor)
        );
        assert_eq!(
            choose_backend([false, true, true]),
            Some(MatrixBackend::RadeonRocblas)
        );
        assert_eq!(
            choose_backend([false, false, true]),
            Some(MatrixBackend::DirectMl)
        );
        assert_eq!(choose_backend([false, false, false]), None);
    }

    #[test]
    fn fallback_messages_name_the_transition() {
        let msg = fallback_message(&FALLBACK_ORDER[..1], Some(MatrixBackend::RadeonRocblas));
        assert!(msg.starts_with("warning:"), "{msg}");
        assert!(msg.contains("NVIDIA"), "{msg}");
        assert!(msg.contains("Radeon"), "{msg}");
        let msg = fallback_message(&FALLBACK_ORDER[..2], Some(MatrixBackend::DirectMl));
        assert!(msg.contains("DirectML"), "{msg}");
        let msg = fallback_message(&FALLBACK_ORDER, None);
        assert!(msg.contains("CPU"), "{msg}");
    }

    #[test]
    fn chain_declines_tiny_work_and_reports_backend() {
        let provider = MatrixEngineProvider::open();
        assert_eq!(provider.chip(), Chip::Tensor);
        // backend_name always names a path, cpu-fallback included.
        assert!(!provider.backend_name().is_empty());
        if provider.selected_backend().is_none() {
            assert_eq!(provider.backend_name(), "cpu-fallback");
        }
        let a = [1.0f32; 16];
        let mut out = [0.0f32; 16];
        assert!(!provider.matmul(&a, &a, 4, 4, 4, &mut out));
    }

    // Where a real path exists, the chain executes and names it.
    #[test]
    fn chain_matmul_matches_cpu_where_available() {
        let provider = MatrixEngineProvider::open();
        if provider.selected_backend().is_none() {
            return;
        }
        let (m, k, n) = (128usize, 128usize, 128usize);
        let a: Vec<f32> = (0..m * k).map(|i| (i % 37) as f32 / 37.0 - 0.5).collect();
        let b: Vec<f32> = (0..k * n).map(|i| (i % 53) as f32 / 53.0 - 0.5).collect();
        let mut out = vec![0.0f32; m * n];
        assert!(provider.matmul(&a, &b, m, k, n, &mut out));
        assert!(provider.last_backend().is_some());
        assert_ne!(provider.backend_name(), "cpu-fallback");
        let mut expect = vec![0.0f32; m * n];
        unity_scene::matmul::matmul_cpu(&a, &b, m, k, n, &mut expect);
        let max_err = out
            .iter()
            .zip(&expect)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f32, f32::max);
        // The NVIDIA path takes f16 inputs; allow its tolerance.
        assert!(max_err < 0.05, "max_err {max_err}");
    }
}
