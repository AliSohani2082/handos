//! Read back the same render pass used on Wayland, with no display server or window.

use super::Renderer;
use crate::{Canvas, Panel, Prim, TextEngine, showcase};

impl Renderer {
    fn read_back(&self, texture: &wgpu::Texture) -> Vec<u8> {
        let row = texture.width() * 4;
        let stride = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(stride) * u64::from(texture.height()),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            texture.size(),
        );
        self.queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |r| sender.send(r).unwrap());
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        receiver.recv().unwrap().unwrap();
        let data = buffer.get_mapped_range(..).unwrap();
        data.chunks_exact(stride as usize)
            .flat_map(|line| line[..row as usize].iter().copied())
            .collect()
    }
}

#[test]
fn vulkan_matches_software_and_reuses_unchanged_uploads() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let adapter = match pollster::block_on(instance.request_adapter(&Default::default())) {
        Ok(adapter) => adapter,
        Err(e) => {
            eprintln!("skipping offscreen test, no Vulkan adapter ({e})");
            return;
        }
    };
    eprintln!("offscreen adapter {}", adapter.get_info().name);
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits:
            wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
        ..Default::default()
    }))
    .unwrap();
    let mut list = showcase::scene();
    // Include a rotated, translucent non-circular ellipse across several layers.
    list.0.push(Prim::Ellipse {
        panel: Panel {
            center: [276.0, 223.0],
            size: [145.0, 62.0],
            rotation: 0.68,
            radius: 0.0,
            fill: [0.5, 0.2, 0.3, 0.48],
            border: [0.4, 0.8, 0.1, 0.75],
            border_width: 4.0,
            glow: 7.0,
        },
        sweep: 0.62,
    });
    // A short, hard-plucked string takes every step of the walk along its curve.
    list.0.push(Prim::Glow {
        a: [700.0, 110.0],
        b: [760.0, 120.0],
        width: 3.0,
        glow: 20.0,
        bend: [14.0, -7.0, 4.0],
        rgba: [1.0, 0.8, 0.2, 1.0],
    });
    // Exercise buffer growth past the previous 4096-instance ceiling.
    list.0.extend(std::iter::repeat_n(
        Prim::Dot {
            at: [-4.0; 2],
            radius: 1.0,
            rgba: [1.0; 4],
        },
        4096,
    ));
    list.0.push(Prim::Dot {
        at: [12.0; 2],
        radius: 5.0,
        rgba: [1.0; 4],
    });
    let [width, height] = showcase::SIZE;
    let mut canvas = Canvas::new(width, height);
    canvas.draw(&list, 1.0, &mut TextEngine::new());
    let mut renderer = Renderer::new(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb);
    for format in [
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureFormat::Rgba8Unorm,
    ] {
        let texture = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
        });
        renderer.render(&texture, &list, 1.0);
        let writes = renderer.writes;
        renderer.render(&texture, &list, 1.0);
        assert_eq!(renderer.writes, writes);
        let actual = renderer.read_back(&texture);
        assert_eq!(actual.len(), canvas.pixels().len());
        assert_eq!(actual[((12 * width + 12) * 4 + 3) as usize], 255);
        let mut differences = [0u64; 4];
        for (i, (a, b)) in actual.iter().zip(canvas.pixels()).enumerate() {
            differences[i % 4] += u64::from(a.abs_diff(*b));
        }
        let means = differences.map(|d| d as f64 / f64::from(width * height));
        eprintln!("{format:?} mean absolute error per RGBA channel (bytes) {means:?}");
        assert!(means.into_iter().all(|d| d < 0.5));
    }
    for _ in 0..=crate::bitmap::KEEP_FRAMES {
        renderer.prepare(&Default::default(), 1.0);
    }
    assert!(renderer.textures.is_empty());
}
