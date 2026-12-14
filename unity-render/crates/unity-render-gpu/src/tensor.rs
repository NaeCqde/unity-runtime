//! Real NVIDIA Tensor-core matmul provider (feature `tensor`).
//!
//! The only environment requirement is a normal NVIDIA game driver.
//! No CUDA Toolkit, no cuBLAS (which the game driver does not ship),
//! and no extra files: this provider dynamically loads the driver
//! library itself (`nvcuda.dll` on Windows, `libcuda.so.1` on Linux)
//! and JIT-compiles an embedded PTX kernel through the driver API
//! (`cuModuleLoadData`). The kernel is built on
//! `mma.sync.aligned.m16n8k16.row.col.f32.f16.f16.f32`, the warp
//! matrix instruction that executes on Tensor cores (sm_75+), with
//! float16 inputs and float32 accumulation.
//!
//! Everything lives in the one executable: the PTX is a string
//! constant, the driver library is loaded at runtime, and where no
//! driver / no Tensor-capable device exists the provider declines
//! the work so the share falls back, reported in the outcome.
//!
//! Precision note: inputs are converted to float16 for the matrix
//! units (accumulation stays float32), so results match the CPU
//! kernel to float16-input tolerance, not bit-exactly. Assigning a
//! share to `tensor` is the user's explicit choice of that trade.

use unity_scene::matmul::{Chip, MatmulProvider};

/// Below this many multiply-accumulates host->device copies and
/// kernel launch cost more than the tiled CPU kernel, so the
/// provider declines and the share falls back.
const MIN_MACS: usize = 1 << 16;

/// Embedded PTX: one warp computes a 16x8 tile of C, looping over K
/// in steps of 16. A is row-major float16 [m,k], B is column-major
/// float16 [k,n] (host-transposed so fragment loads are contiguous
/// pairs), C is row-major float32 [m,n]. Out-of-range fragment
/// elements load as zero, so any m/k/n works.
#[cfg(any(windows, target_os = "linux", test))]
const PTX: &str = r#"
.version 7.0
.target sm_75
.address_size 64

.visible .entry matmul_mma(
    .param .u64 param_a,
    .param .u64 param_b,
    .param .u64 param_c,
    .param .u32 param_m,
    .param .u32 param_k,
    .param .u32 param_n
)
{
    .reg .b32 %r<32>;
    .reg .b64 %rd<16>;
    .reg .f32 %f<8>;
    .reg .pred %p<8>;

    ld.param.u64 %rd1, [param_a];
    ld.param.u64 %rd2, [param_b];
    ld.param.u64 %rd3, [param_c];
    ld.param.u32 %r1, [param_m];
    ld.param.u32 %r2, [param_k];
    ld.param.u32 %r3, [param_n];

    mov.u32 %r4, %ctaid.x;
    mov.u32 %r5, %ctaid.y;
    mov.u32 %r6, %tid.x;
    // lane decomposition for m16n8k16 fragments
    shr.u32 %r7, %r6, 2;          // groupID = lane / 4
    and.b32 %r8, %r6, 3;          // threadID in group = lane % 4
    shl.b32 %r9, %r8, 1;          // 2 * threadID

    // tile origin
    shl.b32 %r10, %r5, 4;         // row0 = ctaid.y * 16
    shl.b32 %r11, %r4, 3;         // col0 = ctaid.x * 8

    mov.f32 %f1, 0f00000000;
    mov.f32 %f2, 0f00000000;
    mov.f32 %f3, 0f00000000;
    mov.f32 %f4, 0f00000000;

    mov.u32 %r12, 0;              // kk
LOOP:
    setp.ge.u32 %p1, %r12, %r2;
    @%p1 bra DONE;

    // A fragment: rows groupID / groupID+8, cols kk + 2*tid (+8)
    add.u32 %r13, %r10, %r7;      // row_a0
    add.u32 %r14, %r13, 8;        // row_a1
    add.u32 %r15, %r12, %r9;      // col_a0
    add.u32 %r16, %r15, 8;        // col_a1

    mov.b32 %r17, 0;
    setp.lt.u32 %p2, %r13, %r1;
    setp.lt.u32 %p3, %r15, %r2;
    and.pred %p4, %p2, %p3;
    @!%p4 bra SKIP_A0;
    mad.lo.u32 %r18, %r13, %r2, %r15;
    cvt.u64.u32 %rd4, %r18;
    shl.b64 %rd4, %rd4, 1;
    add.u64 %rd4, %rd1, %rd4;
    ld.global.b32 %r17, [%rd4];
SKIP_A0:
    mov.b32 %r19, 0;
    setp.lt.u32 %p2, %r14, %r1;
    @!%p2 bra SKIP_A1;
    setp.lt.u32 %p3, %r15, %r2;
    @!%p3 bra SKIP_A1;
    mad.lo.u32 %r18, %r14, %r2, %r15;
    cvt.u64.u32 %rd4, %r18;
    shl.b64 %rd4, %rd4, 1;
    add.u64 %rd4, %rd1, %rd4;
    ld.global.b32 %r19, [%rd4];
SKIP_A1:
    mov.b32 %r20, 0;
    setp.lt.u32 %p2, %r13, %r1;
    @!%p2 bra SKIP_A2;
    setp.lt.u32 %p3, %r16, %r2;
    @!%p3 bra SKIP_A2;
    mad.lo.u32 %r18, %r13, %r2, %r16;
    cvt.u64.u32 %rd4, %r18;
    shl.b64 %rd4, %rd4, 1;
    add.u64 %rd4, %rd1, %rd4;
    ld.global.b32 %r20, [%rd4];
SKIP_A2:
    mov.b32 %r21, 0;
    setp.lt.u32 %p2, %r14, %r1;
    @!%p2 bra SKIP_A3;
    setp.lt.u32 %p3, %r16, %r2;
    @!%p3 bra SKIP_A3;
    mad.lo.u32 %r18, %r14, %r2, %r16;
    cvt.u64.u32 %rd4, %r18;
    shl.b64 %rd4, %rd4, 1;
    add.u64 %rd4, %rd1, %rd4;
    ld.global.b32 %r21, [%rd4];
SKIP_A3:

    // B fragment (column-major [k,n]): col = col0 + groupID,
    // rows kk + 2*tid (+8), each load is a contiguous f16 pair.
    add.u32 %r22, %r11, %r7;      // col_b
    add.u32 %r23, %r12, %r9;      // row_b0
    add.u32 %r24, %r23, 8;        // row_b1

    mov.b32 %r25, 0;
    setp.lt.u32 %p2, %r22, %r3;
    @!%p2 bra SKIP_B0;
    setp.lt.u32 %p3, %r23, %r2;
    @!%p3 bra SKIP_B0;
    mad.lo.u32 %r18, %r22, %r2, %r23;
    cvt.u64.u32 %rd4, %r18;
    shl.b64 %rd4, %rd4, 1;
    add.u64 %rd4, %rd2, %rd4;
    ld.global.b32 %r25, [%rd4];
SKIP_B0:
    mov.b32 %r26, 0;
    setp.lt.u32 %p2, %r22, %r3;
    @!%p2 bra SKIP_B1;
    setp.lt.u32 %p3, %r24, %r2;
    @!%p3 bra SKIP_B1;
    mad.lo.u32 %r18, %r22, %r2, %r24;
    cvt.u64.u32 %rd4, %r18;
    shl.b64 %rd4, %rd4, 1;
    add.u64 %rd4, %rd2, %rd4;
    ld.global.b32 %r26, [%rd4];
SKIP_B1:

    mma.sync.aligned.m16n8k16.row.col.f32.f16.f16.f32
        {%f1, %f2, %f3, %f4},
        {%r17, %r19, %r20, %r21},
        {%r25, %r26},
        {%f1, %f2, %f3, %f4};

    add.u32 %r12, %r12, 16;
    bra LOOP;
DONE:
    // C fragment: rows groupID / groupID+8, cols col0 + 2*tid (+1)
    add.u32 %r13, %r10, %r7;
    add.u32 %r14, %r13, 8;
    add.u32 %r15, %r11, %r9;
    add.u32 %r16, %r15, 1;

    setp.lt.u32 %p2, %r13, %r1;
    @!%p2 bra SKIP_C0;
    setp.lt.u32 %p3, %r15, %r3;
    @!%p3 bra SKIP_C1;
    mad.lo.u32 %r18, %r13, %r3, %r15;
    cvt.u64.u32 %rd4, %r18;
    shl.b64 %rd4, %rd4, 2;
    add.u64 %rd4, %rd3, %rd4;
    st.global.f32 [%rd4], %f1;
SKIP_C1:
    setp.lt.u32 %p3, %r16, %r3;
    @!%p3 bra SKIP_C0;
    mad.lo.u32 %r18, %r13, %r3, %r16;
    cvt.u64.u32 %rd4, %r18;
    shl.b64 %rd4, %rd4, 2;
    add.u64 %rd4, %rd3, %rd4;
    st.global.f32 [%rd4], %f2;
SKIP_C0:
    setp.lt.u32 %p2, %r14, %r1;
    @!%p2 bra SKIP_C2;
    setp.lt.u32 %p3, %r15, %r3;
    @!%p3 bra SKIP_C3;
    mad.lo.u32 %r18, %r14, %r3, %r15;
    cvt.u64.u32 %rd4, %r18;
    shl.b64 %rd4, %rd4, 2;
    add.u64 %rd4, %rd3, %rd4;
    st.global.f32 [%rd4], %f3;
SKIP_C3:
    setp.lt.u32 %p3, %r16, %r3;
    @!%p3 bra SKIP_C2;
    mad.lo.u32 %r18, %r14, %r3, %r16;
    cvt.u64.u32 %rd4, %r18;
    shl.b64 %rd4, %rd4, 2;
    add.u64 %rd4, %rd3, %rd4;
    st.global.f32 [%rd4], %f4;
SKIP_C2:
    ret;
}
"#;

/// float32 -> float16 bits (round-to-nearest-even, saturating
/// overflow to infinity like hardware conversion).
#[cfg(any(windows, target_os = "linux", test))]
fn f32_to_f16(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let frac = bits & 0x7f_ffff;
    if exp == 0xff {
        // Inf / NaN.
        return sign | 0x7c00 | if frac != 0 { 0x0200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 31 {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        // Subnormal float16.
        let m = frac | 0x80_0000;
        let shift = (14 - e) as u32;
        let mut half = (m >> shift) as u16;
        let rem = m & ((1u32 << shift) - 1);
        let halfway = 1u32 << (shift - 1);
        if rem > halfway || (rem == halfway && half & 1 == 1) {
            half += 1;
        }
        return sign | half;
    }
    let mut half = sign | ((e as u16) << 10) | ((frac >> 13) as u16);
    let rem = frac & 0x1fff;
    if rem > 0x1000 || (rem == 0x1000 && half & 1 == 1) {
        half += 1;
    }
    half
}

/// A Tensor-core matmul provider for [`Chip::Tensor`], backed by the
/// NVIDIA driver library loaded at runtime.
pub struct TensorMatmulProvider {
    #[cfg(any(windows, target_os = "linux"))]
    inner: driver::Inner,
}

impl TensorMatmulProvider {
    /// Open the provider: load the game-driver library, find a
    /// Tensor-capable device (sm_75+), JIT the embedded PTX.
    /// `None` where any of that is unavailable; shares then fall
    /// back, reported in the outcome.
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
}

impl MatmulProvider for TensorMatmulProvider {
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
    use super::{f32_to_f16, PTX};
    use std::ffi::{c_char, c_void, CString};
    use std::sync::Mutex;

    type CuResult = i32;
    type CuDevice = i32;
    type CuContext = *mut c_void;
    type CuModule = *mut c_void;
    type CuFunction = *mut c_void;
    type CuDevicePtr = u64;

    struct Api {
        // The loaded library handle is kept for the process lifetime
        // (never unloaded; the function pointers below borrow it).
        _lib: usize,
        cu_init: unsafe extern "C" fn(u32) -> CuResult,
        cu_device_get_count: unsafe extern "C" fn(*mut i32) -> CuResult,
        cu_device_get: unsafe extern "C" fn(*mut CuDevice, i32) -> CuResult,
        cu_device_get_attribute: unsafe extern "C" fn(*mut i32, i32, CuDevice) -> CuResult,
        cu_device_primary_ctx_retain: unsafe extern "C" fn(*mut CuContext, CuDevice) -> CuResult,
        cu_ctx_set_current: unsafe extern "C" fn(CuContext) -> CuResult,
        cu_module_load_data: unsafe extern "C" fn(*mut CuModule, *const c_void) -> CuResult,
        cu_module_get_function:
            unsafe extern "C" fn(*mut CuFunction, CuModule, *const c_char) -> CuResult,
        cu_mem_alloc: unsafe extern "C" fn(*mut CuDevicePtr, usize) -> CuResult,
        cu_mem_free: unsafe extern "C" fn(CuDevicePtr) -> CuResult,
        cu_memcpy_htod: unsafe extern "C" fn(CuDevicePtr, *const c_void, usize) -> CuResult,
        cu_memcpy_dtoh: unsafe extern "C" fn(*mut c_void, CuDevicePtr, usize) -> CuResult,
        cu_launch_kernel: unsafe extern "C" fn(
            CuFunction,
            u32,
            u32,
            u32,
            u32,
            u32,
            u32,
            u32,
            *mut c_void,
            *mut *mut c_void,
            *mut *mut c_void,
        ) -> CuResult,
        cu_ctx_synchronize: unsafe extern "C" fn() -> CuResult,
    }

    unsafe fn load_library() -> Option<usize> {
        #[cfg(windows)]
        {
            extern "system" {
                fn LoadLibraryA(name: *const c_char) -> *mut c_void;
            }
            // Shipped with every NVIDIA game driver, in System32.
            let name = CString::new("nvcuda.dll").unwrap();
            let lib = LoadLibraryA(name.as_ptr());
            if lib.is_null() {
                None
            } else {
                Some(lib as usize)
            }
        }
        #[cfg(target_os = "linux")]
        {
            extern "C" {
                fn dlopen(name: *const c_char, flags: i32) -> *mut c_void;
            }
            const RTLD_NOW: i32 = 2;
            for name in ["libcuda.so.1", "libcuda.so"] {
                let c = CString::new(name).unwrap();
                let lib = dlopen(c.as_ptr(), RTLD_NOW);
                if !lib.is_null() {
                    return Some(lib as usize);
                }
            }
            None
        }
    }

    unsafe fn symbol(lib: usize, name: &str) -> Option<usize> {
        let c = CString::new(name).unwrap();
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
        ctx: usize,
        function: usize,
        // Serializes launches on the retained primary context.
        lock: Mutex<()>,
    }

    unsafe impl Send for Inner {}
    unsafe impl Sync for Inner {}

    impl Inner {
        pub fn open() -> Option<Self> {
            unsafe {
                let lib = load_library()?;
                macro_rules! sym {
                    ($name:literal) => {
                        std::mem::transmute(symbol(lib, $name)?)
                    };
                }
                let api = Api {
                    _lib: lib,
                    cu_init: sym!("cuInit"),
                    cu_device_get_count: sym!("cuDeviceGetCount"),
                    cu_device_get: sym!("cuDeviceGet"),
                    cu_device_get_attribute: sym!("cuDeviceGetAttribute"),
                    cu_device_primary_ctx_retain: sym!("cuDevicePrimaryCtxRetain"),
                    cu_ctx_set_current: sym!("cuCtxSetCurrent"),
                    cu_module_load_data: sym!("cuModuleLoadData"),
                    cu_module_get_function: sym!("cuModuleGetFunction"),
                    cu_mem_alloc: sym!("cuMemAlloc_v2"),
                    cu_mem_free: sym!("cuMemFree_v2"),
                    cu_memcpy_htod: sym!("cuMemcpyHtoD_v2"),
                    cu_memcpy_dtoh: sym!("cuMemcpyDtoH_v2"),
                    cu_launch_kernel: sym!("cuLaunchKernel"),
                    cu_ctx_synchronize: sym!("cuCtxSynchronize"),
                };
                if (api.cu_init)(0) != 0 {
                    return None;
                }
                let mut count = 0i32;
                if (api.cu_device_get_count)(&mut count) != 0 || count == 0 {
                    return None;
                }
                // First device with Tensor cores for m16n8k16 f16
                // mma: compute capability sm_75 or newer.
                // CU_DEVICE_ATTRIBUTE_COMPUTE_CAPABILITY_MAJOR = 75,
                // ..._MINOR = 76.
                let mut chosen: Option<CuDevice> = None;
                for i in 0..count {
                    let mut dev: CuDevice = 0;
                    if (api.cu_device_get)(&mut dev, i) != 0 {
                        continue;
                    }
                    let (mut major, mut minor) = (0i32, 0i32);
                    (api.cu_device_get_attribute)(&mut major, 75, dev);
                    (api.cu_device_get_attribute)(&mut minor, 76, dev);
                    if major > 7 || (major == 7 && minor >= 5) {
                        chosen = Some(dev);
                        break;
                    }
                }
                let dev = chosen?;
                let mut ctx: CuContext = std::ptr::null_mut();
                if (api.cu_device_primary_ctx_retain)(&mut ctx, dev) != 0 || ctx.is_null() {
                    return None;
                }
                if (api.cu_ctx_set_current)(ctx) != 0 {
                    return None;
                }
                // JIT the embedded PTX through the game driver.
                let ptx = CString::new(PTX).unwrap();
                let mut module: CuModule = std::ptr::null_mut();
                if (api.cu_module_load_data)(&mut module, ptx.as_ptr() as *const c_void) != 0
                    || module.is_null()
                {
                    return None;
                }
                let fname = CString::new("matmul_mma").unwrap();
                let mut function: CuFunction = std::ptr::null_mut();
                if (api.cu_module_get_function)(&mut function, module, fname.as_ptr()) != 0
                    || function.is_null()
                {
                    return None;
                }
                Some(Self {
                    api,
                    ctx: ctx as usize,
                    function: function as usize,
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
            let _guard = self.lock.lock().unwrap();
            // Host-side float16 conversion; B transposed to
            // column-major for contiguous fragment pairs.
            let a16: Vec<u16> = a[..m * k].iter().map(|&v| f32_to_f16(v)).collect();
            let mut b16 = vec![0u16; k * n];
            for col in 0..n {
                for row in 0..k {
                    b16[col * k + row] = f32_to_f16(b[row * n + col]);
                }
            }
            unsafe {
                let api = &self.api;
                if (api.cu_ctx_set_current)(self.ctx as CuContext) != 0 {
                    return false;
                }
                let (mut da, mut db, mut dc) = (0u64, 0u64, 0u64);
                let alloc = |ptr: &mut u64, bytes: usize| (api.cu_mem_alloc)(ptr, bytes) == 0;
                let ok = alloc(&mut da, a16.len() * 2)
                    && alloc(&mut db, b16.len() * 2)
                    && alloc(&mut dc, m * n * 4);
                let result = ok
                    && (api.cu_memcpy_htod)(da, a16.as_ptr() as *const c_void, a16.len() * 2) == 0
                    && (api.cu_memcpy_htod)(db, b16.as_ptr() as *const c_void, b16.len() * 2) == 0
                    && {
                        let (mm, kk, nn) = (m as u32, k as u32, n as u32);
                        let mut params: [*mut c_void; 6] = [
                            &da as *const u64 as *mut c_void,
                            &db as *const u64 as *mut c_void,
                            &dc as *const u64 as *mut c_void,
                            &mm as *const u32 as *mut c_void,
                            &kk as *const u32 as *mut c_void,
                            &nn as *const u32 as *mut c_void,
                        ];
                        (api.cu_launch_kernel)(
                            self.function as CuFunction,
                            (n as u32).div_ceil(8),
                            (m as u32).div_ceil(16),
                            1,
                            32,
                            1,
                            1,
                            0,
                            std::ptr::null_mut(),
                            params.as_mut_ptr(),
                            std::ptr::null_mut(),
                        ) == 0
                    }
                    && (api.cu_ctx_synchronize)() == 0
                    && (api.cu_memcpy_dtoh)(out.as_mut_ptr() as *mut c_void, dc, m * n * 4) == 0;
                for ptr in [da, db, dc] {
                    if ptr != 0 {
                        (api.cu_mem_free)(ptr);
                    }
                }
                result
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f16_conversion_known_values() {
        assert_eq!(f32_to_f16(0.0), 0x0000);
        assert_eq!(f32_to_f16(1.0), 0x3c00);
        assert_eq!(f32_to_f16(-2.0), 0xc000);
        assert_eq!(f32_to_f16(65504.0), 0x7bff);
        assert_eq!(f32_to_f16(f32::INFINITY), 0x7c00);
        assert_eq!(f32_to_f16(0.5), 0x3800);
    }

    #[test]
    fn ptx_kernel_is_embedded() {
        assert!(PTX.contains("mma.sync.aligned.m16n8k16"));
        assert!(PTX.contains(".target sm_75"));
    }

    #[test]
    fn tensor_provider_declines_tiny_work() {
        if let Some(provider) = TensorMatmulProvider::open() {
            let a = [1.0f32; 16];
            let mut out = [0.0f32; 16];
            assert!(!provider.matmul(&a, &a, 4, 4, 4, &mut out));
        }
    }

    /// Real-device check where a game driver + Tensor GPU exist
    /// (Windows/Linux). Skipped elsewhere, including macOS.
    #[test]
    fn tensor_matmul_matches_cpu_where_available() {
        let Some(provider) = TensorMatmulProvider::open() else {
            return;
        };
        let (m, k, n) = (128usize, 128usize, 128usize);
        let a: Vec<f32> = (0..m * k)
            .map(|i| ((i * 37 % 101) as f32 - 50.0) / 50.0)
            .collect();
        let b: Vec<f32> = (0..k * n)
            .map(|i| ((i * 53 % 103) as f32 - 51.0) / 50.0)
            .collect();
        let mut out = vec![0.0f32; m * n];
        assert!(provider.matmul(&a, &b, m, k, n, &mut out));
        let mut expect = vec![0.0f32; m * n];
        unity_scene::matmul::matmul_cpu(&a, &b, m, k, n, &mut expect);
        let max_err = out
            .iter()
            .zip(&expect)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f32, f32::max);
        assert!(max_err < 0.05, "max error {max_err}");
    }
}
