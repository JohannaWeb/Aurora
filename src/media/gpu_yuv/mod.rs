//! GPU YUV420P -> RGBA8 video compositor over `wgpu` + `vello::Renderer::override_image`.
//!
//! Decoded planar `Yuv420p` frames are uploaded directly to persistent `R8Unorm`
//! GPU textures (1.5 bytes/pixel, zero CPU `swscale`), converted to `Rgba8Unorm`
//! by a single WGSL compute pass (supporting BT.601 / BT.709 / BT.2020 in both
//! limited and full range), and bound into Vello via `Renderer::override_image`.
//! Because Vello resolves `override_image` by `peniko::Blob::id()`, `<video>`
//! stays in Blitz's exact CSS stacking order (`object-fit`, `border-radius`,
//! player controls, captions) without re-painting the DOM on steady-state frames.

mod pipeline;

use crate::media::video_frame::{DecodedVideoFrame, VideoFramePixels};
use pipeline::{GpuVideoSlot, GpuYuvPipeline};
use std::collections::{HashMap, HashSet};
use vello::{Renderer, wgpu};

/// A decoded video frame paired with its stable Vello `ImageData` handle (`Blob::id()`).
#[derive(Clone)]
pub(crate) struct PendingGpuVideoFrame {
    pub(crate) image_handle: peniko::ImageData,
    pub(crate) frame: DecodedVideoFrame,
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

                    let params_words: [u32; 4] =
                        [w, h, *color_space as u32, u32::from(*full_range)];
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
