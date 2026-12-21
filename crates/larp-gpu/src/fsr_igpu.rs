//! Opt-in unlinked-adapter transport for FidelityFX. The title stays on
//! the render adapter. Direct mode places the swap chain on the peer. Only linear footprints cross devices.
//! Each job belongs to a recording, not a frame number: a discarded list
//! never signals a fence, and a replay gets fresh fence values.

use crate::host::transition;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::{Common::*, *};
use windows::core::{Interface, Result};

struct Bridge {
    render: ID3D12Device,
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    pool: Mutex<Vec<Arc<Slot>>>,
}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();

pub(crate) fn prepare(render: &ID3D12Device) -> std::result::Result<(), String> {
    if std::env::var_os("LARP_FSR_IGPU").as_deref() != Some(std::ffi::OsStr::new("1")) {
        return Ok(());
    }
    if direct() && crate::hdr::hdr_enabled() {
        return Err("Direct FSR requires SDR (LARP_HDR=0)".into());
    }
    let bridge = Bridge::new(render)
        .map_err(|e| format!("FSR iGPU: no usable secondary UMA adapter ({e})"))?;
    let _ = BRIDGE.set(bridge);
    Ok(())
}

pub(crate) fn device() -> Option<&'static ID3D12Device> {
    BRIDGE.get().map(|b| &b.device)
}

pub(crate) fn direct() -> bool {
    static DIRECT: OnceLock<bool> = OnceLock::new();
    *DIRECT.get_or_init(|| {
        ["LARP_FSR_IGPU", "LARP_FSR_DIRECT"]
            .iter()
            .all(|key| std::env::var(key).as_deref() == Ok("1"))
    })
}

pub(crate) fn display_device() -> Option<&'static ID3D12Device> {
    device().filter(|_| direct())
}

pub(crate) fn display_queue() -> Option<&'static ID3D12CommandQueue> {
    BRIDGE.get().filter(|_| direct()).map(|b| &b.queue)
}

pub(crate) fn removed() -> bool {
    // SAFETY: the device lives for the process.
    device().is_some_and(|d| unsafe { d.GetDeviceRemovedReason().is_err() })
}

impl Bridge {
    fn new(render: &ID3D12Device) -> Result<Self> {
        // SAFETY: live DXGI adapters and a feature query with the matching structure.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            for i in 0.. {
                let adapter = factory.EnumAdapters1(i)?;
                let desc = adapter.GetDesc1()?;
                if desc.AdapterLuid == render.GetAdapterLuid()
                    || desc.Flags
                        & (DXGI_ADAPTER_FLAG_SOFTWARE.0 | DXGI_ADAPTER_FLAG_REMOTE.0) as u32
                        != 0
                {
                    continue;
                }
                let mut device: Option<ID3D12Device> = None;
                if D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).is_err() {
                    continue;
                }
                let Some(device) = device else { continue };
                let mut arch = D3D12_FEATURE_DATA_ARCHITECTURE1::default();
                if device
                    .CheckFeatureSupport(
                        D3D12_FEATURE_ARCHITECTURE1,
                        (&raw mut arch).cast(),
                        size_of_val(&arch) as u32,
                    )
                    .is_err()
                    || !arch.UMA.as_bool()
                {
                    continue;
                }
                let queue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())?;
                let bridge = Self {
                    render: render.clone(),
                    device,
                    queue,
                    pool: Mutex::new(Vec::new()),
                };
                // Probe sharing before exposing this device to the SDK.
                bridge.buffers(65536)?;
                bridge.fences()?;
                tracing::info!(adapter = %String::from_utf16_lossy(&desc.Description).trim_end_matches('\0'),
                    render = ?render.GetAdapterLuid(), igpu = ?desc.AdapterLuid, "FSR iGPU: cross-adapter transport ready");
                return Ok(bridge);
            }
        }
        unreachable!()
    }

    fn share<T: Interface>(&self, object: &ID3D12DeviceChild) -> Result<T> {
        // SAFETY: the shared object belongs to render. Close the NT handle
        // even on failed import. Each device owns its own COM reference.
        unsafe {
            let handle = self
                .render
                .CreateSharedHandle(object, None, GENERIC_ALL.0, None)?;
            let mut other = None;
            let result = self.device.OpenSharedHandle(handle, &mut other);
            let _ = CloseHandle(handle);
            result?;
            other.ok_or_else(windows::core::Error::empty)
        }
    }

    fn fences(&self) -> Result<[ID3D12Fence; 2]> {
        // SAFETY: a fence visible to both queues, used only by one slot.
        unsafe {
            let fence: ID3D12Fence = self.render.CreateFence(
                0,
                D3D12_FENCE_FLAG_SHARED | D3D12_FENCE_FLAG_SHARED_CROSS_ADAPTER,
            )?;
            let peer = self.share(&fence)?;
            Ok([fence, peer])
        }
    }

    fn buffers(&self, size: u64) -> Result<Shared> {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER,
            ..Default::default()
        };
        // SAFETY: both placed buffers cover the same bytes in one shared
        // system-memory heap. Neither adapter accesses it during peer use.
        unsafe {
            let mut heap: Option<ID3D12Heap> = None;
            self.render.CreateHeap(
                &D3D12_HEAP_DESC {
                    SizeInBytes: size.next_multiple_of(65536),
                    Properties: D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    },
                    Flags: D3D12_HEAP_FLAG_SHARED | D3D12_HEAP_FLAG_SHARED_CROSS_ADAPTER,
                    ..Default::default()
                },
                &mut heap,
            )?;
            let heap = heap.unwrap();
            let peer: ID3D12Heap = self.share(&heap)?;
            let place = |device: &ID3D12Device, h: &ID3D12Heap| -> Result<ID3D12Resource> {
                let mut resource = None;
                device.CreatePlacedResource(
                    h,
                    0,
                    &desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut resource,
                )?;
                Ok(resource.unwrap())
            };
            Ok(Shared {
                buffers: [place(&self.render, &heap)?, place(&self.device, &peer)?],
                _heaps: [heap, peer],
            })
        }
    }
}

const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
const SRC: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_SOURCE;
const DST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_DEST;

struct Surface {
    local: Option<ID3D12Resource>,
    rows: Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>,
}

impl Surface {
    fn local(&self) -> &ID3D12Resource {
        self.local.as_ref().expect("non-overlay texture")
    }

    fn new(
        b: &Bridge,
        mut desc: D3D12_RESOURCE_DESC,
        output: bool,
        plane: bool,
        offset: &mut u64,
    ) -> Result<Self> {
        if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.SampleDesc.Count != 1 {
            return Err(windows::core::Error::new(
                DXGI_ERROR_UNSUPPORTED,
                "FSR expects single-sample 2D textures",
            ));
        }
        desc.Alignment = 0;
        desc.Layout = D3D12_TEXTURE_LAYOUT_UNKNOWN;
        desc.Flags = if output {
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
        } else {
            desc.Flags & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL
        };
        let mut info = D3D12_FEATURE_DATA_FORMAT_INFO {
            Format: desc.Format,
            ..Default::default()
        };
        // SAFETY: query every plane, slice and mip. Footprints are portable
        // D3D12 layouts, aligned separately for each texture in the buffer.
        unsafe {
            b.render.CheckFeatureSupport(
                D3D12_FEATURE_FORMAT_INFO,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
            )?;
            let count = u32::from(desc.MipLevels)
                * u32::from(desc.DepthOrArraySize)
                * u32::from(info.PlaneCount);
            let mut rows = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); count as usize];
            let mut bytes = 0;
            let base = offset.next_multiple_of(512);
            b.render.GetCopyableFootprints(
                &desc,
                0,
                count,
                base,
                Some(rows.as_mut_ptr()),
                None,
                None,
                Some(&mut bytes),
            );
            if bytes == u64::MAX || bytes == 0 {
                return Err(windows::core::Error::new(
                    DXGI_ERROR_UNSUPPORTED,
                    "invalid FSR footprint",
                ));
            }
            *offset = base + bytes;
            if plane {
                // UI goes directly into the presenter's texture.
                return Ok(Self { local: None, rows });
            }
            let mut local = None;
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            };
            b.device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                if output { WRITE } else { DST },
                None,
                &mut local,
            )?;
            Ok(Self { local, rows })
        }
    }

    fn copy(
        &self,
        list: &ID3D12GraphicsCommandList,
        texture: &ID3D12Resource,
        buffer: &ID3D12Resource,
        to_buffer: bool,
    ) {
        for (i, row) in self.rows.iter().enumerate() {
            // SAFETY: locations borrow the resources retained for this job.
            unsafe {
                let tex = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(texture),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        SubresourceIndex: i as u32,
                    },
                };
                let buf = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(buffer),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: *row,
                    },
                };
                let (to, from) = if to_buffer {
                    (&buf, &tex)
                } else {
                    (&tex, &buf)
                };
                list.CopyTextureRegion(to, 0, 0, 0, from, None);
            }
        }
    }
}

struct Shared {
    buffers: [ID3D12Resource; 2],
    _heaps: [ID3D12Heap; 2],
}

struct Commands {
    _allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
}

impl Commands {
    fn new(device: &ID3D12Device, kind: D3D12_COMMAND_LIST_TYPE) -> Result<Self> {
        // SAFETY: allocator and list belong to the same device and queue class.
        unsafe {
            let allocator = device.CreateCommandAllocator(kind)?;
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, kind, &allocator, None)?;
            Ok(Self {
                _allocator: allocator,
                list,
            })
        }
    }
}

struct Slot {
    descriptions: Vec<D3D12_RESOURCE_DESC>,
    direct_inputs: Option<usize>,
    producer: Option<Commands>,
    surfaces: Vec<Surface>,
    shared: Shared,
    fences: [ID3D12Fence; 2],
    next: AtomicU64,
}

impl Bridge {
    fn acquire(
        &self,
        textures: &[(&ID3D12Resource, Layout)],
        direct_inputs: Option<usize>,
    ) -> Result<Arc<Slot>> {
        // SAFETY: the title or the presenting thread holds each texture.
        let descriptions: Vec<_> = textures
            .iter()
            .map(|(t, _)| unsafe { t.GetDesc() })
            .collect();
        let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        // The last outside reference is released only after the render
        // fence behind the return copy, the direct presenter's import
        // fence, or on discard without execution.
        if let Some(slot) = pool.iter().find(|s| {
            Arc::strong_count(s) == 1
                && s.direct_inputs == direct_inputs
                && s.descriptions == descriptions
        }) {
            return Ok(slot.clone());
        }
        let mut bytes = 0;
        let surfaces = descriptions
            .iter()
            .enumerate()
            .map(|(i, d)| {
                Surface::new(
                    self,
                    *d,
                    direct_inputs.is_none() && i + 1 == descriptions.len(),
                    direct_inputs.is_some_and(|n| i >= n),
                    &mut bytes,
                )
            })
            .collect::<Result<Vec<_>>>()?;
        let slot = Arc::new(Slot {
            descriptions,
            direct_inputs,
            producer: direct_inputs
                .map(|_| Commands::new(&self.render, D3D12_COMMAND_LIST_TYPE_DIRECT))
                .transpose()?,
            surfaces,
            shared: self.buffers(bytes)?,
            fences: self.fences()?,
            next: AtomicU64::new(1),
        });
        if pool.len() >= 6 {
            if let Some(index) = pool.iter().position(|s| Arc::strong_count(s) == 1) {
                pool.swap_remove(index);
            }
        }
        if pool.len() < 6 {
            pool.push(slot.clone());
        }
        tracing::debug!(bytes, "FSR iGPU: allocated shared staging buffer");
        Ok(slot)
    }
}

pub(crate) enum Layout {
    Title(Vec<u32>),
    Legacy(D3D12_RESOURCE_STATES),
}

impl Layout {
    fn copy(
        &self,
        list: &ID3D12GraphicsCommandList,
        texture: &ID3D12Resource,
        input: bool,
        record: impl FnOnce(),
    ) {
        match self {
            Self::Title(layouts) => {
                use crate::barriers::*;
                let access = if input {
                    ACCESS_COPY_SOURCE
                } else {
                    ACCESS_COPY_DEST
                };
                let (mut before, mut after) = (Vec::new(), Vec::new());
                for (i, &layout) in layouts.iter().enumerate() {
                    if !holds(layout, access) {
                        let [to, back] = around(texture, [i as u32, 0, 0, 0, 0, 0], layout, access);
                        before.push(to);
                        after.push(back);
                    }
                }
                record_textures(list, &before);
                record();
                record_textures(list, &after);
            }
            Self::Legacy(state) => {
                let state = *state;
                let need = if input { SRC } else { DST };
                if state.contains(need) {
                    record();
                } else {
                    // SAFETY: layer textures have a known legacy state.
                    unsafe {
                        list.ResourceBarrier(&[transition(texture, state, need)]);
                        record();
                        list.ResourceBarrier(&[transition(texture, need, state)]);
                    }
                }
            }
        }
    }
}

pub(crate) struct Job {
    remote: Commands,
    back: Commands,
    slot: Arc<Slot>,
    submitted: std::sync::atomic::AtomicBool,
}

/// All inputs, followed by one output. No render-side commands are added
/// until both auxiliary lists have recorded successfully.
pub(crate) fn record(
    producer: &ID3D12GraphicsCommandList,
    textures: &[(&ID3D12Resource, Layout)],
    dispatch: impl FnOnce(
        &ID3D12GraphicsCommandList,
        &[&ID3D12Resource],
    ) -> std::result::Result<(), String>,
) -> std::result::Result<Registration, String> {
    let b = BRIDGE.get().ok_or("no iGPU")?;
    let error = |e: windows::core::Error| format!("FSR iGPU transport: {e}");
    if direct() {
        return Err("return copies disabled on the direct display path".into());
    }
    let slot = b.acquire(textures, None).map_err(error)?;
    let remote = Commands::new(&b.device, D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(error)?;
    // SAFETY: a live producer, whose queue also executes the return copy.
    let back = Commands::new(&b.render, unsafe { producer.GetType() }).map_err(error)?;
    let (output, inputs) = slot.surfaces.split_last().unwrap();
    let list = &remote.list;
    for s in inputs {
        s.copy(list, s.local(), &slot.shared.buffers[1], false);
        // SAFETY: each input starts and ends the job in COPY_DEST.
        unsafe { list.ResourceBarrier(&[transition(s.local(), DST, READ)]) };
    }
    let local: Vec<_> = slot.surfaces.iter().map(|s| s.local()).collect();
    dispatch(list, &local)?;
    // SAFETY: the SDK restores its inputs and output. Buffers promote
    // from COMMON and decay at the boundary of each ExecuteCommandLists.
    unsafe {
        for s in inputs {
            list.ResourceBarrier(&[transition(s.local(), READ, DST)]);
        }
        list.ResourceBarrier(&[
            transition(&slot.shared.buffers[1], SRC, DST),
            transition(output.local(), WRITE, SRC),
        ]);
        output.copy(list, output.local(), &slot.shared.buffers[1], true);
        list.ResourceBarrier(&[transition(output.local(), SRC, WRITE)]);
        list.Close().map_err(error)?;
    }
    let (destination, state) = textures.last().unwrap();
    state.copy(&back.list, destination, false, || {
        output.copy(&back.list, destination, &slot.shared.buffers[0], false)
    });
    // SAFETY: all commands are complete. The caller retains the destination.
    unsafe { back.list.Close().map_err(error)? };
    let key = producer
        .cast::<ID3D12CommandList>()
        .map_err(error)?
        .as_raw() as usize;
    for (s, (texture, state)) in inputs.iter().zip(textures) {
        state.copy(producer, texture, true, || {
            s.copy(producer, texture, &slot.shared.buffers[0], true)
        });
    }
    let job = Arc::new(Job {
        remote,
        back,
        slot,
        submitted: false.into(),
    });
    let mut pending = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    pending.push((key, Arc::downgrade(&job)));
    Ok(Registration { key, job })
}

static JOBS: Mutex<Vec<(usize, Weak<Job>)>> = Mutex::new(Vec::new());

pub(crate) struct Registration {
    key: usize,
    pub(crate) job: Arc<Job>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        JOBS.lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(key, _)| *key != self.key);
    }
}

impl Job {
    pub(crate) fn submitted(&self) -> bool {
        self.submitted.load(Ordering::Acquire)
    }

    fn send(
        &self,
        queue: &ID3D12CommandQueue,
        bridge: &Bridge,
        lists: &[Option<ID3D12CommandList>],
    ) -> Result<()> {
        let n = self.slot.next.fetch_add(3, Ordering::Relaxed);
        let [render, peer] = &self.slot.fences;
        // SAFETY: replay on another queue must wait for the previous return
        // copy before overwriting the shared buffer. The render queue's normal
        // retirement fence follows both the peer wait and the return copy.
        unsafe {
            bridge.device.GetDeviceRemovedReason()?;
            if n > 1 {
                queue.Wait(render, n - 1)?;
            }
            queue.ExecuteCommandLists(lists);
            queue.Signal(render, n)?;
            bridge.queue.Wait(peer, n)?;
            bridge
                .queue
                .ExecuteCommandLists(&[Some(self.remote.list.cast()?)]);
            bridge.queue.Signal(peer, n + 1)?;
            queue.Wait(render, n + 1)?;
            queue.ExecuteCommandLists(&[Some(self.back.list.cast()?)]);
            queue.Signal(render, n + 2)?;
        }
        self.submitted.store(true, Ordering::Release);
        static SENT: AtomicU64 = AtomicU64::new(0);
        let count = SENT.fetch_add(1, Ordering::Relaxed) + 1;
        if count <= 4 || count.is_multiple_of(600) {
            tracing::info!(
                count,
                "FSR iGPU: queued cross-adapter dispatch and return copy"
            );
        }
        Ok(())
    }
}

/// Intercept only batches containing producers, preserving all other
/// list order, paging waits and host fence groups.
pub(crate) fn execute(queue: &ID3D12CommandQueue, lists: &[Option<ID3D12CommandList>]) -> bool {
    let Some(bridge) = BRIDGE.get().filter(|_| !direct()) else {
        return false;
    };
    let mut start = 0;
    let pending = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    for (i, list) in lists.iter().enumerate() {
        let Some(list) = list else { continue };
        let Some(job) = pending
            .iter()
            .find(|(k, _)| *k == list.as_raw() as usize)
            .and_then(|(_, j)| j.upgrade())
        else {
            continue;
        };
        if let Err(e) = job.send(queue, bridge, &lists[start..=i]) {
            crate::host::fail_hr(
                e.code(),
                format_args!("FSR iGPU: queue synchronization failed: {e}"),
            );
        }
        start = i + 1;
    }
    if start < lists.len() {
        // SAFETY: remaining closed lists follow the return copy.
        unsafe { queue.ExecuteCommandLists(&lists[start..]) };
    }
    drop(pending);
    true
}

/// A single producer submission. Reuse is gated by retirement on the
/// display queue, so no return signal or wait on the title queue is needed.
pub(crate) struct Upload {
    slot: Arc<Slot>,
    _sources: Vec<ID3D12Resource>,
}

impl Upload {
    pub(crate) fn send(
        host: &crate::host::Host,
        scene: &crate::resource::HostTexture,
        guides: Option<[&ID3D12Resource; 2]>,
        over: &[crate::dlssfg::Over],
        original_hud: Option<crate::dlssfg::Over>,
    ) -> Result<Self> {
        use crate::barriers::{ACCESS_COPY_SOURCE, append_bracket, record_textures};
        let bridge = BRIDGE.get().expect("display queue");
        let (mut before, mut after) = (Vec::new(), Vec::new());
        let mut layout = |plane: &crate::resource::HostTexture| {
            if let Some(state) = plane.rest() {
                Layout::Legacy(D3D12_RESOURCE_STATES(state as i32))
            } else {
                append_bracket(plane, ACCESS_COPY_SOURCE, &mut before, &mut after);
                Layout::Legacy(SRC)
            }
        };
        let mut sources = vec![(&scene.texture, layout(scene))];
        sources.extend(
            guides
                .into_iter()
                .flatten()
                .map(|t| (t, Layout::Legacy(READ))),
        );
        sources.extend(over.iter().map(|(t, _)| (&t.texture, layout(t))));
        let slot = bridge.acquire(&sources, Some(sources.len() - over.len()))?;
        let producer = slot.producer.as_ref().expect("one-way slot");
        let list = &producer.list;
        // SAFETY: the previous display import retired before slot reuse.
        if slot.next.load(Ordering::Relaxed) != 1 {
            unsafe {
                producer._allocator.Reset()?;
                list.Reset(&producer._allocator, None)?;
            }
        }
        if let Some((hud, viewed)) = original_hud {
            append_bracket(
                hud,
                crate::barriers::ACCESS_SHADER_RESOURCE,
                &mut before,
                &mut after,
            );
            record_textures(list, &before);
            let (target, format) = over[0];
            if !crate::planes::record(
                host,
                list,
                &target.texture,
                [1920, 1080],
                format,
                &hud.texture,
                viewed,
                crate::planes::Layer::Scene,
            ) {
                return Err(windows::core::Error::new(
                    DXGI_ERROR_UNSUPPORTED,
                    "HUD downsampling failed",
                ));
            }
        } else {
            record_textures(list, &before);
        }
        for ((texture, layout), surface) in sources.iter().zip(&slot.surfaces) {
            layout.copy(list, texture, true, || {
                surface.copy(list, texture, &slot.shared.buffers[0], true)
            });
        }
        record_textures(list, &after);
        let value = slot.next.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the render list signals the shared fence. Only the peer
        // waits. A submission error is fatal to the caller.
        unsafe {
            list.Close()?;
            host.run_own_over_picture(list, &slot.fences[0], value)?;
            bridge.queue.Wait(&slot.fences[1], value)?;
        }
        Ok(Self {
            slot,
            _sources: sources
                .into_iter()
                .map(|(t, _)| t.clone())
                .chain(original_hud.map(|(t, _)| t.texture.clone()))
                .collect(),
        })
    }

    pub(crate) fn import(
        &self,
        list: &ID3D12GraphicsCommandList,
        over: &[(ID3D12Resource, DXGI_FORMAT)],
    ) -> Vec<&ID3D12Resource> {
        let n = self.slot.surfaces.len() - over.len();
        let (inputs, planes) = self.slot.surfaces.split_at(n);
        let shared = &self.slot.shared.buffers[1];
        for s in inputs {
            s.copy(list, s.local(), shared, false);
            // SAFETY: the previous import left the texture in COPY_DEST.
            unsafe { list.ResourceBarrier(&[transition(s.local(), DST, READ)]) };
        }
        for (s, (dst, _)) in planes.iter().zip(over) {
            Layout::Legacy(D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE).copy(
                list,
                dst,
                false,
                || {
                    s.copy(list, dst, shared, false);
                },
            );
        }
        inputs.iter().map(|s| s.local()).collect()
    }
}
