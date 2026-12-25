// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! GPU image renderer, for cover art.
//!
//! Each [`Image`] is uploaded once into its own texture and reused for as long as the
//! same `Arc` is passed, like waveform summaries; textures not drawn in a frame are
//! dropped.

use std::collections::HashMap;
use std::sync::Arc;

use crate::scene::{Image, ImageView};

/// Uniform stride per view; dynamic offsets must be multiples of this.
const VIEW_STRIDE: u64 = 256;

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ViewUniform {
    rect: [f32; 4],
    viewport: [f32; 2],
    radius: f32,
    opacity: f32,
}

struct Uploaded {
    /// Keeps the image alive, so its address (the cache key) stays unique.
    _data: Arc<Image>,
    bind_group: wgpu::BindGroup,
    used: bool,
}

pub struct ImageRenderer {
    pipeline: wgpu::RenderPipeline,
    view_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    views: wgpu::Buffer,
    views_bind_group: wgpu::BindGroup,
    view_capacity: usize,
    uploaded: HashMap<usize, Uploaded>,
    /// This frame's draws: (cache key, uniform offset).
    draws: Vec<(usize, u32)>,
}

impl ImageRenderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("image.wgsl"));
        let view_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("image view"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(
                        std::mem::size_of::<ViewUniform>() as u64
                    ),
                },
                count: None,
            }],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("image texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("image"),
            bind_group_layouts: &[Some(&view_layout), Some(&texture_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("image"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("image"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let view_capacity = 16;
        let (views, views_bind_group) = create_views(device, &view_layout, view_capacity);
        Self {
            pipeline,
            view_layout,
            texture_layout,
            sampler,
            views,
            views_bind_group,
            view_capacity,
            uploaded: HashMap::new(),
            draws: Vec::new(),
        }
    }

    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        views: &[ImageView],
        width: u32,
        height: u32,
    ) {
        for entry in self.uploaded.values_mut() {
            entry.used = false;
        }
        self.draws.clear();
        if views.len() > self.view_capacity {
            self.view_capacity = views.len().next_power_of_two();
            (self.views, self.views_bind_group) =
                create_views(device, &self.view_layout, self.view_capacity);
        }
        let mut uniforms = vec![0u8; views.len() * VIEW_STRIDE as usize];
        for (i, view) in views.iter().enumerate() {
            if view.width <= 0.0 || view.height <= 0.0 {
                continue;
            }
            let key = Arc::as_ptr(&view.data) as usize;
            if !self.uploaded.contains_key(&key) {
                let Some(uploaded) = self.upload(device, queue, &view.data) else {
                    continue;
                };
                self.uploaded.insert(key, uploaded);
            }
            if let Some(uploaded) = self.uploaded.get_mut(&key) {
                uploaded.used = true;
            }
            let uniform = ViewUniform {
                rect: [view.x, view.y, view.width, view.height],
                viewport: [width as f32, height as f32],
                radius: view.radius,
                opacity: view.opacity,
            };
            let offset = i * VIEW_STRIDE as usize;
            uniforms[offset..offset + std::mem::size_of::<ViewUniform>()]
                .copy_from_slice(bytemuck::bytes_of(&uniform));
            self.draws.push((key, offset as u32));
        }
        if !uniforms.is_empty() {
            queue.write_buffer(&self.views, 0, &uniforms);
        }
        self.uploaded.retain(|_, entry| entry.used);
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.draws.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        for &(key, offset) in &self.draws {
            let Some(uploaded) = self.uploaded.get(&key) else {
                continue;
            };
            pass.set_bind_group(0, &self.views_bind_group, &[offset]);
            pass.set_bind_group(1, &uploaded.bind_group, &[]);
            pass.draw(0..6, 0..1);
        }
    }

    fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &Arc<Image>,
    ) -> Option<Uploaded> {
        if data.width == 0
            || data.height == 0
            || data.rgba.len() != data.width as usize * data.height as usize * 4
        {
            return None;
        }
        let size = wgpu::Extent3d {
            width: data.width,
            height: data.height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("image"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // Images are sRGB-encoded; sampling linearises them for blending.
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &data.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(data.width * 4),
                rows_per_image: Some(data.height),
            },
            size,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("image"),
            layout: &self.texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        Some(Uploaded {
            _data: Arc::clone(data),
            bind_group,
            used: true,
        })
    }
}

fn create_views(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    capacity: usize,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("image views"),
        size: capacity as u64 * VIEW_STRIDE,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("image views"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &buffer,
                offset: 0,
                size: wgpu::BufferSize::new(std::mem::size_of::<ViewUniform>() as u64),
            }),
        }],
    });
    (buffer, bind_group)
}
