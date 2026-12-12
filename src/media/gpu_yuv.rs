//! GPU YUV420P -> RGBA8 video compositor over `wgpu` + `vello::Renderer::override_image`.
//!
//! Decoded planar `Yuv420p` frames are uploaded directly to persistent `R8Unorm`
//! GPU textures (1.5 bytes/pixel, zero CPU `swscale`), converted to `Rgba8Unorm`
//! by a single WGSL compute pass (supporting BT.601 / BT.709 / BT.2020 in both
//! limited and full range), and bound into Vello via `Renderer::override_image`.
//! Because Vello resolves `override_image` by `peniko::Blob::id()`, `<video>`
//! stays in Blitz's exact CSS stacking order (`object-fit`, `border-radius`,
//! player controls, captions) without re-painting the DOM on steady-state frames.

use crate::media::mse::{DecodedVideoFrame, VideoFramePixels};
use std::collections::{HashMap, HashSet};
use vello::{Renderer, wgpu};

const YUV420_TO_RGBA_WGSL: &str = r#"
struct Params {
    width: u32,
    height: u32,
    color_space: u32, // 0 = BT.601, 1 = BT.709, 2 = BT.2020
    full_range: u32,  // 0 = limited (video/TV), 1 = full (JPEG)
}

@group(0) @binding(0) var y_tex: texture_2d<f32>;
@group(0) @binding(1) var u_tex: texture_2d<f32>;
@group(0) @binding(2) var v_tex: texture_2d<f32>;
@group(0) @binding(3) var out_tex: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(4) var<uniform> params: Params;

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.width || gid.y >= params.height) {
        return;
    }

    let y_raw = textureLoad(y_tex, vec2<i32>(i32(gid.x), i32(gid.y)), 0).r;
    let uv_coord = vec2<i32>(i32(gid.x >> 1u), i32(gid.y >> 1u));
    let u_raw = textureLoad(u_tex, uv_coord, 0).r;
    let v_raw = textureLoad(v_tex, uv_coord, 0).r;

    var yv: f32;
    var cb: f32;
    var cr: f32;
    if (params.full_range != 0u) {
        yv = y_raw;
        cb = u_raw - 0.5;
        cr = v_raw - 0.5;
    } else {
        yv = clamp((y_raw - 16.0 / 255.0) * (255.0 / 219.0), 0.0, 1.0);
        cb = (u_raw - 128.0 / 255.0) * (255.0 / 224.0);
        cr = (v_raw - 128.0 / 255.0) * (255.0 / 224.0);
    }

    var kr: f32 = 0.299;
    var kb: f32 = 0.114;
    if (params.color_space == 1u) {
        kr = 0.2126;
        kb = 0.0722;
    } else if (params.color_space == 2u) {
        kr = 0.2627;
        kb = 0.0593;
    }
    let kg = 1.0 - kr - kb;

    let r = clamp(yv + 2.0 * (1.0 - kr) * cr, 0.0, 1.0);
    let g = clamp(yv - (2.0 * kb * (1.0 - kb) / kg) * cb - (2.0 * kr * (1.0 - kr) / kg) * cr, 0.0, 1.0);
    let b = clamp(yv + 2.0 * (1.0 - kb) * cb, 0.0, 1.0);

    textureStore(out_tex, vec2<i32>(i32(gid.x), i32(gid.y)), vec4<f32>(r, g, b, 1.0));
}
"#;

/// A decoded video frame paired with its stable Vello `ImageData` handle (`Blob::id()`).
#[derive(Clone)]
pub(crate) struct PendingGpuVideoFrame {
    pub(crate) image_handle: peniko::ImageData,
    pub(crate) frame: DecodedVideoFrame,
}

struct GpuYuvPipeline {
    bind_group_layout: wgpu::BindGroupLayout,
    compute_pipeline: wgpu::ComputePipeline,
}

impl GpuYuvPipeline {
    fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("aurora-yuv420-to-rgba"),
            source: wgpu::ShaderSource::Wgsl(YUV420_TO_RGBA_WGSL.into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("aurora-yuv420-bgl"),
            entries: &[
                tex_r8_entry(0),
                tex_r8_entry(1),
                tex_r8_entry(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("aurora-yuv420-pl"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let compute_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("aurora-yuv420-pipeline"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });

        Self {
            bind_group_layout,
            compute_pipeline,
        }
    }
}

fn tex_r8_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

struct GpuVideoSlot {
    width: u32,
    height: u32,
    y_tex: wgpu::Texture,
    u_tex: wgpu::Texture,
    v_tex: wgpu::Texture,
    out_tex: wgpu::Texture,
    params_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    vello_image: peniko::ImageData,
}

impl GpuVideoSlot {
    fn new(
        device: &wgpu::Device,
        pipeline: &GpuYuvPipeline,
        image_handle: peniko::ImageData,
        width: u32,
        height: u32,
    ) -> Self {
        let cw = width.div_ceil(2).max(1);
        let ch = height.div_ceil(2).max(1);

        let y_tex = create_r8_texture(device, "aurora-video-y", width, height);
        let u_tex = create_r8_texture(device, "aurora-video-u", cw, ch);
        let v_tex = create_r8_texture(device, "aurora-video-v", cw, ch);
        let out_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("aurora-video-rgba"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let params_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("aurora-video-params"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let y_view = y_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let u_view = u_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let v_view = v_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let out_view = out_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("aurora-video-bg"),
            layout: &pipeline.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&y_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&u_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&v_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&out_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: params_buf.as_entire_binding(),
                },
            ],
        });

        Self {
            width,
            height,
            y_tex,
            u_tex,
            v_tex,
            out_tex,
            params_buf,
            bind_group,
            vello_image: image_handle,
        }
    }
}

fn create_r8_texture(device: &wgpu::Device, label: &str, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// Manages GPU YUV420P->RGBA8 conversion pipelines and Vello `override_image`
/// texture registrations for one `wgpu::Device` / `vello::Renderer`.
#[derive(Default)]
pub(crate) struct GpuVideoCompositor {
    pipeline: Option<GpuYuvPipeline>,
    slots: HashMap<u64, GpuVideoSlot>,
}

impl GpuVideoCompositor {
    /// Upload queued video frames to GPU textures, convert planar YUV420P frames
    /// to RGBA8 on GPU, and mark their Vello override handles dirty.
    pub(crate) fn upload_frames(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut Renderer,
        pending: Vec<PendingGpuVideoFrame>,
    ) {
        if pending.is_empty() {
            return;
        }
        let pipeline = self
            .pipeline
            .get_or_insert_with(|| GpuYuvPipeline::new(device));

        let mut encoder: Option<wgpu::CommandEncoder> = None;

        for item in pending {
            let w = item.frame.width;
            let h = item.frame.height;
            if w == 0 || h == 0 {
                continue;
            }
            let blob_id = item.image_handle.data.id();
            let needs_create = self
                .slots
                .get(&blob_id)
                .is_none_or(|s| s.width != w || s.height != h);

            if needs_create {
                if let Some(old) = self.slots.remove(&blob_id) {
                    renderer.override_image(&old.vello_image, None);
                }
                let slot = GpuVideoSlot::new(device, pipeline, item.image_handle.clone(), w, h);
                let tex_base = wgpu::TexelCopyTextureInfoBase {
                    texture: slot.out_tex.clone(),
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                };
                renderer.override_image(&slot.vello_image, Some(tex_base));
                self.slots.insert(blob_id, slot);
            }

            let slot = self.slots.get(&blob_id).unwrap();
            match &item.frame.pixels {
                VideoFramePixels::Yuv420p {
                    y,
                    u,
                    v,
                    color_space,
                    full_range,
                } => {
                    let cw = w.div_ceil(2).max(1);
                    let ch = h.div_ceil(2).max(1);
                    write_r8_plane(queue, &slot.y_tex, y, w, h);
                    write_r8_plane(queue, &slot.u_tex, u, cw, ch);
                    write_r8_plane(queue, &slot.v_tex, v, cw, ch);

                    let params_words: [u32; 4] = [w, h, *color_space as u32, u32::from(*full_range)];
                    let mut params_bytes = [0u8; 16];
                    for (i, word) in params_words.iter().enumerate() {
                        params_bytes[i * 4..i * 4 + 4].copy_from_slice(&word.to_ne_bytes());
                    }
                    queue.write_buffer(&slot.params_buf, 0, &params_bytes);

                    let enc = encoder.get_or_insert_with(|| {
                        device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("aurora-video-yuv-convert"),
                        })
                    });
                    let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("aurora-yuv420-pass"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&pipeline.compute_pipeline);
                    pass.set_bind_group(0, &slot.bind_group, &[]);
                    pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
                }
                VideoFramePixels::Rgba8(blob) => {
                    let expected = (w as usize) * (h as usize) * 4;
                    if blob.as_ref().len() >= expected {
                        queue.write_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: &slot.out_tex,
                                mip_level: 0,
                                origin: wgpu::Origin3d::ZERO,
                                aspect: wgpu::TextureAspect::All,
                            },
                            &blob.as_ref()[..expected],
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(w * 4),
                                rows_per_image: Some(h),
                            },
                            wgpu::Extent3d {
                                width: w,
                                height: h,
                                depth_or_array_layers: 1,
                            },
                        );
                    }
                }
            }
            renderer.mark_override_image_dirty(&slot.vello_image);
        }

        if let Some(enc) = encoder {
            queue.submit(std::iter::once(enc.finish()));
        }
    }

    /// Unregister any GPU video texture slots whose `Blob::id()` is no longer
    /// referenced by the active document (e.g. after ABR quality switch or navigation).
    pub(crate) fn retain_handles(&mut self, renderer: &mut Renderer, active_ids: &HashSet<u64>) {
        let stale: Vec<u64> = self
            .slots
            .keys()
            .copied()
            .filter(|id| !active_ids.contains(id))
            .collect();
        for id in stale {
            if let Some(slot) = self.slots.remove(&id) {
                renderer.override_image(&slot.vello_image, None);
            }
        }
    }
}

fn write_r8_plane(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    data: &[u8],
    width: u32,
    height: u32,
) {
    let expected = (width as usize) * (height as usize);
    if data.len() < expected {
        return;
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &data[..expected],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}
