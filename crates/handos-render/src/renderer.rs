//! Surface-independent draw pass. Prepared bitmaps are immutable, so the address of a live
//! allocation identifies exactly one texture, including its raster scale or thumbnail level.

use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

use crate::{
    DisplayList, TextEngine,
    bitmap::{Bitmap, KEEP_FRAMES},
    instance::{Frame, Instance},
};

pub(super) struct Renderer {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    size: [u32; 2],
    bind: wgpu::BindGroup,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    white: wgpu::BindGroup,
    textures: HashMap<usize, Texture>,
    frame_id: u64,
    frame: Frame,
    text: TextEngine,
    vertices: wgpu::Buffer,
    uploaded: Vec<Instance>,
    #[cfg(test)]
    writes: usize,
}

struct Texture {
    bitmap: Weak<Bitmap>,
    bind: wgpu::BindGroup,
    used: u64,
}

impl Renderer {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let format = format.remove_srgb_suffix();
        let shader = device.create_shader_module(wgpu::include_wgsl!("draw.wgsl"));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("overlay"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Instance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x2, 3 => Uint32, 4 => Float32,
                        5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4],
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        let layout = pipeline.get_bind_group_layout(1);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        // A shape-only frame must still bind a valid texture.
        let white = upload(
            &device,
            &queue,
            &layout,
            &sampler,
            &Bitmap {
                width: 1,
                height: 1,
                pixels: vec![255],
                mask: true,
            },
        );
        let vertices = vertex_buffer(&device, 256);
        Self {
            device,
            queue,
            pipeline,
            globals,
            size: [0, 0],
            bind,
            layout,
            sampler,
            white,
            textures: HashMap::new(),
            frame_id: 0,
            frame: Frame::default(),
            text: TextEngine::new(),
            vertices,
            uploaded: Vec::new(),
            #[cfg(test)]
            writes: 0,
        }
    }

    fn prepare(&mut self, list: &DisplayList, scale: f32) {
        self.frame.prepare(list, scale, &mut self.text);
        self.frame_id = self.frame_id.wrapping_add(1);
        let instances = &self.frame.instances;
        if self.uploaded != *instances {
            if !instances.is_empty() {
                let bytes = bytemuck::cast_slice(instances);
                if self.vertices.size() < bytes.len() as u64 {
                    self.vertices =
                        vertex_buffer(&self.device, instances.len().next_power_of_two());
                }
                self.queue.write_buffer(&self.vertices, 0, bytes);
                #[cfg(test)]
                {
                    self.writes += 1;
                }
            }
            self.uploaded.clone_from(instances);
        }
        self.textures.retain(|_, t| {
            t.bitmap.strong_count() > 0 && self.frame_id.wrapping_sub(t.used) <= KEEP_FRAMES
        });
        for bitmap in self.frame.batches.iter().filter_map(|b| b.bitmap.as_ref()) {
            let key = Arc::as_ptr(bitmap) as usize;
            let texture = self.textures.entry(key).or_insert_with(|| {
                #[cfg(test)]
                {
                    self.writes += 1;
                }
                Texture {
                    bitmap: Arc::downgrade(bitmap),
                    bind: upload(
                        &self.device,
                        &self.queue,
                        &self.layout,
                        &self.sampler,
                        bitmap,
                    ),
                    used: self.frame_id,
                }
            });
            texture.used = self.frame_id;
        }
    }

    pub fn render(&mut self, target: &wgpu::Texture, list: &DisplayList, scale: f32) {
        let size = [target.width(), target.height()];
        if self.size != size {
            self.size = size;
            self.queue.write_buffer(
                &self.globals,
                0,
                bytemuck::cast_slice(&size.map(|n| n as f32)),
            );
            #[cfg(test)]
            {
                self.writes += 1;
            }
        }
        self.prepare(list, scale);
        let view = target.create_view(&wgpu::TextureViewDescriptor {
            format: Some(target.format().remove_srgb_suffix()),
            ..Default::default()
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("overlay"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            for batch in &self.frame.batches {
                let bind = batch
                    .bitmap
                    .as_ref()
                    .and_then(|b| self.textures.get(&(Arc::as_ptr(b) as usize)))
                    .map_or(&self.white, |t| &t.bind);
                pass.set_bind_group(1, bind, &[]);
                pass.draw(0..4, batch.range.clone());
            }
        }
        self.queue.submit([encoder.finish()]);
    }
}

fn vertex_buffer(device: &wgpu::Device, count: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("overlay instances"),
        size: (count * size_of::<Instance>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    bitmap: &Bitmap,
) -> wgpu::BindGroup {
    let size = wgpu::Extent3d {
        width: bitmap.width,
        height: bitmap.height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("overlay bitmap"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: if bitmap.mask {
            wgpu::TextureFormat::R8Unorm
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        },
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        &bitmap.pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bitmap.width * if bitmap.mask { 1 } else { 4 }),
            rows_per_image: None,
        },
        size,
    );
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("overlay bitmap"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(
                    &texture.create_view(&Default::default()),
                ),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

#[cfg(test)]
#[path = "offscreen.rs"]
mod offscreen;
