use blitz_dom::NodeId;

use crate::dom::NodePtr;
use crate::media::gpu_yuv::PendingGpuVideoFrame;
use crate::media::video_frame::DecodedVideoFrame;

use std::collections::HashSet;
use std::sync::Arc;

use super::BlitzDocument;

impl BlitzDocument {
    /// Uploads a decoded RGBA8 raster frame (e.g. from a `<video>` element) directly
    /// into the Blitz element's `SpecialElementData::Image` so `blitz-paint` composites
    /// it in exact CSS stacking order with `object-fit` and border-radius clipping.
    ///
    /// Returns `true` when the node exists and was updated. Only marks layout dirty
    /// when the intrinsic `(width, height)` changed (e.g. first frame or quality switch),
    /// keeping steady-state 30/60fps playback free of DOM/style reflows.
    pub fn set_element_raster_frame(
        &mut self,
        node: &NodePtr,
        width: u32,
        height: u32,
        data: peniko::Blob<u8>,
    ) -> bool {
        let Some(blitz_id) = self.blitz_node_id_for_dom(node) else {
            return false;
        };
        let mut document = self.page.document_mut();
        let blitz_node = document.get_node_mut(blitz_id);
        let Some(element) = blitz_node.and_then(|node| node.element_data_mut()) else {
            return false;
        };
        let same_dims = element
            .raster_image_data()
            .is_some_and(|img| img.width == width && img.height == height);
        element.special_data = blitz_dom::node::SpecialElementData::Image(Box::new(
            blitz_dom::node::ImageData::Raster(blitz_dom::node::RasterImageData {
                width,
                height,
                data,
            }),
        ));
        if !same_dims {
            self.needs_resolve = true;
        }
        true
    }

    /// Queue a decoded video frame (planar YUV420P or RGBA8) for GPU upload on
    /// `node`. Keeps the same `peniko::Blob::id()` across steady-state frames
    /// at the same `(width, height)` so Blitz layout and `paint_to_scene` are
    /// completely skipped during steady-state playback.
    pub(crate) fn queue_video_frame(&mut self, node: &NodePtr, frame: DecodedVideoFrame) -> bool {
        let Some(blitz_id) = self.blitz_node_id_for_dom(node) else {
            return false;
        };
        let w = frame.width;
        let h = frame.height;
        if w == 0 || h == 0 {
            return false;
        }
        let has_current_handle = self
            .video_image_handles
            .get(&blitz_id)
            .is_some_and(|(hw, hh, _)| *hw == w && *hh == h)
            && self.element_has_raster_frame(node);

        let image_handle = if has_current_handle {
            self.video_image_handles[&blitz_id].2.clone()
        } else {
            // Empty placeholder blob whose unique `Blob::id()` is overridden in
            // Vello with the GPU-converted `Rgba8Unorm` texture.
            let placeholder = peniko::Blob::new(Arc::new(&[] as &'static [u8]));
            let handle = peniko::ImageData {
                data: placeholder.clone(),
                format: peniko::ImageFormat::Rgba8,
                alpha_type: peniko::ImageAlphaType::Alpha,
                width: w,
                height: h,
            };
            if !self.set_element_raster_frame(node, w, h, placeholder) {
                return false;
            }
            // Force a fresh `paint_to_scene` so the scene picks up the new `Blob::id()`.
            self.needs_resolve = true;
            self.video_image_handles
                .insert(blitz_id, (w, h, handle.clone()));
            handle
        };

        self.latest_video_frames.insert(blitz_id, frame.clone());
        self.pending_gpu_video_frames.insert(
            blitz_id,
            PendingGpuVideoFrame {
                image_handle,
                frame,
            },
        );
        true
    }

    /// Drain queued video frames to upload to GPU textures before Vello renders.
    pub(crate) fn take_pending_gpu_video_frames(&mut self) -> Vec<PendingGpuVideoFrame> {
        self.pending_gpu_video_frames
            .drain()
            .map(|(_, v)| v)
            .collect()
    }

    pub(crate) fn has_pending_gpu_video_frames(&self) -> bool {
        !self.pending_gpu_video_frames.is_empty()
    }

    /// Active video `Blob::id()` handles currently referenced by this document.
    pub(crate) fn active_video_blob_ids(&self) -> HashSet<u64> {
        self.video_image_handles
            .values()
            .map(|(_, _, img)| img.data.id())
            .collect()
    }

    /// Convert any queued planar YUV420P video frames to CPU RGBA8 for the
    /// headless screenshot renderer (`VelloImageRenderer`), which does not
    /// expose `Renderer::override_image`.
    pub(crate) fn materialize_video_frames_to_cpu_rgba(&mut self) {
        if self.latest_video_frames.is_empty() {
            return;
        }
        let entries: Vec<(NodeId, DecodedVideoFrame)> = self
            .latest_video_frames
            .iter()
            .map(|(&id, f)| (id, f.clone()))
            .collect();
        for (blitz_id, frame) in entries {
            let rgba = frame.to_rgba8_blob();
            if let Some(blitz_node) = self.inner_mut().get_node_mut(blitz_id)
                && let Some(element) = blitz_node.element_data_mut()
            {
                element.special_data = blitz_dom::node::SpecialElementData::Image(Box::new(
                    blitz_dom::node::ImageData::Raster(blitz_dom::node::RasterImageData {
                        width: frame.width,
                        height: frame.height,
                        data: rgba,
                    }),
                ));
            }
        }
        self.pending_gpu_video_frames.clear();
    }

    /// Returns `true` when the Blitz node for `node` currently holds a raster image frame.
    pub fn element_has_raster_frame(&self, node: &NodePtr) -> bool {
        let Some(blitz_id) = self.blitz_node_id_for_dom(node) else {
            return false;
        };
        self.inner()
            .get_node(blitz_id)
            .and_then(|n| n.element_data())
            .and_then(|e| e.raster_image_data())
            .is_some()
    }
}
