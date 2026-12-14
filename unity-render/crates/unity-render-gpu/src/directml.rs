//! Windows DirectML GEMM matmul provider (feature `directml`).
//!
//! This is the fallback matrix-engine path for Windows machines
//! where neither dedicated path (NVIDIA mma / Radeon rocBLAS) is
//! usable: DirectML dispatches `DML_OPERATOR_GEMM` (float32) on the
//! default Direct3D 12 adapter, which on modern GPUs reaches the
//! matrix units through the vendor driver. `d3d12.dll` and
//! `DirectML.dll` are loaded dynamically and only their two device
//! creation entry points are resolved, so the one executable still
//! starts — and this provider simply declines, with the fallback
//! reported by the chain in `matrix_engine` — on a Windows without
//! DirectML. COM interface calls go through the `windows` crate's
//! vtable bindings (target-OS-windows-only dependency; other
//! platforms compile a stub whose `open()` declines).
//!
//! Flow per matmul: upload A/B to default-heap buffers, bind them
//! (plus temporary/persistent resources the compiled operator asks
//! for) through a descriptor-heap binding table, record the
//! dispatch, copy the output to a readback buffer, fence-wait, and
//! copy out. The compiled operator is cached per shape.

use unity_scene::matmul::{Chip, MatmulProvider};

/// Below this many multiply-accumulates uploads, dispatch and
/// readback cost more than the tiled CPU kernel, so the provider
/// declines and the share falls back (reported, with a stderr
/// warning from the chain in `matrix_engine`).
pub const MIN_MACS: usize = 1 << 16;

/// A DirectML matmul provider for [`Chip::Tensor`] (Windows only;
/// elsewhere `open()` declines).
pub struct DirectMLMatmulProvider {
    #[cfg(windows)]
    inner: win::Inner,
}

impl DirectMLMatmulProvider {
    /// Open the provider: load `d3d12.dll` + `DirectML.dll`, create
    /// the default-adapter D3D12 device and the DirectML device.
    /// `None` off Windows, or where any of that is unavailable;
    /// shares then fall back, reported by the caller / chain.
    pub fn open() -> Option<Self> {
        #[cfg(windows)]
        {
            win::Inner::open().map(|inner| Self { inner })
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    /// The execution path this provider represents, for reporting.
    pub fn backend_name(&self) -> &'static str {
        "directml"
    }
}

impl MatmulProvider for DirectMLMatmulProvider {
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
        #[cfg(windows)]
        {
            self.inner.matmul(a, b, m, k, n, out)
        }
        #[cfg(not(windows))]
        {
            let _ = (a, b, out);
            false
        }
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::{c_char, c_void, CString};
    use std::mem::ManuallyDrop;
    use std::sync::Mutex;

    use windows::core::{Interface, HRESULT};
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
    use windows::Win32::AI::MachineLearning::DirectML::*;

    type D3D12CreateDeviceFn = unsafe extern "system" fn(
        *mut c_void,
        i32,
        *const windows::core::GUID,
        *mut *mut c_void,
    ) -> HRESULT;
    type DMLCreateDeviceFn = unsafe extern "system" fn(
        *mut c_void,
        DML_CREATE_DEVICE_FLAGS,
        *const windows::core::GUID,
        *mut *mut c_void,
    ) -> HRESULT;

    unsafe fn load_symbol(dll: &str, name: &str) -> Option<usize> {
        extern "system" {
            fn LoadLibraryA(name: *const c_char) -> *mut c_void;
            fn GetProcAddress(lib: *mut c_void, name: *const c_char) -> *mut c_void;
        }
        let dll = CString::new(dll).ok()?;
        let lib = LoadLibraryA(dll.as_ptr());
        if lib.is_null() {
            return None;
        }
        // The library handle is intentionally leaked: the resolved
        // entry point must stay valid for the process lifetime.
        let name = CString::new(name).ok()?;
        let proc = GetProcAddress(lib, name.as_ptr());
        if proc.is_null() {
            None
        } else {
            Some(proc as usize)
        }
    }

    struct State {
        fence_value: u64,
        // Compiled GEMM operator cached for one shape, with its
        // binding properties.
        cached: Option<(
            usize,
            usize,
            usize,
            IDMLCompiledOperator,
            DML_BINDING_PROPERTIES,
        )>,
    }

    pub struct Inner {
        device: ID3D12Device,
        dml: IDMLDevice,
        queue: ID3D12CommandQueue,
        allocator: ID3D12CommandAllocator,
        list: ID3D12GraphicsCommandList,
        fence: ID3D12Fence,
        event: usize,
        // Serializes submissions on the retained queue/list/fence.
        state: Mutex<State>,
    }

    // All device work is serialized through `state`; COM objects are
    // free-threaded for the calls made here.
    unsafe impl Send for Inner {}
    unsafe impl Sync for Inner {}

    impl Drop for Inner {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(HANDLE(self.event as *mut c_void));
            }
        }
    }

    impl Inner {
        pub fn open() -> Option<Self> {
            unsafe {
                let create_d3d12: D3D12CreateDeviceFn =
                    std::mem::transmute(load_symbol("d3d12.dll", "D3D12CreateDevice")?);
                let create_dml: DMLCreateDeviceFn =
                    std::mem::transmute(load_symbol("DirectML.dll", "DMLCreateDevice")?);

                // Default hardware adapter (no WARP: a software
                // adapter would be a silent CPU path, and the CPU
                // fallback must stay explicit instead).
                let mut raw: *mut c_void = std::ptr::null_mut();
                create_d3d12(
                    std::ptr::null_mut(),
                    D3D_FEATURE_LEVEL_11_0.0,
                    &ID3D12Device::IID,
                    &mut raw,
                )
                .ok()
                .ok()?;
                let device = ID3D12Device::from_raw(raw);

                let mut raw: *mut c_void = std::ptr::null_mut();
                create_dml(
                    device.as_raw(),
                    DML_CREATE_DEVICE_FLAG_NONE,
                    &IDMLDevice::IID,
                    &mut raw,
                )
                .ok()
                .ok()?;
                let dml = IDMLDevice::from_raw(raw);

                let queue_desc = D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    Priority: 0,
                    Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
                    NodeMask: 0,
                };
                let queue: ID3D12CommandQueue = device.CreateCommandQueue(&queue_desc).ok()?;
                let allocator: ID3D12CommandAllocator = device
                    .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                    .ok()?;
                let list: ID3D12GraphicsCommandList = device
                    .CreateCommandList(
                        0,
                        D3D12_COMMAND_LIST_TYPE_DIRECT,
                        &allocator,
                        None::<&ID3D12PipelineState>,
                    )
                    .ok()?;
                // Created in the recording state; close it so each
                // matmul can Reset allocator + list uniformly.
                list.Close().ok()?;
                let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
                let event = CreateEventW(None, false, false, None).ok()?;
                Some(Self {
                    device,
                    dml,
                    queue,
                    allocator,
                    list,
                    fence,
                    event: event.0 as usize,
                    state: Mutex::new(State {
                        fence_value: 0,
                        cached: None,
                    }),
                })
            }
        }

        unsafe fn buffer(
            &self,
            heap: D3D12_HEAP_TYPE,
            bytes: u64,
            state: D3D12_RESOURCE_STATES,
            uav: bool,
        ) -> Option<ID3D12Resource> {
            let heap_props = D3D12_HEAP_PROPERTIES {
                Type: heap,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
                MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
                CreationNodeMask: 1,
                VisibleNodeMask: 1,
            };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Alignment: 0,
                Width: bytes.max(4),
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_UNKNOWN,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: if uav {
                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
                } else {
                    D3D12_RESOURCE_FLAG_NONE
                },
            };
            let mut resource: Option<ID3D12Resource> = None;
            self.device
                .CreateCommittedResource(
                    &heap_props,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    state,
                    None,
                    &mut resource,
                )
                .ok()?;
            resource
        }

        unsafe fn compiled(
            &self,
            state: &mut State,
            m: usize,
            k: usize,
            n: usize,
        ) -> Option<(IDMLCompiledOperator, DML_BINDING_PROPERTIES)> {
            if let Some((cm, ck, cn, op, props)) = &state.cached {
                if (*cm, *ck, *cn) == (m, k, n) {
                    return Some((op.clone(), *props));
                }
            }
            // GEMM tensors are 4D {Batch, Channel, Height, Width}:
            // A {1,1,M,K}, B {1,1,K,N}, out {1,1,M,N}, row-major
            // tightly packed (explicit strides).
            let (m32, k32, n32) = (
                u32::try_from(m).ok()?,
                u32::try_from(k).ok()?,
                u32::try_from(n).ok()?,
            );
            let a_sizes = [1u32, 1, m32, k32];
            let b_sizes = [1u32, 1, k32, n32];
            let c_sizes = [1u32, 1, m32, n32];
            let a_strides = [m32 * k32, m32 * k32, k32, 1];
            let b_strides = [k32 * n32, k32 * n32, n32, 1];
            let c_strides = [m32 * n32, m32 * n32, n32, 1];
            let tensor = |sizes: &[u32; 4], strides: &[u32; 4]| DML_BUFFER_TENSOR_DESC {
                DataType: DML_TENSOR_DATA_TYPE_FLOAT32,
                Flags: DML_TENSOR_FLAG_NONE,
                DimensionCount: 4,
                Sizes: sizes.as_ptr(),
                Strides: strides.as_ptr(),
                TotalTensorSizeInBytes: (sizes[2] as u64) * (sizes[3] as u64) * 4,
                GuaranteedBaseOffsetAlignment: 0,
            };
            let a_desc = tensor(&a_sizes, &a_strides);
            let b_desc = tensor(&b_sizes, &b_strides);
            let c_desc = tensor(&c_sizes, &c_strides);
            let a_tensor = DML_TENSOR_DESC {
                Type: DML_TENSOR_TYPE_BUFFER,
                Desc: &a_desc as *const _ as *const c_void,
            };
            let b_tensor = DML_TENSOR_DESC {
                Type: DML_TENSOR_TYPE_BUFFER,
                Desc: &b_desc as *const _ as *const c_void,
            };
            let c_tensor = DML_TENSOR_DESC {
                Type: DML_TENSOR_TYPE_BUFFER,
                Desc: &c_desc as *const _ as *const c_void,
            };
            let gemm = DML_GEMM_OPERATOR_DESC {
                ATensor: &a_tensor,
                BTensor: &b_tensor,
                CTensor: std::ptr::null(),
                OutputTensor: &c_tensor,
                TransA: DML_MATRIX_TRANSFORM_NONE,
                TransB: DML_MATRIX_TRANSFORM_NONE,
                Alpha: 1.0,
                Beta: 0.0,
                FusedActivation: std::ptr::null(),
            };
            let op_desc = DML_OPERATOR_DESC {
                Type: DML_OPERATOR_GEMM,
                Desc: &gemm as *const _ as *const c_void,
            };
            let mut op: Option<IDMLOperator> = None;
            self.dml.CreateOperator(&op_desc, &mut op).ok()?;
            let op = op?;
            let mut compiled: Option<IDMLCompiledOperator> = None;
            self.dml
                .CompileOperator(&op, DML_EXECUTION_FLAG_NONE, &mut compiled)
                .ok()?;
            let compiled = compiled?;
            let props = compiled.GetBindingProperties();
            state.cached = Some((m, k, n, compiled.clone(), props));
            Some((compiled, props))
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
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            unsafe { self.matmul_locked(&mut state, a, b, m, k, n, out) }
        }

        #[allow(clippy::too_many_arguments)] // matmul shape signature
        unsafe fn matmul_locked(
            &self,
            state: &mut State,
            a: &[f32],
            b: &[f32],
            m: usize,
            k: usize,
            n: usize,
            out: &mut [f32],
        ) -> bool {
            let Some((compiled, props)) = self.compiled(state, m, k, n) else {
                return false;
            };
            let (a_bytes, b_bytes, c_bytes) =
                ((m * k * 4) as u64, (k * n * 4) as u64, (m * n * 4) as u64);
            let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
            let Some(upload_a) = self.buffer(
                D3D12_HEAP_TYPE_UPLOAD,
                a_bytes,
                D3D12_RESOURCE_STATE_GENERIC_READ,
                false,
            ) else {
                return false;
            };
            let Some(upload_b) = self.buffer(
                D3D12_HEAP_TYPE_UPLOAD,
                b_bytes,
                D3D12_RESOURCE_STATE_GENERIC_READ,
                false,
            ) else {
                return false;
            };
            let Some(dev_a) = self.buffer(D3D12_HEAP_TYPE_DEFAULT, a_bytes, uav, true) else {
                return false;
            };
            let Some(dev_b) = self.buffer(D3D12_HEAP_TYPE_DEFAULT, b_bytes, uav, true) else {
                return false;
            };
            let Some(dev_c) = self.buffer(D3D12_HEAP_TYPE_DEFAULT, c_bytes, uav, true) else {
                return false;
            };
            let Some(readback) = self.buffer(
                D3D12_HEAP_TYPE_READBACK,
                c_bytes,
                D3D12_RESOURCE_STATE_COPY_DEST,
                false,
            ) else {
                return false;
            };
            let temporary = if props.TemporaryResourceSize > 0 {
                match self.buffer(
                    D3D12_HEAP_TYPE_DEFAULT,
                    props.TemporaryResourceSize,
                    uav,
                    true,
                ) {
                    Some(buf) => Some(buf),
                    None => return false,
                }
            } else {
                None
            };
            let persistent = if props.PersistentResourceSize > 0 {
                match self.buffer(
                    D3D12_HEAP_TYPE_DEFAULT,
                    props.PersistentResourceSize,
                    uav,
                    true,
                ) {
                    Some(buf) => Some(buf),
                    None => return false,
                }
            } else {
                None
            };

            // Fill the upload buffers.
            for (upload, data) in [(&upload_a, &a[..m * k]), (&upload_b, &b[..k * n])] {
                let mut ptr: *mut c_void = std::ptr::null_mut();
                let no_read = D3D12_RANGE { Begin: 0, End: 0 };
                if upload.Map(0, Some(&no_read), Some(&mut ptr)).is_err() || ptr.is_null() {
                    return false;
                }
                std::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut f32, data.len());
                upload.Unmap(0, None);
            }

            // Descriptor heap + binding tables. The initializer (when
            // a persistent resource exists) and the execution get
            // distinct descriptor ranges: recorded dispatches read
            // descriptors at execution time, so ranges must not be
            // overwritten between recording and execution.
            let recorder: IDMLCommandRecorder = match self.dml.CreateCommandRecorder() {
                Ok(r) => r,
                Err(_) => return false,
            };
            let initializer = if persistent.is_some() {
                match self
                    .dml
                    .CreateOperatorInitializer::<IDMLOperatorInitializer>(Some(&[Some(
                        compiled.clone(),
                    )])) {
                    Ok(init) => Some(init),
                    Err(_) => return false,
                }
            } else {
                None
            };
            let init_props = initializer.as_ref().map(|init| init.GetBindingProperties());
            let init_descriptors = init_props.map_or(0, |p| p.RequiredDescriptorCount);
            let total_descriptors = (init_descriptors + props.RequiredDescriptorCount).max(1);
            let heap_desc = D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: total_descriptors,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            };
            let heap: ID3D12DescriptorHeap = match self.device.CreateDescriptorHeap(&heap_desc) {
                Ok(h) => h,
                Err(_) => return false,
            };
            let increment = self
                .device
                .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
                as usize;
            let cpu_start = heap.GetCPUDescriptorHandleForHeapStart();
            let gpu_start = heap.GetGPUDescriptorHandleForHeapStart();
            let table_desc =
                |dispatchable: IDMLDispatchable, offset: u32, count: u32| DML_BINDING_TABLE_DESC {
                    Dispatchable: ManuallyDrop::new(Some(dispatchable)),
                    CPUDescriptorHandle: D3D12_CPU_DESCRIPTOR_HANDLE {
                        ptr: cpu_start.ptr + offset as usize * increment,
                    },
                    GPUDescriptorHandle: D3D12_GPU_DESCRIPTOR_HANDLE {
                        ptr: gpu_start.ptr + offset as u64 * increment as u64,
                    },
                    SizeInDescriptors: count,
                };
            let buffer_binding = |resource: &ID3D12Resource, bytes: u64| DML_BUFFER_BINDING {
                Buffer: ManuallyDrop::new(Some(resource.clone())),
                Offset: 0,
                SizeInBytes: bytes,
            };
            let binding_desc = |binding: &DML_BUFFER_BINDING| DML_BINDING_DESC {
                Type: DML_BINDING_TYPE_BUFFER,
                Desc: binding as *const _ as *const c_void,
            };

            if self.allocator.Reset().is_err()
                || self
                    .list
                    .Reset(&self.allocator, None::<&ID3D12PipelineState>)
                    .is_err()
            {
                return false;
            }
            let transition = |resource: &ID3D12Resource, before, after| D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: ManuallyDrop::new(Some(resource.clone())),
                        Subresource: u32::MAX, // D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES
                        StateBefore: before,
                        StateAfter: after,
                    }),
                },
            };
            self.list.ResourceBarrier(&[
                transition(&dev_a, uav, D3D12_RESOURCE_STATE_COPY_DEST),
                transition(&dev_b, uav, D3D12_RESOURCE_STATE_COPY_DEST),
            ]);
            self.list.CopyBufferRegion(&dev_a, 0, &upload_a, 0, a_bytes);
            self.list.CopyBufferRegion(&dev_b, 0, &upload_b, 0, b_bytes);
            self.list.ResourceBarrier(&[
                transition(&dev_a, D3D12_RESOURCE_STATE_COPY_DEST, uav),
                transition(&dev_b, D3D12_RESOURCE_STATE_COPY_DEST, uav),
            ]);
            self.list.SetDescriptorHeaps(&[Some(heap.clone())]);

            // Initialize the persistent resource, if any.
            if let (Some(init), Some(persistent_buf), Some(init_props)) =
                (&initializer, &persistent, init_props)
            {
                let init_temporary = if init_props.TemporaryResourceSize > 0 {
                    match self.buffer(
                        D3D12_HEAP_TYPE_DEFAULT,
                        init_props.TemporaryResourceSize,
                        uav,
                        true,
                    ) {
                        Some(buf) => Some(buf),
                        None => return false,
                    }
                } else {
                    None
                };
                let desc = table_desc(
                    match init.cast::<IDMLDispatchable>() {
                        Ok(d) => d,
                        Err(_) => return false,
                    },
                    0,
                    init_descriptors,
                );
                let table: IDMLBindingTable = match self.dml.CreateBindingTable(Some(&desc)) {
                    Ok(t) => t,
                    Err(_) => return false,
                };
                let persistent_binding =
                    buffer_binding(persistent_buf, props.PersistentResourceSize);
                table.BindPersistentResource(Some(&binding_desc(&persistent_binding)));
                let init_temp_binding = init_temporary
                    .as_ref()
                    .map(|buf| buffer_binding(buf, init_props.TemporaryResourceSize));
                if let Some(binding) = &init_temp_binding {
                    table.BindTemporaryResource(Some(&binding_desc(binding)));
                }
                let list_as_cmd: ID3D12CommandList = match self.list.cast() {
                    Ok(l) => l,
                    Err(_) => return false,
                };
                let init_dispatchable: IDMLDispatchable = match init.cast() {
                    Ok(d) => d,
                    Err(_) => return false,
                };
                recorder.RecordDispatch(&list_as_cmd, &init_dispatchable, &table);
                // UAV barrier on the persistent resource before the
                // execution dispatch reads it.
                self.list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                            pResource: ManuallyDrop::new(Some(persistent_buf.clone())),
                        }),
                    },
                }]);
            }

            // Bind and dispatch the GEMM.
            let exec_desc = table_desc(
                match compiled.cast::<IDMLDispatchable>() {
                    Ok(d) => d,
                    Err(_) => return false,
                },
                init_descriptors,
                props.RequiredDescriptorCount,
            );
            let table: IDMLBindingTable = match self.dml.CreateBindingTable(Some(&exec_desc)) {
                Ok(t) => t,
                Err(_) => return false,
            };
            let a_binding = buffer_binding(&dev_a, a_bytes);
            let b_binding = buffer_binding(&dev_b, b_bytes);
            let c_binding = buffer_binding(&dev_c, c_bytes);
            let none_binding = DML_BINDING_DESC {
                Type: DML_BINDING_TYPE_NONE,
                Desc: std::ptr::null(),
            };
            table.BindInputs(Some(&[
                binding_desc(&a_binding),
                binding_desc(&b_binding),
                none_binding,
            ]));
            table.BindOutputs(Some(&[binding_desc(&c_binding)]));
            let temp_binding = temporary
                .as_ref()
                .map(|buf| buffer_binding(buf, props.TemporaryResourceSize));
            if let Some(binding) = &temp_binding {
                table.BindTemporaryResource(Some(&binding_desc(binding)));
            }
            let persistent_binding = persistent
                .as_ref()
                .map(|buf| buffer_binding(buf, props.PersistentResourceSize));
            if let Some(binding) = &persistent_binding {
                table.BindPersistentResource(Some(&binding_desc(binding)));
            }
            let list_as_cmd: ID3D12CommandList = match self.list.cast() {
                Ok(l) => l,
                Err(_) => return false,
            };
            let dispatchable: IDMLDispatchable = match compiled.cast() {
                Ok(d) => d,
                Err(_) => return false,
            };
            recorder.RecordDispatch(&list_as_cmd, &dispatchable, &table);

            self.list
                .ResourceBarrier(&[transition(&dev_c, uav, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            self.list.CopyBufferRegion(&readback, 0, &dev_c, 0, c_bytes);
            if self.list.Close().is_err() {
                return false;
            }
            self.queue.ExecuteCommandLists(&[Some(list_as_cmd.clone())]);
            state.fence_value += 1;
            let fence_value = state.fence_value;
            if self.queue.Signal(&self.fence, fence_value).is_err() {
                return false;
            }
            if self.fence.GetCompletedValue() < fence_value {
                let event = HANDLE(self.event as *mut c_void);
                if self.fence.SetEventOnCompletion(fence_value, event).is_err() {
                    return false;
                }
                WaitForSingleObject(event, INFINITE);
            }
            if self.device.GetDeviceRemovedReason().is_err() {
                return false;
            }

            // Read back.
            let mut ptr: *mut c_void = std::ptr::null_mut();
            let read_range = D3D12_RANGE {
                Begin: 0,
                End: c_bytes as usize,
            };
            if readback.Map(0, Some(&read_range), Some(&mut ptr)).is_err() || ptr.is_null() {
                return false;
            }
            std::ptr::copy_nonoverlapping(ptr as *const f32, out.as_mut_ptr(), m * n);
            let no_write = D3D12_RANGE { Begin: 0, End: 0 };
            readback.Unmap(0, Some(&no_write));
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directml_provider_declines_tiny_work() {
        if let Some(provider) = DirectMLMatmulProvider::open() {
            assert_eq!(provider.chip(), Chip::Tensor);
            assert_eq!(provider.backend_name(), "directml");
            let a = [1.0f32; 16];
            let mut out = [0.0f32; 16];
            assert!(!provider.matmul(&a, &a, 4, 4, 4, &mut out));
        }
    }

    // Real-device check on Windows with DirectML; skipped
    // (open() -> None) everywhere else.
    #[test]
    fn directml_matmul_matches_cpu_where_available() {
        let Some(provider) = DirectMLMatmulProvider::open() else {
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
