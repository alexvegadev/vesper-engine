use super::*;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;

/// Read the video shader's output, including the DX12 shared texture and sRGB conversion.
fn render_pixels(backend: &WgpuShaderBackend, stream: &SharedVideoStream) -> Vec<u8> {
    let device = &backend.device;
    let size = wgpu::Extent3d {
        width: 64,
        height: 36,
        depth_or_array_layers: 1,
    };
    let output = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let uniforms = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::bytes_of(&VideoQuadUniforms {
            surface_size: [size.width as f32, size.height as f32],
            video_size: [stream.width as f32, stream.height as f32],
            fit_mode: 0,
            srgb_decode: u32::from(stream.zero_copy_active),
            _pad: [0; 2],
        }),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &backend.video_uniform_bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: uniforms.as_entire_binding(),
        }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &output.create_view(&Default::default()),
                resolve_target: None,
                ops: wgpu::Operations::default(),
            })],
            ..Default::default()
        });
        pass.set_pipeline(&backend.video_pipelines[&FORMAT]);
        pass.set_bind_group(0, &group, &[]);
        pass.set_bind_group(1, &stream.texture_bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(size.width * size.height * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        output.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(size.width * 4),
                ..Default::default()
            },
        },
        size,
    );
    backend.queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| result.unwrap());
    let _ = device.poll(wgpu::Maintain::Wait);
    let pixels = slice.get_mapped_range().to_vec();
    buffer.unmap();
    pixels
}

#[test]
#[ignore = "set VESPER_TEST_VIDEO to a moving catalog video with a poster"]
fn catalog_video_replaces_poster_with_live_frames() {
    let path = std::env::var("VESPER_TEST_VIDEO").unwrap();
    let mut backend = WgpuShaderBackend::new_headless().unwrap();
    backend.ensure_video_pipeline(FORMAT);
    backend.ensure_video_stream(&path, true).unwrap();
    let stream = &backend.videos[&path];
    assert!(stream.has_frame && stream.width > 1);
    assert_eq!(stream.frame_generation, 0);
    let poster = render_pixels(&backend, stream);
    let visible = |pixels: &[u8]| {
        pixels
            .chunks(4)
            .any(|p| p[..3].iter().any(|&c| c > 30))
    };
    assert!(visible(&poster));

    let start = Instant::now();
    let mut first = None;
    while start.elapsed() < Duration::from_secs(30) {
        let decoded = backend.poll_video_streams();
        let stream = &backend.videos[&path];
        assert!(!stream.player.failed(), "decoder failed");
        if decoded > 0 {
            let pixels = render_pixels(&backend, stream);
            if visible(&pixels)
                && pixels != poster
                && first.get_or_insert_with(|| pixels.clone()) != &pixels
            {
                eprintln!(
                    "Visible motion, zero copy = {}, elapsed = {:?}",
                    stream.zero_copy_active,
                    start.elapsed()
                );
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("poster was never replaced with visible, moving video");
}
