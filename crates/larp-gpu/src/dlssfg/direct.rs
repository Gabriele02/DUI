//! Final-scene FSR on the UMA adapter. The title finishes its post-processing
//! at native size, then the display queue owns everything through Present.
use super::*;
use crate::fsr_igpu::{Upload, display_device, display_queue};
use windows::Win32::Graphics::Direct3D12::ID3D12Device;

pub(super) fn device(host: &Host) -> &ID3D12Device {
    display_device().unwrap_or(&host.device)
}

pub(super) fn submit(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    fence: &ID3D12Fence,
    value: u64,
) -> windows::core::Result<()> {
    let Some(queue) = display_queue() else {
        return host.run_own(list, fence, value);
    };
    // SAFETY: this presenter's lists and retirement fence belong to the display adapter.
    unsafe {
        queue.ExecuteCommandLists(&[Some(list.cast()?)]);
        queue.Signal(fence, value)
    }
}

pub(super) fn picture(
    desc: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    let Some(device) = display_device() else {
        return texture(desc, state);
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut resource = None;
    // SAFETY: a private texture of the presenting device.
    unsafe {
        device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            desc,
            state,
            None,
            &mut resource,
        )
    }
    .ok()?;
    resource
}

pub(super) fn wait_until(p: &mut Presenting, target: u64) {
    let start = Instant::now();
    while p.reap() < target {
        if start.elapsed() > Duration::from_secs(5) {
            crate::host::fail(format_args!(
                "iGPU presentation fence stalled at {} waiting for {target}",
                p.observe()
            ));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub(super) struct Late {
    key: Made,
    upscaler: Option<crate::fsr::LateUpscaler>,
    gap: bool,
    last: Instant,
    previous_camera: Option<M4>,
}

// These are observations only. A fixed camera can still show a moving scene.
pub(super) static CAMERAS: AtomicU64 = AtomicU64::new(0);
pub(super) static UNCHANGED: AtomicU64 = AtomicU64::new(0);
pub(super) static READ_AGE: AtomicU64 = AtomicU64::new(0);

/// The title requires its 4K UI allocation. Downsample its premultiplied
/// pixels after drawing, saving 24 MiB per transfer. One scratch texture
/// suffices because every draw and copy is on the same render queue.
fn hud_target(over: &[Over], window: [u32; 2]) -> Option<Over<'static>> {
    use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM as FORMAT;
    static HUD: OnceLock<Option<crate::resource::HostTexture>> = OnceLock::new();
    let [(plane, viewed)] = over else { return None };
    if plane.rest().is_some() || *viewed != FORMAT || window != [1920, 1080] {
        return None;
    }
    // SAFETY: the title holds the UI through its present.
    let original = unsafe { plane.texture.GetDesc() };
    if (original.Width, original.Height) != (3840, 2160) {
        return None;
    }
    HUD.get_or_init(|| {
        if std::env::var("LARP_FSR_DIRECT_HUD").as_deref() != Ok("1") {
            return None;
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(window[0]),
            Height: window[1],
            Format: FORMAT,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let rt = D3D12_RESOURCE_STATE_RENDER_TARGET;
        let target = texture(&desc, rt)?;
        tracing::info!("FSR iGPU: reducing the 4K HUD to 1080p for transfer");
        Some(crate::resource::HostTexture::own(target, rt.0 as u32))
    })
    .as_ref()
    .map(|t| (t, FORMAT))
}

pub(crate) fn present_direct(
    host: &Host,
    swap_chain: &IDXGISwapChain3,
    shown: &crate::resource::HostTexture,
    over: &[Over],
    scene: [u32; 2],
    window: [u32; 2],
    format: DXGI_FORMAT,
    frame_number: u64,
) -> bool {
    let arrival = Instant::now();
    READ_AGE.fetch_max(crate::list::queued_read_age_ms(arrival), Relaxed);
    let mut presenting = held(&PRESENTING);
    let generator = Generator::Fsr;
    if presenting.is_none() {
        *presenting = Presenting::new(generator, host, swap_chain, (window, format));
        if let Err(why) = ensure_pacer() {
            give_up(generator, format_args!("pacer startup failed: {why}"));
        }
    }
    let target = wanted();
    let each = switch(
        &mut presenting,
        host,
        swap_chain,
        (window, format),
        (generator, u32::from(target.0 == generator && target.1 > 0)),
    );
    let Some(p) = presenting.as_mut() else {
        crate::host::fail(format_args!("no iGPU presentation fence"))
    };
    let caught_up = p.catch_up(host);
    // Even when DXGI is occluded and stops throttling the app, keep a
    // bounded number of shared allocations and command allocators alive.
    wait_until(p, p.sent.saturating_sub(5));
    p.direct_frame = Some(frame_number);
    p.window = (window, format);
    TITLE_FRAMES.fetch_add(1, Relaxed);
    static BACKGROUND: OnceLock<bool> = OnceLock::new();
    let focused = focused_window(swap_chain)
        || *BACKGROUND
            .get_or_init(|| std::env::var("LARP_FSR_DIRECT_BACKGROUND").as_deref() == Ok("1"));
    let step = p.cadence.arrive(arrival, focused);
    let inputs = take_submitted().filter(|i| i.render == scene);
    let view = inputs
        .as_ref()
        .and_then(|i| View::of(i.camera.as_ref()?, i));
    let reduced = hud_target(over, window);
    let original = reduced.map(|_| over[0]);
    let over = reduced.as_ref().map(std::slice::from_ref).unwrap_or(over);
    let Some(pictures) = p.pictures_for(window, format, 1, over) else {
        crate::host::fail(format_args!(
            "could not allocate iGPU presentation textures"
        ));
    };
    let guides = inputs
        .as_ref()
        .map(|i| [&i.copies.depth, &i.copies.vectors]);
    let upload = Upload::send(host, shown, guides, over, original).unwrap_or_else(|e| {
        crate::host::fail_hr(e.code(), format_args!("iGPU scene transfer failed: {e}"))
    });
    let mut late = p.late.take();
    let reset = p.anew || p.earlier.is_none() || inputs.as_ref().is_none_or(|i| i.reset);
    let mut generate = false;
    if let Some(i) = &inputs {
        let key = Made {
            picture: (window[0], window[1], format.0),
            render: scene,
            flags: crate::fsrfg::flags(i.depth_inverted, i.vectors_jittered, false, format),
        };
        if late.as_ref().is_none_or(|l| l.key != key) {
            if let Some(old) = late.take() {
                p.retire(Box::new(old));
            }
            let upscaler =
                crate::fsr::LateUpscaler::new(scene, window, i.depth_inverted, i.vectors_jittered)
                    .inspect_err(
                        |why| tracing::error!(%why, "iGPU FSR unavailable, stretching the scene"),
                    )
                    .ok();
            late = Some(Late {
                key,
                upscaler,
                gap: true,
                last: arrival,
                previous_camera: None,
            });
        }
        if each != 0 && step.is_some() && view.is_some() && p.refused != Some(key)
            && !p.cadence.missed(Instant::now(), caught_up)
        {
            if p.feature.as_ref().is_none_or(|f| f.made_for != key) {
                if let Some(old) = p.feature.take() {
                    p.retire(Box::new(old));
                }
                p.feature = make_feature(key).map(Arc::new);
                if p.feature.is_none() {
                    p.refused = Some(key);
                }
            }
            generate = p.feature.is_some();
        }
        if view.is_none() {
            NO_CAMERA.fetch_add(1, Relaxed);
        }
    } else {
        NO_INPUTS.fetch_add(1, Relaxed);
        if let Some(l) = &mut late {
            l.gap = true;
            l.previous_camera = None;
        }
    }
    if let Some(l) = &mut late {
        let camera = view.as_ref().map(|v| v.to_world);
        if camera.is_some() {
            CAMERAS.fetch_add(1, Relaxed);
            if camera == l.previous_camera {
                UNCHANGED.fetch_add(1, Relaxed);
            }
        }
        l.previous_camera = camera;
    }
    let feature = p.feature.clone().filter(|_| generate);
    let mut generated = false;
    let mut scaled = false;
    let mut failure = None;
    let ran = p.run(host, |list| {
        let local = upload.import(list, &pictures.over);
        let kept = &pictures.kept;
        let output = &pictures.generated[0];
        let barrier = |t, from, to| {
            // SAFETY: import leaves all inputs in INPUT_REST. The SDK
            // restores each declared state, and the draw leaves its target bound.
            unsafe { list.ResourceBarrier(&[transition(t, from, to)]) };
        };
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        if let (Some(i), Some(l)) = (&inputs, &mut late)
            && let Some(scaler) = &mut l.upscaler
        {
            let [right, up, forward, position] = view.as_ref().map(View::axes).unwrap_or_default();
            let elapsed = arrival.saturating_duration_since(l.last).as_secs_f32() * 1000.0;
            l.last = arrival;
            let mut frame = crate::fsrfg::Frame {
                swap_chain: std::ptr::null_mut(),
                depth: local[1],
                vectors: local[2],
                picture: kept,
                output,
                size: window,
                format,
                render: scene,
                jitter: i.jitter,
                vectors_scale: i.vectors_scale,
                planes: i.planes,
                fov: i.fov,
                frame_ms: elapsed.clamp(1.0, 250.0),
                reset: l.gap || i.reset || elapsed > 250.0,
                position,
                up,
                right,
                forward,
            };
            barrier(kept, PICTURE_REST, write);
            match scaler.run(list, local[0], local[1], local[2], kept, &frame) {
                Ok(()) => scaled = true,
                Err(why) => {
                    if !l.gap {
                        tracing::warn!(%why, "FSR iGPU upscale failed");
                    }
                }
            }
            l.gap = !scaled;
            if scaled && let Some(f) = &feature {
                barrier(kept, write, INPUT_REST);
                barrier(output, PICTURE_REST, write);
                frame.reset |= reset;
                failure = f.context.generate(list, &frame).err();
                generated = failure.is_none();
                barrier(output, write, PICTURE_REST);
                barrier(kept, INPUT_REST, PICTURE_REST);
            } else {
                barrier(kept, write, PICTURE_REST);
            }
        }
        if !scaled {
            barrier(local[0], INPUT_REST, OVER_REST);
            barrier(kept, PICTURE_REST, D3D12_RESOURCE_STATE_RENDER_TARGET);
            if !crate::planes::record(host, list, kept, window, format, local[0], format, crate::planes::Layer::Scene) {
                crate::host::fail(format_args!("iGPU scene stretch failed"));
            }
            barrier(kept, D3D12_RESOURCE_STATE_RENDER_TARGET, PICTURE_REST);
            barrier(local[0], OVER_REST, INPUT_REST);
        }
        for t in local {
            barrier(t, INPUT_REST, D3D12_RESOURCE_STATE_COPY_DEST);
        }
    });
    if !ran {
        crate::host::fail(format_args!("could not submit iGPU presentation list"));
    }
    p.retire(Box::new((upload, inputs.map(|i| i.copies))));
    p.late = late;
    if let Some(why) = failure {
        FAILED[generator.index()].fetch_add(1, Relaxed);
        p.failures += 1;
        if p.failures >= FAILURES_TO_GIVE_UP {
            give_up(generator, format_args!("iGPU generation failed: {why}"));
        }
    }
    if scaled {
        static SAID: OnceLock<()> = OnceLock::new();
        SAID.get_or_init(|| tracing::info!(?scene, ?window, "FSR iGPU: one-way upscale submitted"));
    }
    if generated && let Some(view) = view {
        finish_pair(presenting, host, view, reset, each, generator, caught_up)
    } else {
        p.real_only(host, "direct display")
    }
}
