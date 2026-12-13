use super::{AppendMode, AppendResult, AppendState, SourceBufferProcessor};
use crate::media::bytestream::{InitSegmentInfo, ParseError, SegmentType, parser_for_mime};
use crate::media::coded_frame::{TrackInfo, TrackType, us_to_secs};
use crate::media::track_buffer::TrackBuffer;

impl SourceBufferProcessor {
    /// Append `bytes` to `[[input buffer]]` and execute the W3C MSE §3.5.1 Segment Parser Loop.
    pub(crate) fn append_and_parse(&mut self, bytes: &[u8]) -> AppendResult {
        self.input_buffer.extend_from_slice(bytes);

        let mut res = AppendResult {
            append_error: None,
            init_segment_received: false,
            init_duration_secs: None,
            highest_end_secs: None,
            new_tracks: Vec::new(),
            timestamp_offset_secs: self.timestamp_offset_secs(),
            timestamp_offset_updated: false,
            has_buffered_frames: false,
        };

        loop {
            // Step 1: If [[input buffer]] is empty, jump to need more data.
            if self.input_buffer.is_empty() {
                break;
            }

            // Step 3: Remove leading bytes that the byte stream spec says MUST be ignored.
            match self.parser.skip_ignored_bytes(&self.input_buffer) {
                Ok(n) if n > 0 => {
                    self.input_buffer.drain(..n);
                    if self.input_buffer.is_empty() {
                        break;
                    }
                }
                Ok(_) => {}
                Err(ParseError::Incomplete) => break,
                Err(ParseError::Corrupted(msg) | ParseError::Unsupported(msg)) => {
                    self.reset_parser_state();
                    res.append_error = Some(msg);
                    return res;
                }
            }

            // Step 4: WAITING_FOR_SEGMENT -> sniff init vs media segment.
            if self.append_state == AppendState::WaitingForSegment {
                match self.parser.sniff_segment_type(&self.input_buffer) {
                    Ok(SegmentType::InitializationSegment) => {
                        self.append_state = AppendState::ParsingInitSegment;
                        continue;
                    }
                    Ok(SegmentType::MediaSegment) => {
                        self.append_state = AppendState::ParsingMediaSegment;
                        continue;
                    }
                    Ok(SegmentType::Incomplete) => break,
                    Ok(SegmentType::Unknown) => {
                        self.reset_parser_state();
                        res.append_error = Some("unrecognized byte stream segment header".into());
                        return res;
                    }
                    Err(ParseError::Incomplete) => break,
                    Err(ParseError::Corrupted(msg) | ParseError::Unsupported(msg)) => {
                        self.reset_parser_state();
                        res.append_error = Some(msg);
                        return res;
                    }
                }
            }

            // Step 5: PARSING_INIT_SEGMENT
            if self.append_state == AppendState::ParsingInitSegment {
                match self.parser.parse_initialization_segment(&self.input_buffer) {
                    Ok((consumed, init_info)) => {
                        if let Err(msg) = self.initialization_segment_received(init_info, &mut res)
                        {
                            self.reset_parser_state();
                            res.append_error = Some(msg);
                            return res;
                        }
                        self.input_buffer.drain(..consumed);
                        self.append_state = AppendState::WaitingForSegment;
                        continue;
                    }
                    Err(ParseError::Incomplete) => break,
                    Err(ParseError::Corrupted(msg) | ParseError::Unsupported(msg)) => {
                        self.reset_parser_state();
                        res.append_error = Some(msg);
                        return res;
                    }
                }
            }

            // Step 6: PARSING_MEDIA_SEGMENT
            if self.append_state == AppendState::ParsingMediaSegment {
                // Step 6.1: If first init segment not received OR pending changeType init -> append error!
                if !self.first_init_received || self.pending_init_for_change_type {
                    self.reset_parser_state();
                    res.append_error = Some(
                        "media segment received before required initialization segment".into(),
                    );
                    return res;
                }

                match self.parser.parse_media_segment(&self.input_buffer) {
                    Ok(parsed) => {
                        if !parsed.coded_frames.is_empty()
                            && self.run_coded_frame_processing(parsed.coded_frames)
                        {
                            res.timestamp_offset_updated = true;
                        }
                        if parsed.consumed > 0 {
                            self.input_buffer.drain(..parsed.consumed);
                        }
                        if self.total_buffered_bytes() >= self.capacity_in_bytes() {
                            self.buffer_full_flag = true;
                        }
                        if !parsed.completed_segment {
                            break;
                        }
                        self.append_state = AppendState::WaitingForSegment;
                        continue;
                    }
                    Err(ParseError::Incomplete) => break,
                    Err(ParseError::Corrupted(msg) | ParseError::Unsupported(msg)) => {
                        self.reset_parser_state();
                        res.append_error = Some(msg);
                        return res;
                    }
                }
            }
        }

        res.timestamp_offset_secs = self.timestamp_offset_secs();
        let max_end_us = self
            .track_buffers
            .values()
            .map(|tb| tb.demuxer.track_buffer_ranges().highest_end_us())
            .max()
            .unwrap_or(0);
        if max_end_us > 0 {
            res.highest_end_secs = Some(us_to_secs(max_end_us));
        }
        res.has_buffered_frames = self
            .track_buffers
            .values()
            .any(|tb| tb.demuxer.frame_count() > 0);
        res
    }

    /// W3C MSE §3.5.7 Initialization Segment Received Algorithm.
    pub(super) fn initialization_segment_received(
        &mut self,
        info: InitSegmentInfo,
        out: &mut AppendResult,
    ) -> Result<(), String> {
        // Step 1: Pass duration (or +Infinity if absent in init segment) to MediaSource.
        out.init_segment_received = true;
        out.init_duration_secs = Some(match info.duration_us {
            Some(us) if us > 0 => us_to_secs(us),
            _ => f64::INFINITY,
        });

        // Step 2: Must contain at least one audio, video, or text track.
        if info.tracks.is_empty() {
            return Err("initialization segment contains no audio, video, or text tracks".into());
        }

        let counts = count_tracks(&info.tracks);
        if self.first_init_received {
            // Step 3.1: Verify track counts (and IDs if >1 track of any type) match first init segment
            // unless changeType() explicitly permitted a track configuration change.
            if !self.pending_init_for_change_type {
                if let Some(expected) = self.initial_track_counts
                    && counts != expected
                {
                    return Err(
                        "subsequent initialization segment track counts do not match".into(),
                    );
                }
                let has_multi_of_type = counts.0 > 1 || counts.1 > 1 || counts.2 > 1;
                if has_multi_of_type {
                    let mut ids: Vec<u64> = info.tracks.iter().map(|t| t.id).collect();
                    ids.sort_unstable();
                    if ids != self.initial_track_ids {
                        return Err(
                            "subsequent initialization segment track IDs do not match".into()
                        );
                    }
                }
            }
            // Step 3.3: Set need random access point flag on all track buffers to true.
            self.set_all_need_rap(true);
            // W3C MSE §3.5.7: When a subsequent init segment (e.g. ABR quality switch or
            // changeType()) changes track IDs on a single-track-per-type SourceBuffer,
            // remap the new track ID onto the EXISTING TrackBuffer (and its live
            // TrackBufferDemuxer / decoder producer) instead of creating an orphan buffer.
            for track in info.tracks {
                if self.track_buffers.contains_key(&track.id) {
                    continue;
                }
                let matching_old_id = self
                    .track_buffers
                    .iter()
                    .find(|(_, tb)| tb.demuxer.track_type() == track.track_type)
                    .map(|(&old_id, _)| old_id);
                if let Some(old_id) = matching_old_id
                    && let Some(tb) = self.track_buffers.remove(&old_id)
                {
                    self.track_buffers.insert(track.id, tb);
                } else {
                    let tb = TrackBuffer::new(&track);
                    let demux = tb.demuxer.clone();
                    self.track_buffers.insert(track.id, tb);
                    out.new_tracks.push((track, demux));
                }
            }
        } else {
            // Step 5: First initialization segment -> create TrackBuffers + TrackBufferDemuxers.
            let mut ids: Vec<u64> = info.tracks.iter().map(|t| t.id).collect();
            ids.sort_unstable();
            self.initial_track_counts = Some(counts);
            self.initial_track_ids = ids;

            for track in info.tracks {
                let tb = TrackBuffer::new(&track);
                let demux = tb.demuxer.clone();
                self.track_buffers.insert(track.id, tb);
                out.new_tracks.push((track, demux));
            }
            self.first_init_received = true;
        }

        // Step 6: Clear pending changeType flag.
        self.pending_init_for_change_type = false;
        Ok(())
    }

    /// W3C MSE §3.5.2 Reset Parser State Algorithm (`SourceBuffer.abort()`).
    pub(crate) fn reset_parser_state(&mut self) {
        if self.append_state == AppendState::ParsingMediaSegment
            && !self.input_buffer.is_empty()
            && let Ok(parsed) = self.parser.parse_media_segment(&self.input_buffer)
            && !parsed.coded_frames.is_empty()
        {
            self.run_coded_frame_processing(parsed.coded_frames);
        }

        self.unset_all_track_timestamps();
        self.set_all_need_rap(true);
        if self.mode == AppendMode::Sequence {
            self.group_start_timestamp_us = Some(self.group_end_timestamp_us);
        }
        self.input_buffer.clear();
        self.parser.reset_media_segment_state();
        self.append_state = AppendState::WaitingForSegment;
    }

    /// W3C MSE §3.5.6 `SourceBuffer.changeType(type)`.
    pub(crate) fn change_type(&mut self, mime_type: &str) -> Result<(), String> {
        let new_parser = parser_for_mime(mime_type)
            .ok_or_else(|| format!("unsupported MSE byte stream MIME: {mime_type}"))?;
        self.reset_parser_state();
        self.mime_type = mime_type.to_string();
        self.parser = new_parser;
        self.pending_init_for_change_type = true;
        Ok(())
    }
}

fn count_tracks(tracks: &[TrackInfo]) -> (usize, usize, usize) {
    let mut audio = 0;
    let mut video = 0;
    let mut text = 0;
    for t in tracks {
        match t.track_type {
            TrackType::Audio => audio += 1,
            TrackType::Video => video += 1,
            TrackType::Text => text += 1,
        }
    }
    (audio, video, text)
}
