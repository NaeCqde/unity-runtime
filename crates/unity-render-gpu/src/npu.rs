//! Real NPU matmul provider (feature `npu`).
//!
//! On macOS this runs the matmul through Core ML with
//! `MLComputeUnits.cpuAndNeuralEngine`, so the Apple Neural Engine is
//! the matrix engine. Everything stays inside the one executable: the
//! `.mlmodel` (a single `BatchedMatMul` layer, two inputs) is
//! generated as protobuf bytes at runtime for the requested shape,
//! compiled by Core ML into a temporary directory, cached per shape,
//! and loaded in-process. No model file ships with the binary, no
//! helper process is spawned, and nothing beyond the OS frameworks
//! (CoreML/Foundation, present on every Mac) is required.
//!
//! Shapes too small to amortize Core ML dispatch, shapes whose model
//! fails to compile, and non-macOS builds decline the work
//! (`matmul` returns `false`) so the share falls back, reported in
//! the outcome, exactly like a provider-less build.

use unity_scene::matmul::{Chip, MatmulProvider};

/// Below this many multiply-accumulates Core ML dispatch overhead
/// (and first-use model compilation for a new shape) costs more than
/// the tiled CPU kernel, so the provider declines and the share
/// falls back. Bone-palette 4x4 products are far below this.
const MIN_MACS: usize = 1 << 16;

/// A Core ML / Neural Engine matmul provider for [`Chip::Npu`].
pub struct NpuMatmulProvider {
    #[cfg(target_os = "macos")]
    inner: macos::Inner,
}

impl NpuMatmulProvider {
    /// Open the provider. `None` where no real NPU path exists in
    /// this build/platform; shares then fall back, reported.
    pub fn open() -> Option<Self> {
        #[cfg(target_os = "macos")]
        {
            macos::Inner::open().map(|inner| Self { inner })
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }
}

impl MatmulProvider for NpuMatmulProvider {
    fn chip(&self) -> Chip {
        Chip::Npu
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
        #[cfg(target_os = "macos")]
        {
            self.inner.matmul(a, b, m, k, n, out)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (a, b, out);
            false
        }
    }
}

/// Encode the `.mlmodel` protobuf for `y[m,n] = a[m,k] * b[k,n]`:
/// one NeuralNetwork `BatchedMatMul` layer (field 1045) with two
/// rank-2 float32 inputs. Hand-encoded (no protobuf dependency);
/// field numbers are from Apple's Core ML format specification
/// (`Model.proto` / `FeatureTypes.proto` / `NeuralNetwork.proto`).
#[cfg(any(target_os = "macos", test))]
fn mlmodel_bytes(m: usize, k: usize, n: usize) -> Vec<u8> {
    fn varint(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let byte = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(byte);
                break;
            }
            out.push(byte | 0x80);
        }
    }
    fn tag(out: &mut Vec<u8>, field: u64, wire: u64) {
        varint(out, (field << 3) | wire);
    }
    fn len_field(out: &mut Vec<u8>, field: u64, payload: &[u8]) {
        tag(out, field, 2);
        varint(out, payload.len() as u64);
        out.extend_from_slice(payload);
    }
    fn feature(name: &str, shape: [usize; 2]) -> Vec<u8> {
        // MultiArrayFeatureType { repeated int64 shape = 1 (packed);
        // ArrayDataType dataType = 2 } with FLOAT32 = 65568.
        let mut shape_packed = Vec::new();
        varint(&mut shape_packed, shape[0] as u64);
        varint(&mut shape_packed, shape[1] as u64);
        let mut array_type = Vec::new();
        len_field(&mut array_type, 1, &shape_packed);
        tag(&mut array_type, 2, 0);
        varint(&mut array_type, 65568);
        // FeatureType { MultiArrayFeatureType multiArrayType = 5 }
        let mut feature_type = Vec::new();
        len_field(&mut feature_type, 5, &array_type);
        // FeatureDescription { string name = 1; FeatureType type = 3 }
        let mut desc = Vec::new();
        len_field(&mut desc, 1, name.as_bytes());
        len_field(&mut desc, 3, &feature_type);
        desc
    }

    // ModelDescription { repeated FeatureDescription input = 1;
    //                    repeated FeatureDescription output = 10 }
    let mut description = Vec::new();
    len_field(&mut description, 1, &feature("a", [m, k]));
    len_field(&mut description, 1, &feature("b", [k, n]));
    len_field(&mut description, 10, &feature("y", [m, n]));

    // NeuralNetworkLayer { string name = 1; repeated string input = 2;
    // repeated string output = 3; BatchedMatMulLayerParams
    // batchedMatmul = 1045 } with empty params (no transpose, two
    // inputs, no bias).
    let mut layer = Vec::new();
    len_field(&mut layer, 1, b"matmul");
    len_field(&mut layer, 2, b"a");
    len_field(&mut layer, 2, b"b");
    len_field(&mut layer, 3, b"y");
    len_field(&mut layer, 1045, &[]);
    // NeuralNetwork { repeated NeuralNetworkLayer layers = 1;
    // arrayInputShapeMapping = 5 } with EXACT_ARRAY_MAPPING = 1
    // (required for BatchedMatMul, a spec-version-4+ layer).
    let mut network = Vec::new();
    len_field(&mut network, 1, &layer);
    tag(&mut network, 5, 0);
    varint(&mut network, 1);

    // Model { int32 specificationVersion = 1;
    //         ModelDescription description = 2;
    //         NeuralNetwork neuralNetwork = 500 }
    // Version 5 (macOS 12+) covers BatchedMatMul with two inputs.
    let mut model = Vec::new();
    tag(&mut model, 1, 0);
    varint(&mut model, 5);
    len_field(&mut model, 2, &description);
    len_field(&mut model, 500, &network);
    model
}

#[cfg(target_os = "macos")]
mod macos {
    use super::mlmodel_bytes;
    use std::collections::{HashMap, HashSet};
    use std::ffi::{c_char, c_void, CString};
    use std::sync::Mutex;

    // Objective-C runtime + Foundation/CoreML, linked directly from
    // the OS frameworks. No external crate, no shipped model file:
    // the single executable generates, compiles and loads the model
    // in-process at runtime.
    #[link(name = "Foundation", kind = "framework")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
    }
    #[link(name = "CoreML", kind = "framework")]
    extern "C" {
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
    }

    type Id = *mut c_void;

    unsafe fn class(name: &str) -> Id {
        let c = CString::new(name).unwrap();
        objc_getClass(c.as_ptr())
    }
    unsafe fn sel(name: &str) -> Id {
        let c = CString::new(name).unwrap();
        sel_registerName(c.as_ptr())
    }
    unsafe fn msg0(recv: Id, name: &str) -> Id {
        let f: unsafe extern "C" fn(Id, Id) -> Id =
            std::mem::transmute(objc_msgSend as *const c_void);
        f(recv, sel(name))
    }
    unsafe fn msg1(recv: Id, name: &str, a: Id) -> Id {
        let f: unsafe extern "C" fn(Id, Id, Id) -> Id =
            std::mem::transmute(objc_msgSend as *const c_void);
        f(recv, sel(name), a)
    }
    unsafe fn msg2(recv: Id, name: &str, a: Id, b: Id) -> Id {
        let f: unsafe extern "C" fn(Id, Id, Id, Id) -> Id =
            std::mem::transmute(objc_msgSend as *const c_void);
        f(recv, sel(name), a, b)
    }
    unsafe fn log_error(context: &str, err: Id) {
        if std::env::var_os("UNITY_NPU_DEBUG").is_some() && !err.is_null() {
            let desc = msg0(err, "description");
            let cstr = msg0(desc, "UTF8String") as *const c_char;
            if !cstr.is_null() {
                eprintln!(
                    "npu {context}: {}",
                    std::ffi::CStr::from_ptr(cstr).to_string_lossy()
                );
            }
        }
    }
    unsafe fn msg_err(recv: Id, name: &str, a: Id) -> Id {
        // method:(id)arg error:(NSError**)err.
        let f: unsafe extern "C" fn(Id, Id, Id, *mut Id) -> Id =
            std::mem::transmute(objc_msgSend as *const c_void);
        let mut err: Id = std::ptr::null_mut();
        let result = f(recv, sel(name), a, &mut err);
        if result.is_null() {
            log_error(name, err);
        }
        result
    }
    unsafe fn msg_err2(recv: Id, name: &str, a: Id, b: Id) -> Id {
        let f: unsafe extern "C" fn(Id, Id, Id, Id, *mut Id) -> Id =
            std::mem::transmute(objc_msgSend as *const c_void);
        let mut err: Id = std::ptr::null_mut();
        let result = f(recv, sel(name), a, b, &mut err);
        if result.is_null() {
            log_error(name, err);
        }
        result
    }
    unsafe fn nsstring(s: &str) -> Id {
        let c = CString::new(s).unwrap();
        let f: unsafe extern "C" fn(Id, Id, *const c_char) -> Id =
            std::mem::transmute(objc_msgSend as *const c_void);
        f(class("NSString"), sel("stringWithUTF8String:"), c.as_ptr())
    }
    unsafe fn nsnumber_usize(v: usize) -> Id {
        let f: unsafe extern "C" fn(Id, Id, usize) -> Id =
            std::mem::transmute(objc_msgSend as *const c_void);
        f(class("NSNumber"), sel("numberWithUnsignedLongLong:"), v)
    }
    unsafe fn retain(obj: Id) -> Id {
        if obj.is_null() {
            obj
        } else {
            msg0(obj, "retain")
        }
    }
    unsafe fn release(obj: Id) {
        if !obj.is_null() {
            msg0(obj, "release");
        }
    }

    pub struct Inner {
        /// Compiled MLModel per (m, k, n), retained.
        models: Mutex<HashMap<(usize, usize, usize), usize>>,
        /// Shapes whose model failed to compile/load; never retried.
        failed: Mutex<HashSet<(usize, usize, usize)>>,
    }

    // The cached MLModel pointers are only touched under the mutex,
    // and Core ML prediction is thread-safe.
    unsafe impl Send for Inner {}
    unsafe impl Sync for Inner {}

    impl Inner {
        pub fn open() -> Option<Self> {
            unsafe {
                if class("MLModel").is_null() || class("MLMultiArray").is_null() {
                    return None;
                }
            }
            Some(Self {
                models: Mutex::new(HashMap::new()),
                failed: Mutex::new(HashSet::new()),
            })
        }

        unsafe fn compile_model(&self, m: usize, k: usize, n: usize) -> Id {
            let pool = objc_autoreleasePoolPush();
            let result = (|| {
                let dir = std::env::temp_dir().join(format!(
                    "unity-render-npu-{}-{}x{}x{}",
                    std::process::id(),
                    m,
                    k,
                    n
                ));
                std::fs::create_dir_all(&dir).ok()?;
                let path = dir.join("matmul.mlmodel");
                std::fs::write(&path, mlmodel_bytes(m, k, n)).ok()?;
                let url = msg1(
                    class("NSURL"),
                    "fileURLWithPath:",
                    nsstring(&path.to_string_lossy()),
                );
                if url.is_null() {
                    return None;
                }
                // +[MLModel compileModelAtURL:error:]
                let compiled = msg_err(class("MLModel"), "compileModelAtURL:error:", url);
                if compiled.is_null() {
                    return None;
                }
                // MLModelConfiguration with cpuAndNeuralEngine (= 3):
                // the Neural Engine is the requested matrix engine;
                // Core ML falls back to CPU per-op only where the
                // ANE cannot run an op.
                let config = msg0(msg0(class("MLModelConfiguration"), "alloc"), "init");
                if config.is_null() {
                    return None;
                }
                let f: unsafe extern "C" fn(Id, Id, i64) =
                    std::mem::transmute(objc_msgSend as *const c_void);
                f(config, sel("setComputeUnits:"), 3);
                // +[MLModel modelWithContentsOfURL:configuration:error:]
                let model = msg_err2(
                    class("MLModel"),
                    "modelWithContentsOfURL:configuration:error:",
                    compiled,
                    config,
                );
                release(config);
                if model.is_null() {
                    None
                } else {
                    Some(retain(model))
                }
            })();
            objc_autoreleasePoolPop(pool);
            result.unwrap_or(std::ptr::null_mut())
        }

        unsafe fn model_for(&self, m: usize, k: usize, n: usize) -> Id {
            let key = (m, k, n);
            if self.failed.lock().unwrap().contains(&key) {
                return std::ptr::null_mut();
            }
            if let Some(&ptr) = self.models.lock().unwrap().get(&key) {
                return ptr as Id;
            }
            let model = self.compile_model(m, k, n);
            if model.is_null() {
                self.failed.lock().unwrap().insert(key);
            } else {
                self.models.lock().unwrap().insert(key, model as usize);
            }
            model
        }

        /// Build an MLMultiArray float32 [rows, cols] copying `data`
        /// in, respecting the array's strides.
        unsafe fn multi_array(data: &[f32], rows: usize, cols: usize) -> Id {
            let arr = msg0(class("NSMutableArray"), "array");
            msg1(arr, "addObject:", nsnumber_usize(rows));
            msg1(arr, "addObject:", nsnumber_usize(cols));
            // -[MLMultiArray initWithShape:dataType:error:]
            // MLMultiArrayDataTypeFloat32 = 65568.
            let alloc = msg0(class("MLMultiArray"), "alloc");
            let f: unsafe extern "C" fn(Id, Id, Id, i64, *mut Id) -> Id =
                std::mem::transmute(objc_msgSend as *const c_void);
            let array = f(
                alloc,
                sel("initWithShape:dataType:error:"),
                arr,
                65568,
                std::ptr::null_mut(),
            );
            if array.is_null() {
                return array;
            }
            let strides = msg0(array, "strides");
            let stride0 = nsnumber_value(msg_index(strides, 0));
            let stride1 = nsnumber_value(msg_index(strides, 1));
            let ptr = msg0(array, "dataPointer") as *mut f32;
            if ptr.is_null() {
                release(array);
                return std::ptr::null_mut();
            }
            for r in 0..rows {
                for c in 0..cols {
                    *ptr.add(r * stride0 + c * stride1) = data[r * cols + c];
                }
            }
            array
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
            unsafe {
                let model = self.model_for(m, k, n);
                if model.is_null() {
                    return false;
                }
                let pool = objc_autoreleasePoolPush();
                let ok = (|| {
                    let a_arr = Self::multi_array(a, m, k);
                    let b_arr = Self::multi_array(b, k, n);
                    if a_arr.is_null() || b_arr.is_null() {
                        release(a_arr);
                        release(b_arr);
                        return false;
                    }
                    let dict = msg0(class("NSMutableDictionary"), "dictionary");
                    let a_val = msg1(
                        class("MLFeatureValue"),
                        "featureValueWithMultiArray:",
                        a_arr,
                    );
                    let b_val = msg1(
                        class("MLFeatureValue"),
                        "featureValueWithMultiArray:",
                        b_arr,
                    );
                    // -[NSMutableDictionary setObject:forKey:]
                    msg2(dict, "setObject:forKey:", a_val, nsstring("a"));
                    msg2(dict, "setObject:forKey:", b_val, nsstring("b"));
                    release(a_arr);
                    release(b_arr);
                    // -[MLDictionaryFeatureProvider
                    //   initWithDictionary:error:]
                    let provider = msg_err(
                        msg0(class("MLDictionaryFeatureProvider"), "alloc"),
                        "initWithDictionary:error:",
                        dict,
                    );
                    if provider.is_null() {
                        return false;
                    }
                    // -[MLModel predictionFromFeatures:error:]
                    let prediction = msg_err(model, "predictionFromFeatures:error:", provider);
                    release(provider);
                    if prediction.is_null() {
                        return false;
                    }
                    let y_val = msg1(prediction, "featureValueForName:", nsstring("y"));
                    if y_val.is_null() {
                        return false;
                    }
                    let y = msg0(y_val, "multiArrayValue");
                    if y.is_null() {
                        return false;
                    }
                    let strides = msg0(y, "strides");
                    let stride0 = nsnumber_value(msg_index(strides, 0));
                    let stride1 = nsnumber_value(msg_index(strides, 1));
                    let ptr = msg0(y, "dataPointer") as *const f32;
                    if ptr.is_null() {
                        return false;
                    }
                    for r in 0..m {
                        for c in 0..n {
                            out[r * n + c] = *ptr.add(r * stride0 + c * stride1);
                        }
                    }
                    true
                })();
                objc_autoreleasePoolPop(pool);
                ok
            }
        }
    }

    unsafe fn msg_index(recv: Id, index: usize) -> Id {
        let f: unsafe extern "C" fn(Id, Id, usize) -> Id =
            std::mem::transmute(objc_msgSend as *const c_void);
        f(recv, sel("objectAtIndex:"), index)
    }
    unsafe fn nsnumber_value(num: Id) -> usize {
        if num.is_null() {
            return 0;
        }
        let f: unsafe extern "C" fn(Id, Id) -> usize =
            std::mem::transmute(objc_msgSend as *const c_void);
        f(num, sel("unsignedLongLongValue"))
    }

    impl Drop for Inner {
        fn drop(&mut self) {
            if let Ok(models) = self.models.lock() {
                for &ptr in models.values() {
                    unsafe { release(ptr as Id) };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mlmodel_bytes_are_a_neural_network_model() {
        let bytes = mlmodel_bytes(64, 32, 16);
        assert!(!bytes.is_empty());
        // specificationVersion field (1, varint) = 5 leads the model.
        assert_eq!(&bytes[..2], &[0x08, 0x05]);
    }

    #[test]
    fn npu_provider_declines_tiny_work() {
        if let Some(provider) = NpuMatmulProvider::open() {
            let a = [1.0f32; 16];
            let mut out = [0.0f32; 16];
            assert!(!provider.matmul(&a, &a, 4, 4, 4, &mut out));
        }
    }

    /// Real-device check: on a Mac the Core ML provider must accept
    /// a large matmul and match the CPU kernel within float32/ANE
    /// tolerance. Skipped where no provider opens.
    #[test]
    fn npu_matmul_matches_cpu_on_mac() {
        let Some(provider) = NpuMatmulProvider::open() else {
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
        assert!(
            provider.matmul(&a, &b, m, k, n, &mut out),
            "Core ML provider declined a 128^3 matmul"
        );
        let mut expect = vec![0.0f32; m * n];
        unity_scene::matmul::matmul_cpu(&a, &b, m, k, n, &mut expect);
        let max_err = out
            .iter()
            .zip(&expect)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f32, f32::max);
        assert!(max_err < 0.05, "max error {max_err}");
        // Second call hits the cached compiled model.
        let mut out2 = vec![0.0f32; m * n];
        assert!(provider.matmul(&a, &b, m, k, n, &mut out2));
        assert_eq!(out, out2);
    }
}
