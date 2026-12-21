use super::*;
use crate::{
    fsr_igpu::{self, Layout::Legacy},
    fsrfg,
    host::transition,
    hostmem::Pool,
};
use windows::Win32::Graphics::Dxgi::Common::*;

#[test]
#[ignore = "run alone with LARP_FSR_IGPU=1 and LARP_FSR_PATH on a hybrid D3D12 PC"]
fn fsr_igpu_round_trip() {
    let host = crate::host::offline_host().unwrap();
    let device = &host.device;
    eprintln!("{}", prepare().unwrap());
    let peer = fsr_igpu::device().expect("LARP_FSR_IGPU=1");
    const RENDER: [u32; 2] = [1280, 720];
    const SIZE: [u32; 2] = [1920, 1080];
    const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R8G8B8A8_UNORM;
    const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    const RT: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_RENDER_TARGET;
    const SRC: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_SOURCE;
    let desc = CreateUpscale {
        header: Header::new(ffx::CREATE_UPSCALE),
        flags: 0,
        max_render: RENDER,
        max_upscale: SIZE,
        message: None,
    };
    let (ctx, code) = create((&raw const desc).cast());
    assert_eq!(code, ffx::OK);
    let mut context = ctx.runtime.as_ref().unwrap().context.lock().unwrap();
    let fg = fsrfg::Context::make(SIZE, FORMAT, RENDER, 0).unwrap();
    eprintln!(
        "Upscaler {:?}, frame generation {}, {} bytes",
        version(),
        fg.provider,
        fg.memory
    );
    // SAFETY: this isolated test holds all objects through the completion
    // fence. The readback is mapped only after both GPUs finish.
    unsafe {
        assert_ne!(device.GetAdapterLuid(), peer.GetAdapterLuid());
        let make = |size: [u32; 2], format, state| {
            let mut t: Option<ID3D12Resource> = None;
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: size[0] as u64,
                Height: size[1],
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: if state == RT {
                    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET
                } else {
                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
                },
                ..Default::default()
            };
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    state,
                    None,
                    &mut t,
                )
                .unwrap();
            t.unwrap()
        };
        let color = make(RENDER, FORMAT, RT);
        let depth = make(RENDER, DXGI_FORMAT_R32_FLOAT, RT);
        let motion = make(RENDER, DXGI_FORMAT_R16G16_FLOAT, RT);
        let picture = make(SIZE, FORMAT, WRITE);
        let generated = make(SIZE, FORMAT, WRITE);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        let heap: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                NumDescriptors: 1,
                ..Default::default()
            })
            .unwrap();
        let rtv = heap.GetCPUDescriptorHandleForHeapStart();
        let readback = host.read_back_buffer(Pool::ReadBack, 1024).unwrap();
        for n in 0..3 {
            let allocator: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .unwrap();
            let open = || -> ID3D12GraphicsCommandList {
                device
                    .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                    .unwrap()
            };
            let first = open();
            for (texture, value) in [
                (&color, [0.8, 0.1, 0.05, 1.0]),
                (&depth, [0.5; 4]),
                (&motion, [0.0; 4]),
            ] {
                device.CreateRenderTargetView(texture, None, rtv);
                first.ClearRenderTargetView(rtv, &value, None);
            }
            let up = fsr_igpu::record(
                &first,
                &[
                    (&color, Legacy(RT)),
                    (&depth, Legacy(RT)),
                    (&motion, Legacy(RT)),
                    (&picture, Legacy(WRITE)),
                ],
                |list, t| {
                    let mut resources = [ffx::Resource::NONE; 7];
                    for i in 0..3 {
                        resources[i] = ffx::resource(t[i], ffx::STATE_COMPUTE_READ);
                    }
                    resources[6] = ffx::resource(t[3], ffx::STATE_UNORDERED_ACCESS);
                    let d = DispatchUpscale {
                        header: Header::new(ffx::DISPATCH_UPSCALE),
                        command_list: list.as_raw(),
                        resources,
                        jitter: [0.0; 2],
                        vectors_scale: [1280.0, 720.0],
                        render: RENDER,
                        upscale: SIZE,
                        sharpen: 0,
                        sharpness: 0.0,
                        frame_ms: 16.7,
                        pre_exposure: 1.0,
                        reset: u8::from(n == 0),
                        planes: [0.1, 1000.0],
                        fov: 1.0,
                        meters: 1.0,
                        flags: 0,
                    };
                    assert_eq!(
                        (ffx::api().unwrap().dispatch)(&mut context.handle, &d.header),
                        ffx::OK
                    );
                    Ok(())
                },
            )
            .unwrap();
            first.Close().unwrap();
            host.run_own(&first, &fence, 3 * n + 1).unwrap();
            let second = open();
            second.ResourceBarrier(&[transition(&picture, WRITE, READ)]);
            let interpolation = fsr_igpu::record(
                &second,
                &[
                    (&depth, Legacy(RT)),
                    (&motion, Legacy(RT)),
                    (&picture, Legacy(READ)),
                    (&generated, Legacy(WRITE)),
                ],
                |list, t| {
                    fg.generate(
                        list,
                        &fsrfg::Frame {
                            swap_chain: std::ptr::null_mut(),
                            depth: t[0],
                            vectors: t[1],
                            picture: t[2],
                            output: t[3],
                            size: SIZE,
                            format: FORMAT,
                            render: RENDER,
                            jitter: [0.0; 2],
                            vectors_scale: [1280.0, 720.0],
                            planes: [0.1, 1000.0],
                            fov: 1.0,
                            frame_ms: 16.7,
                            reset: n == 0,
                            position: [0.0; 3],
                            right: [1.0, 0.0, 0.0],
                            up: [0.0, 1.0, 0.0],
                            forward: [0.0, 0.0, 1.0],
                        },
                    )
                },
            )
            .unwrap();
            second.Close().unwrap();
            host.run_own(&second, &fence, 3 * n + 2).unwrap();
            let last = open();
            for (texture, state, offset) in [(&picture, READ, 0), (&generated, WRITE, 512)] {
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(texture),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    ..Default::default()
                };
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&readback),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: offset,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Format: FORMAT,
                                Width: 1,
                                Height: 1,
                                Depth: 1,
                                RowPitch: 256,
                            },
                        },
                    },
                };
                last.ResourceBarrier(&[transition(texture, state, SRC)]);
                last.CopyTextureRegion(
                    &to,
                    0,
                    0,
                    0,
                    &from,
                    Some(&D3D12_BOX {
                        left: 960,
                        right: 961,
                        top: 540,
                        bottom: 541,
                        front: 0,
                        back: 1,
                    }),
                );
                last.ResourceBarrier(&[transition(texture, SRC, WRITE)]);
            }
            last.Close().unwrap();
            host.run_own(&last, &fence, 3 * n + 3).unwrap();
            let start = std::time::Instant::now();
            while fence.GetCompletedValue() < 3 * n + 3 {
                assert!(start.elapsed().as_secs() < 20);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            device.GetDeviceRemovedReason().unwrap();
            peer.GetDeviceRemovedReason().unwrap();
            let mut ptr = std::ptr::null_mut();
            readback.Map(0, None, Some(&mut ptr)).unwrap();
            let pixels =
                [0, 512].map(|i| ptr.cast::<u8>().add(i).cast::<[u8; 4]>().read_unaligned());
            readback.Unmap(0, None);
            eprintln!("frame {n}, center pixels {pixels:?}");
            for [r, g, b, _] in pixels.into_iter().take(if n == 0 { 1 } else { 2 }) {
                assert!(r > 140 && g < 80 && b < 80);
            }
            drop((up, interpolation));
        }
    }
}

#[test]
#[ignore = "run alone with LARP_FSR_IGPU=1, LARP_FSR_DIRECT=1 and LARP_FSR_PATH on a hybrid PC"]
fn fsr_direct_upload_reuses_the_slot_and_reads_back_on_the_peer() {
    let host = crate::host::offline_host().unwrap();
    let device = &host.device;
    prepare().unwrap();
    let peer = fsr_igpu::display_device().unwrap();
    let queue = fsr_igpu::display_queue().unwrap();
    let rt = D3D12_RESOURCE_STATE_RENDER_TARGET;
    let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    let src = D3D12_RESOURCE_STATE_COPY_SOURCE;
    let dst = D3D12_RESOURCE_STATE_COPY_DEST;
    // SAFETY: the CPU checks the display fence before reusing or dropping
    // either adapter's resources. No readback is allocated on the producer.
    unsafe {
        assert_ne!(device.GetAdapterLuid(), peer.GetAdapterLuid());
        let mut color = None;
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 127,
            Height: 65,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, rt, None, &mut color)
            .unwrap();
        let scene = crate::resource::HostTexture::own(color.unwrap(), rt.0 as u32);
        let views: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                NumDescriptors: 1,
                ..Default::default()
            })
            .unwrap();
        let rtv = views.GetCPUDescriptorHandleForHeapStart();
        device.CreateRenderTargetView(&scene.texture, None, rtv);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        let done: ID3D12Fence = peer.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        let mut first = None;
        for n in 1..=4 {
            let open = |d: &ID3D12Device| {
                let alloc: ID3D12CommandAllocator = d
                    .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                    .unwrap();
                let list: ID3D12GraphicsCommandList = d
                    .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                    .unwrap();
                (alloc, list)
            };
            let (_a, clear) = open(device);
            let red = (n % 2) as f32;
            clear.ClearRenderTargetView(rtv, &[red, 0.0, 1.0 - red, 1.0], None);
            clear.Close().unwrap();
            host.run_own(&clear, &fence, n).unwrap();
            let upload = fsr_igpu::Upload::send(host, &scene, None, &[], None).unwrap();
            let (_b, import) = open(peer);
            let textures = upload.import(&import, &[]);
            assert_eq!(textures.len(), 1);
            let texture = textures[0];
            assert_eq!(*first.get_or_insert(texture.as_raw()), texture.as_raw());
            import.ResourceBarrier(&[transition(texture, read, src)]);
            let (buffer, footprint) = crate::capture::read_back(peer, &import, texture).unwrap();
            import.ResourceBarrier(&[transition(texture, src, dst)]);
            import.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(import.cast().unwrap())]);
            queue.Signal(&done, n).unwrap();
            let start = std::time::Instant::now();
            while done.GetCompletedValue() < n {
                assert!(start.elapsed().as_secs() < 10);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            device.GetDeviceRemovedReason().unwrap();
            peer.GetDeviceRemovedReason().unwrap();
            let offset = 64 * footprint.Footprint.RowPitch as usize + 126 * 4;
            let mut ptr = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut ptr)).unwrap();
            let pixel = ptr
                .cast::<u8>()
                .add(offset)
                .cast::<[u8; 4]>()
                .read_unaligned();
            buffer.Unmap(0, None);
            assert_eq!(
                pixel,
                if red == 1.0 {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 255, 255]
                }
            );
        }
    }
}
