use super::block::{fill_inferred_durations, parse_block, parse_block_group};
use super::ebml::{
    BLOCK_GROUP_ID, CHAPTERS_ID, CLUSTER_ID, CLUSTER_TIMECODE_ID, CUES_ID, EBML_ID, EbmlRead,
    INFO_ID, SEGMENT_ID, SIMPLE_BLOCK_ID, TRACKS_ID, read_ebml_id, read_ebml_size, read_ebml_uint,
    ticks_to_us,
};
use super::{ActiveCluster, WebMByteStreamParser};
use crate::media::bytestream::{MediaSegmentParseResult, ParseError};

impl WebMByteStreamParser {
    pub(super) fn parse_cluster_segment(
        &mut self,
        buf: &[u8],
    ) -> Result<MediaSegmentParseResult, ParseError> {
        let mut pos = 0usize;
        let mut out = MediaSegmentParseResult::default();

        // Start a new Cluster if we aren't currently inside one.
        if self.active_cluster.is_none() {
            let (id, after_id) = match read_ebml_id(buf, pos) {
                EbmlRead::Ok(v) => v,
                EbmlRead::Incomplete => return Ok(out),
                EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
            };
            if id != CLUSTER_ID {
                return Err(ParseError::Corrupted(
                    "WebM media segment must begin with a Cluster element".into(),
                ));
            }
            let (cluster_size_opt, cluster_body_start) = match read_ebml_size(buf, after_id) {
                EbmlRead::Ok(v) => v,
                EbmlRead::Incomplete => return Ok(out),
                EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
            };

            // W3C WebM §4: Timecode (0xE7) MUST appear before any Block or SimpleBlock.
            let (first_child_id, after_tc_id) = match read_ebml_id(buf, cluster_body_start) {
                EbmlRead::Ok(v) => v,
                EbmlRead::Incomplete => return Ok(out),
                EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
            };
            if first_child_id != CLUSTER_TIMECODE_ID {
                return Err(ParseError::Corrupted(
                    "WebM Cluster must begin with a Timecode element".into(),
                ));
            }
            let (tc_size_opt, tc_payload_start) = match read_ebml_size(buf, after_tc_id) {
                EbmlRead::Ok(v) => v,
                EbmlRead::Incomplete => return Ok(out),
                EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
            };
            let tc_size = tc_size_opt.ok_or_else(|| {
                ParseError::Corrupted("WebM Cluster Timecode cannot have unknown size".into())
            })?;
            let tc_end = tc_payload_start
                .checked_add(tc_size)
                .ok_or_else(|| ParseError::Corrupted("Timecode size overflow".into()))?;
            if tc_end > buf.len() {
                return Ok(out);
            }
            let tc_ticks = read_ebml_uint(&buf[tc_payload_start..tc_end])
                .ok_or_else(|| ParseError::Corrupted("invalid Cluster Timecode integer".into()))?;
            let base_time_us = ticks_to_us(tc_ticks as i64, self.timestamp_scale_ns);

            let header_consumed = tc_end - cluster_body_start;
            let remaining_bytes = match cluster_size_opt {
                Some(total) => {
                    if header_consumed > total {
                        return Err(ParseError::Corrupted(
                            "WebM Cluster Timecode exceeds Cluster size".into(),
                        ));
                    }
                    Some(total - header_consumed)
                }
                None => None,
            };

            pos = tc_end;
            self.cluster_seen = true;
            self.active_cluster = Some(ActiveCluster {
                base_time_us,
                remaining_bytes,
            });
        }

        // Parse complete SimpleBlock / BlockGroup elements inside the active Cluster.
        let mut completed = false;
        while let Some(cluster) = self.active_cluster.as_mut() {
            if cluster.remaining_bytes == Some(0) {
                completed = true;
                self.active_cluster = None;
                break;
            }
            if pos >= buf.len() {
                break;
            }
            let elem_start = pos;
            let (child_id, after_id) = match read_ebml_id(buf, pos) {
                EbmlRead::Ok(v) => v,
                EbmlRead::Incomplete => break,
                EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
            };

            // For unknown-size Clusters, a top-level element signals end of this Cluster.
            if cluster.remaining_bytes.is_none()
                && matches!(
                    child_id,
                    EBML_ID | SEGMENT_ID | CLUSTER_ID | CUES_ID | CHAPTERS_ID | INFO_ID | TRACKS_ID
                )
            {
                completed = true;
                self.active_cluster = None;
                pos = elem_start;
                break;
            }

            let (size_opt, payload_start) = match read_ebml_size(buf, after_id) {
                EbmlRead::Ok(v) => v,
                EbmlRead::Incomplete => break,
                EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
            };
            let Some(sz) = size_opt else {
                return Err(ParseError::Corrupted(
                    "unknown-size element inside WebM Cluster".into(),
                ));
            };
            let elem_end = payload_start
                .checked_add(sz)
                .ok_or_else(|| ParseError::Corrupted("Cluster child size overflow".into()))?;
            if elem_end > buf.len() {
                break;
            }

            let elem_total = elem_end - elem_start;
            if let Some(rem) = cluster.remaining_bytes.as_mut() {
                if elem_total > *rem {
                    return Err(ParseError::Corrupted(
                        "WebM Cluster child exceeds Cluster boundary".into(),
                    ));
                }
                *rem -= elem_total;
            }

            let base_time_us = cluster.base_time_us;
            let payload = &buf[payload_start..elem_end];
            match child_id {
                SIMPLE_BLOCK_ID => {
                    parse_block(
                        payload,
                        true,
                        None,
                        false,
                        base_time_us,
                        self.timestamp_scale_ns,
                        &self.tracks,
                        &mut out.coded_frames,
                    )?;
                }
                BLOCK_GROUP_ID => {
                    parse_block_group(
                        payload,
                        base_time_us,
                        self.timestamp_scale_ns,
                        &self.tracks,
                        &mut out.coded_frames,
                    )?;
                }
                _ => {
                    // Ignore Position, PrevSize, SilentTracks, Void, etc.
                }
            }

            pos = elem_end;
            if self
                .active_cluster
                .as_ref()
                .is_some_and(|c| c.remaining_bytes == Some(0))
            {
                completed = true;
                self.active_cluster = None;
                break;
            }
        }

        // Fill in duration for any frame whose container omitted BlockDuration and
        // DefaultDuration, using the delta to the next frame on the same track.
        fill_inferred_durations(&mut out.coded_frames);

        out.consumed = pos;
        out.completed_segment = completed;
        Ok(out)
    }
}
