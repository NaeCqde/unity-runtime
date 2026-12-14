//! Real Radeon matrix-unit matmul provider (feature `radeon`).
//!
//! The dedicated Radeon path runs `rocblas_sgemm`, which dispatches to
//! the WMMA (RDNA3+) / MFMA (CDNA) matrix units where the device has
//! them. rocBLAS and the HIP runtime are loaded dynamically
//! (`librocblas.so` + `libamdhip64.so` on Linux, `rocblas.dll` +
//! `amdhip64.dll` on Windows), so the one executable keeps working —
//! and this provider simply declines — where ROCm/HIP is not
//! installed. There is no game-driver-only restriction: an installed
//! ROCm/HIP SDK/runtime is an acceptable prerequisite, and its
//! absence is a reported fallback (see `matrix_engine`), never a
//! load-time failure of the executable.
//!
//! Precision note: inputs and accumulation are float32 end to end
//! (unlike the NVIDIA f16-input mma path), so results match the CPU
//! kernel to ordinary sgemm tolerance.

use unity_scene::matmul::{Chip, MatmulProvider};

/// Below this many multiply-accumulates host<->device copies and the
/// sgemm launch cost more than the tiled CPU kernel, so the provider
/// declines and the share falls back (reported, with a stderr
/// warning from the chain in `matrix_engine`).
pub const MIN_MACS: usize = 1 << 16;

/// Column-major sgemm dimensions for row-major `C[m,n] = A[m,k]*B[k,n]`
/// via the transpose trick: the same memory read column-major is
/// `C^T[n,m] = B^T[n,k] * A^T[k,m]`, so rocBLAS is called with
/// `(m, n, k) = (n, m, k)`, `A_roc = B` (lda = n), `B_roc = A`
/// (ldb = k), `ldc = n`. Returns `None` when a dimension does not
/// fit rocBLAS's `i32`.
#[cfg(any(windows, target_os = "linux", test))]
fn sgemm_dims(m: usize, k: usize, n: usize) -> Option<(i32, i32, i32)> {
    Some((
        i32::try_from(n).ok()?,
        i32::try_from(m).ok()?,
        i32::try_from(k).ok()?,
    ))
}

/// A Radeon matmul provider for [`Chip::Tensor`], backed by rocBLAS
/// on the HIP runtime, both loaded at runtime.
pub struct RadeonMatmulProvider {
    #[cfg(any(windows, target_os = "linux"))]
    inner: driver::Inner,
}

impl RadeonMatmulProvider {
    /// Open the provider: load HIP + rocBLAS, require at least one
    /// HIP device, create a rocBLAS handle. `None` where any of that
    /// is unavailable (including macOS); shares then fall back,
    /// reported by the caller / chain.
    pub fn open() -> Option<Self> {
        #[cfg(any(windows, target_os = "linux"))]
        {
            driver::Inner::open().map(|inner| Self { inner })
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            None
        }
    }

    /// The execution path this provider represents, for reporting.
    pub fn backend_name(&self) -> &'static str {
        "radeon-rocblas"
    }
}

impl MatmulProvider for RadeonMatmulProvider {
    fn chip(&self) -> Chip {
        Chip::Tensor
    }

    fn matmul(&self, a: &[f32], b: &[f32], m: usize, k: usize, n: usize, out: &mut [f32]) -> bool {
        if m == 0 || k == 0 || n == 0 {
            return true;
        }
        if a.len() < m * k || b.len() < k * n || out.len() < m * n {
            return false;
        }
        if m.saturating_mul(k).saturating_mul(n) < MIN_MACS {
            return false;
        }
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.inner.matmul(a, b, m, k, n, out)
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = (a, b, out);
            false
        }
    }
}

#[cfg(any(windows, target_os = "linux"))]
mod driver {
    use super::sgemm_dims;
    use std::ffi::{c_char, c_void, CString};
    use std::sync::Mutex;

    type HipError = i32;
    type RocblasStatus = i32;
    // rocblas_operation_none (the BLAS 'n' code rocBLAS uses).
    const ROCBLAS_OPERATION_NONE: i32 = 111;
    // hipMemcpyKind: host->device / device->host.
    const HIP_MEMCPY_HOST_TO_DEVICE: i32 = 1;
    const HIP_MEMCPY_DEVICE_TO_HOST: i32 = 2;

    struct Api {
        // Library handles are kept for the process lifetime (never
        // unloaded; the function pointers below borrow from them).
        _hip_lib: usize,
        _rocblas_lib: usize,
        hip_get_device_count: unsafe extern "C" fn(*mut i32) -> HipError,
        hip_set_device: unsafe extern "C" fn(i32) -> HipError,
        hip_malloc: unsafe extern "C" fn(*mut *mut c_void, usize) -> HipError,
        hip_free: unsafe extern "C" fn(*mut c_void) -> HipError,
        hip_memcpy: unsafe extern "C" fn(*mut c_void, *const c_void, usize, i32) -> HipError,
        hip_device_synchronize: unsafe extern "C" fn() -> HipError,
        rocblas_create_handle: unsafe extern "C" fn(*mut *mut c_void) -> RocblasStatus,
        rocblas_destroy_handle: unsafe extern "C" fn(*mut c_void) -> RocblasStatus,
        rocblas_sgemm: unsafe extern "C" fn(
            *mut c_void,
            i32,
            i32,
            i32,
            i32,
            i32,
            *const f32,
            *const f32,
            i32,
            *const f32,
            i32,
            *const f32,
            *mut f32,
            i32,
        ) -> RocblasStatus,
    }

    unsafe fn load_first(names: &[&str]) -> Option<usize> {
        for name in names {
            let c = CString::new(*name).ok()?;
            #[cfg(windows)]
            {
                extern "system" {
                    fn LoadLibraryA(name: *const c_char) -> *mut c_void;
                }
                let lib = LoadLibraryA(c.as_ptr());
                if !lib.is_null() {
                    return Some(lib as usize);
                }
            }
            #[cfg(target_os = "linux")]
            {
                extern "C" {
                    fn dlopen(name: *const c_char, flags: i32) -> *mut c_void;
                }
                const RTLD_NOW: i32 = 2;
                let lib = dlopen(c.as_ptr(), RTLD_NOW);
                if !lib.is_null() {
                    return Some(lib as usize);
                }
            }
        }
        None
    }

    unsafe fn symbol(lib: usize, name: &str) -> Option<usize> {
        let c = CString::new(name).ok()?;
        #[cfg(windows)]
        {
            extern "system" {
                fn GetProcAddress(lib: *mut c_void, name: *const c_char) -> *mut c_void;
            }
            let p = GetProcAddress(lib as *mut c_void, c.as_ptr());
            if p.is_null() {
                None
            } else {
                Some(p as usize)
            }
        }
        #[cfg(target_os = "linux")]
        {
            extern "C" {
                fn dlsym(lib: *mut c_void, name: *const c_char) -> *mut c_void;
            }
            let p = dlsym(lib as *mut c_void, c.as_ptr());
            if p.is_null() {
                None
            } else {
                Some(p as usize)
            }
        }
    }

    pub struct Inner {
        api: Api,
        handle: usize,
        // Serializes device work on the retained handle / device.
        lock: Mutex<()>,
    }

    // The handle is only touched under `lock` (and in Drop, which is
    // exclusive); the loaded libraries outlive the process.
    unsafe impl Send for Inner {}
    unsafe impl Sync for Inner {}

    impl Inner {
        pub fn open() -> Option<Self> {
            unsafe {
                // HIP first: rocblas depends on it, and on Windows
                // the HIP SDK directory may not be on PATH for the
                // dependent load.
                #[cfg(windows)]
                let hip_names = ["amdhip64.dll"];
                #[cfg(target_os = "linux")]
                let hip_names = [
                    "libamdhip64.so",
                    "libamdhip64.so.6",
                    "libamdhip64.so.5",
                    "/opt/rocm/lib/libamdhip64.so",
                ];
                #[cfg(windows)]
                let rocblas_names = ["rocblas.dll"];
                #[cfg(target_os = "linux")]
                let rocblas_names = [
                    "librocblas.so",
                    "librocblas.so.0",
                    "librocblas.so.4",
                    "/opt/rocm/lib/librocblas.so",
                ];
                let hip_lib = load_first(&hip_names)?;
                let rocblas_lib = load_first(&rocblas_names)?;
                macro_rules! sym {
                    ($lib:expr, $name:literal) => {
                        std::mem::transmute(symbol($lib, $name)?)
                    };
                }
                let api = Api {
                    _hip_lib: hip_lib,
                    _rocblas_lib: rocblas_lib,
                    hip_get_device_count: sym!(hip_lib, "hipGetDeviceCount"),
                    hip_set_device: sym!(hip_lib, "hipSetDevice"),
                    hip_malloc: sym!(hip_lib, "hipMalloc"),
                    hip_free: sym!(hip_lib, "hipFree"),
                    hip_memcpy: sym!(hip_lib, "hipMemcpy"),
                    hip_device_synchronize: sym!(hip_lib, "hipDeviceSynchronize"),
                    rocblas_create_handle: sym!(rocblas_lib, "rocblas_create_handle"),
                    rocblas_destroy_handle: sym!(rocblas_lib, "rocblas_destroy_handle"),
                    rocblas_sgemm: sym!(rocblas_lib, "rocblas_sgemm"),
                };
                let mut count: i32 = 0;
                if (api.hip_get_device_count)(&mut count) != 0 || count <= 0 {
                    return None;
                }
                if (api.hip_set_device)(0) != 0 {
                    return None;
                }
                let mut handle: *mut c_void = std::ptr::null_mut();
                if (api.rocblas_create_handle)(&mut handle) != 0 || handle.is_null() {
                    return None;
                }
                Some(Self {
                    api,
                    handle: handle as usize,
                    lock: Mutex::new(()),
                })
            }
        }

        pub fn matmul(
            &self,
            a: &[f32],
            b: &[f32],
            m: usize,
            k: usize,
            n: usize,
            out: &mut [f32],
        ) -> bool {
            let Some((sm, sn, sk)) = sgemm_dims(m, k, n) else {
                return false;
            };
            let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            unsafe {
                let api = &self.api;
                if (api.hip_set_device)(0) != 0 {
                    return false;
                }
                let (mut da, mut db, mut dc) = (
                    std::ptr::null_mut::<c_void>(),
                    std::ptr::null_mut::<c_void>(),
                    std::ptr::null_mut::<c_void>(),
                );
                let alloc = |ptr: &mut *mut c_void, elems: usize| {
                    (api.hip_malloc)(ptr, elems * 4) == 0 && !ptr.is_null()
                };
                let mut ok = alloc(&mut da, m * k)
                    && alloc(&mut db, k * n)
                    && alloc(&mut dc, m * n)
                    && (api.hip_memcpy)(
                        da,
                        a.as_ptr() as *const c_void,
                        m * k * 4,
                        HIP_MEMCPY_HOST_TO_DEVICE,
                    ) == 0
                    && (api.hip_memcpy)(
                        db,
                        b.as_ptr() as *const c_void,
                        k * n * 4,
                        HIP_MEMCPY_HOST_TO_DEVICE,
                    ) == 0;
                if ok {
                    let alpha = 1.0f32;
                    let beta = 0.0f32;
                    // Transpose trick (see sgemm_dims): rocBLAS sees
                    // C^T = B^T * A^T in the same row-major memory.
                    ok = (api.rocblas_sgemm)(
                        self.handle as *mut c_void,
                        ROCBLAS_OPERATION_NONE,
                        ROCBLAS_OPERATION_NONE,
                        sm,
                        sn,
                        sk,
                        &alpha,
                        db as *const f32,
                        sm,
                        da as *const f32,
                        sk,
                        &beta,
                        dc as *mut f32,
                        sm,
                    ) == 0
                        && (api.hip_device_synchronize)() == 0
                        && (api.hip_memcpy)(
                            out.as_mut_ptr() as *mut c_void,
                            dc,
                            m * n * 4,
                            HIP_MEMCPY_DEVICE_TO_HOST,
                        ) == 0;
                }
                for ptr in [da, db, dc] {
                    if !ptr.is_null() {
                        (api.hip_free)(ptr);
                    }
                }
                ok
            }
        }
    }

    impl Drop for Inner {
        fn drop(&mut self) {
            unsafe {
                (self.api.rocblas_destroy_handle)(self.handle as *mut c_void);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sgemm_dims_transpose_trick() {
        // Row-major C[3,5] = A[3,4] * B[4,5] is column-major
        // C^T[5,3] = B^T[5,4] * A^T[4,3]: (m, n, k) = (5, 3, 4).
        assert_eq!(sgemm_dims(3, 4, 5), Some((5, 3, 4)));
        assert_eq!(sgemm_dims(usize::MAX, 1, 1), None);
    }

    #[test]
    fn radeon_provider_declines_tiny_work() {
        if let Some(provider) = RadeonMatmulProvider::open() {
            assert_eq!(provider.chip(), Chip::Tensor);
            assert_eq!(provider.backend_name(), "radeon-rocblas");
            let a = [1.0f32; 16];
            let mut out = [0.0f32; 16];
            assert!(!provider.matmul(&a, &a, 4, 4, 4, &mut out));
        }
    }

    // Real-device check where ROCm/HIP + a Radeon exist; skipped
    // (open() -> None) everywhere else, including macOS.
    #[test]
    fn radeon_matmul_matches_cpu_where_available() {
        let Some(provider) = RadeonMatmulProvider::open() else {
            return;
        };
        let (m, k, n) = (128usize, 128usize, 128usize);
        let a: Vec<f32> = (0..m * k).map(|i| (i % 37) as f32 / 37.0 - 0.5).collect();
        let b: Vec<f32> = (0..k * n).map(|i| (i % 53) as f32 / 53.0 - 0.5).collect();
        let mut out = vec![0.0f32; m * n];
        assert!(provider.matmul(&a, &b, m, k, n, &mut out));
        let mut expect = vec![0.0f32; m * n];
        unity_scene::matmul::matmul_cpu(&a, &b, m, k, n, &mut expect);
        let max_err = out
            .iter()
            .zip(&expect)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f32, f32::max);
        assert!(max_err < 0.01, "max_err {max_err}");
    }
}
