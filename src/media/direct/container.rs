//! Media files, demuxed by FFmpeg into the coded frames that track buffers
//! hold. FFmpeg only sees the bytes a [`ResourceReader`] hands it.

#![deny(clippy::undocumented_unsafe_blocks)]

use super::reader::ResourceReader;
use crate::media::coded_frame::{
    CodecConfig, CodecId, CodedFrame, TrackInfo, TrackType, US_PER_SEC,
};
use crate::media::decoder_producers::ensure_ffmpeg_init;
use ffmpeg_next as ffmpeg;
use ffmpeg_next::ffi;
use std::ffi::{c_int, c_void};
use std::ptr::{NonNull, null, null_mut};
use std::sync::Arc;

const IO_BUFFER_BYTES: usize = 32 * 1024;

/// The formats FFmpeg may recognise. Others, such as playlists, can refer to
/// further URLs, which no format gets to open.
const FORMATS: &str = "mov,matroska,ogg,mp3,flac";
const PROTOCOLS: &str = "none";

pub(super) struct Container {
    // Dropped before the I/O context it reads from.
    input: ffmpeg::format::context::Input,
    io: IoContext,
    streams: Vec<Stream>,
    start_us: i64,
}

struct Stream {
    index: usize,
    time_base: ffmpeg::Rational,
    info: TrackInfo,
    last_dts_us: i64,
}

impl Container {
    pub(super) fn open(reader: ResourceReader) -> Result<Self, String> {
        if !ensure_ffmpeg_init() {
            return Err("ffmpeg init failed".into());
        }
        let mut io = IoContext::new(reader)?;
        io.update_seekable();
        let mut options = ffmpeg::Dictionary::new();
        options.set("format_whitelist", FORMATS);
        options.set("protocol_whitelist", PROTOCOLS);
        // SAFETY: the format context is freshly allocated and `io` outlives it.
        // `avformat_open_input` frees it on failure; on success `Input` owns it.
        // `options` is handed over and whatever is left of it is freed here.
        let mut input = unsafe {
            let mut context = ffi::avformat_alloc_context();
            if context.is_null() {
                return Err("avformat_alloc_context failed".into());
            }
            (*context).pb = io.context.as_ptr();
            (*context).flags |= ffi::AVFMT_FLAG_CUSTOM_IO;
            let mut options = options.disown();
            let rc = ffi::avformat_open_input(&mut context, null(), null(), &mut options);
            ffi::av_dict_free(&mut options);
            check(rc)?;
            ffmpeg::format::context::Input::wrap(context)
        };
        // SAFETY: `input` is an open format context.
        check(unsafe { ffi::avformat_find_stream_info(input.as_mut_ptr(), null_mut()) })?;

        let streams: Vec<Stream> = [ffmpeg::media::Type::Video, ffmpeg::media::Type::Audio]
            .into_iter()
            .filter_map(|kind| Stream::new(&input.streams().best(kind)?))
            .collect();
        if streams.is_empty() {
            return Err("no track can be decoded".into());
        }
        // SAFETY: `input` is an open format context.
        let start_us = unsafe { (*input.as_ptr()).start_time };
        Ok(Self {
            input,
            io,
            streams,
            // The media timeline starts at zero.
            start_us: if start_us == ffi::AV_NOPTS_VALUE {
                0
            } else {
                start_us.max(0)
            },
        })
    }

    pub(super) fn tracks(&self) -> impl Iterator<Item = &TrackInfo> {
        self.streams.iter().map(|stream| &stream.info)
    }

    pub(super) fn duration_us(&self) -> Option<i64> {
        Some(self.input.duration()).filter(|&duration| duration > 0)
    }

    /// The next frame and the index of its track, or `None` at the end.
    pub(super) fn next_frame(&mut self) -> Result<Option<(usize, CodedFrame)>, String> {
        let mut packet = ffmpeg::Packet::empty();
        loop {
            match packet.read(&mut self.input) {
                Ok(()) => {}
                Err(ffmpeg::Error::Eof) => return Ok(None),
                Err(error) => return Err(error.to_string()),
            }
            let index = packet.stream();
            if let Some(track) = self.streams.iter().position(|s| s.index == index)
                && let Some(frame) = self.streams[track].frame(&packet, self.start_us)
            {
                return Ok(Some((track, frame)));
            }
        }
    }

    /// Go on reading from the last keyframe at or before `target_us`.
    pub(super) fn seek(&mut self, target_us: i64) -> Result<(), String> {
        self.io.update_seekable();
        let target = target_us.saturating_add(self.start_us);
        self.input
            .seek(target, ..target)
            .map_err(|e| e.to_string())?;
        for stream in &mut self.streams {
            stream.last_dts_us = i64::MIN;
        }
        Ok(())
    }
}

impl Stream {
    /// `None` if there is no decoder for the stream.
    fn new(stream: &ffmpeg::Stream<'_>) -> Option<Self> {
        use ffmpeg::codec::Id;
        let parameters = stream.parameters();
        let codec_id = match parameters.id() {
            Id::H264 => CodecId::H264,
            Id::VP8 => CodecId::Vp8,
            Id::VP9 => CodecId::Vp9,
            Id::AV1 => CodecId::Av1,
            Id::AAC => CodecId::Aac,
            Id::OPUS => CodecId::Opus,
            Id::VORBIS => CodecId::Vorbis,
            Id::MP3 => CodecId::Mp3,
            Id::FLAC => CodecId::Flac,
            _ => return None,
        };
        // SAFETY: `parameters` keeps the stream's codec parameters alive, and
        // `extradata` holds `extradata_size` bytes unless it is null.
        let (extradata, width, height, sample_rate, channels) = unsafe {
            let raw = &*parameters.as_ptr();
            let size = usize::try_from(raw.extradata_size).unwrap_or(0);
            let extradata = if raw.extradata.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(raw.extradata, size).to_vec()
            };
            let channels = raw.ch_layout.nb_channels;
            (extradata, raw.width, raw.height, raw.sample_rate, channels)
        };
        let rate = stream.avg_frame_rate();
        let default_duration_us = if rate.numerator() > 0 && width > 0 {
            US_PER_SEC * i64::from(rate.denominator()) / i64::from(rate.numerator())
        } else {
            0
        };
        Some(Self {
            index: stream.index(),
            time_base: stream.time_base(),
            info: TrackInfo {
                id: stream.index() as u64,
                track_type: codec_id.track_type(),
                codec_config: Arc::new(CodecConfig {
                    codec_id,
                    extradata,
                    width: u32::try_from(width).unwrap_or(0),
                    height: u32::try_from(height).unwrap_or(0),
                    sample_rate: u32::try_from(sample_rate).unwrap_or(0),
                    channels: u16::try_from(channels).unwrap_or(0),
                    timescale: 0,
                }),
                default_duration_us,
                language: String::new(),
            },
            last_dts_us: i64::MIN,
        })
    }

    fn frame(&mut self, packet: &ffmpeg::Packet, start_us: i64) -> Option<CodedFrame> {
        let data = packet.data()?.to_vec();
        let pts = self.to_us(packet.pts().or(packet.dts())?) - start_us;
        // Track buffers are in decode order.
        let dts = packet.dts().map_or(pts, |dts| self.to_us(dts) - start_us);
        self.last_dts_us = dts.max(self.last_dts_us);
        let duration = match packet.duration() {
            0 => self.info.default_duration_us,
            duration => self.to_us(duration),
        };
        Some(CodedFrame {
            pts_us: pts,
            dts_us: self.last_dts_us,
            duration_us: duration.max(0),
            is_keyframe: packet.is_key() || self.info.track_type == TrackType::Audio,
            data,
            codec_config: Arc::clone(&self.info.codec_config),
        })
    }

    fn to_us(&self, ticks: i64) -> i64 {
        let us =
            i128::from(ticks) * i128::from(US_PER_SEC) * i128::from(self.time_base.numerator())
                / i128::from(self.time_base.denominator().max(1));
        i64::try_from(us).unwrap_or(if us < 0 { i64::MIN / 2 } else { i64::MAX / 2 })
    }
}

fn check(rc: c_int) -> Result<(), String> {
    if rc < 0 {
        return Err(ffmpeg::Error::from(rc).to_string());
    }
    Ok(())
}

/// An `AVIOContext` that reads from a boxed [`ResourceReader`].
struct IoContext {
    context: NonNull<ffi::AVIOContext>,
    reader: NonNull<ResourceReader>,
}

impl IoContext {
    fn new(reader: ResourceReader) -> Result<Self, String> {
        let reader = NonNull::from(Box::leak(Box::new(reader)));
        // SAFETY: the buffer comes from `av_malloc` as FFmpeg requires, and the
        // callbacks get `reader`, which lives until `drop` has freed the
        // context. A null buffer makes the context unusable, so it is checked.
        let context = unsafe {
            let buffer = ffi::av_malloc(IO_BUFFER_BYTES).cast::<u8>();
            if buffer.is_null() {
                null_mut()
            } else {
                ffi::avio_alloc_context(
                    buffer,
                    IO_BUFFER_BYTES as c_int,
                    0,
                    reader.as_ptr().cast(),
                    Some(read_packet),
                    None,
                    Some(seek),
                )
            }
        };
        match NonNull::new(context) {
            Some(context) => Ok(Self { context, reader }),
            None => {
                // SAFETY: `reader` was leaked above and nothing else refers to it.
                drop(unsafe { Box::from_raw(reader.as_ptr()) });
                Err("avio_alloc_context failed".into())
            }
        }
    }
}

impl IoContext {
    /// Tell FFmpeg whether it can go anywhere in the file. It can't while the
    /// end is unknown: it would wait for all of a stream that has none.
    fn update_seekable(&mut self) {
        // SAFETY: both live until `drop`, and FFmpeg, which also uses them, only
        // does so in calls on this thread.
        unsafe {
            let seekable = self.reader.as_ref().has_random_access();
            self.context.as_mut().seekable = if seekable {
                ffi::AVIO_SEEKABLE_NORMAL
            } else {
                0
            };
        }
    }
}

impl Drop for IoContext {
    fn drop(&mut self) {
        // SAFETY: the context and its (possibly reallocated) buffer are owned
        // here and the format context using them is gone, so the callbacks no
        // longer run and `reader` can be freed too.
        unsafe {
            let mut context = self.context.as_ptr();
            ffi::av_freep((&raw mut (*context).buffer).cast());
            ffi::avio_context_free(&mut context);
            drop(Box::from_raw(self.reader.as_ptr()));
        }
    }
}

unsafe extern "C" fn read_packet(reader: *mut c_void, buffer: *mut u8, size: c_int) -> c_int {
    let size = usize::try_from(size).unwrap_or(0);
    // SAFETY: FFmpeg passes the reader given to `avio_alloc_context` and a
    // buffer of `size` writable bytes, and calls from one thread at a time.
    let (reader, out) = unsafe {
        buffer.write_bytes(0, size);
        (
            &mut *reader.cast::<ResourceReader>(),
            std::slice::from_raw_parts_mut(buffer, size),
        )
    };
    match reader.read(out) {
        Ok(0) => ffi::AVERROR_EOF,
        Ok(count) => count as c_int,
        Err(error) => {
            log::warn!(target: "aurora::media", "[MEDIA] read failed: {error}");
            ffi::AVERROR(ffi::EIO)
        }
    }
}

unsafe extern "C" fn seek(reader: *mut c_void, offset: i64, whence: c_int) -> i64 {
    // SAFETY: as for `read_packet`.
    let reader = unsafe { &mut *reader.cast::<ResourceReader>() };
    let length = reader
        .length()
        .and_then(|length| i64::try_from(length).ok());
    let base = match whence & !ffi::AVSEEK_FORCE {
        ffi::AVSEEK_SIZE => return length.unwrap_or(-1),
        ffi::SEEK_SET => Some(0),
        ffi::SEEK_CUR => i64::try_from(reader.position()).ok(),
        ffi::SEEK_END => length,
        _ => None,
    };
    let target = base.and_then(|base| u64::try_from(base.checked_add(offset)?).ok());
    match target {
        Some(target) => {
            reader.seek(target);
            target as i64
        }
        None => -1,
    }
}

#[cfg(test)]
mod tests {
    use super::Container;
    use crate::identity::Capabilities;
    use crate::media::direct::reader::ResourceReader;
    use crate::media::direct::{MediaAccess, MediaResource, Shared};
    use std::sync::Arc;

    fn open(bytes: &[u8]) -> Result<Container, String> {
        let access = MediaAccess {
            capabilities: Capabilities::sandboxed(),
            document_url: "about:blank".into(),
        };
        let resource = MediaResource::Bytes(bytes.into());
        let shared = Arc::new(Shared::default());
        Container::open(ResourceReader::open(&resource, &access, &shared)?)
    }

    #[test]
    fn formats_that_refer_to_other_resources_are_not_recognised() {
        // The second is for formats that this FFmpeg was built without.
        let refused = [
            "Invalid argument",
            "Invalid data found when processing input",
        ];
        for file in [
            "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=x\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 5004 RTP/AVP 0\r\n",
            "ffconcat version 1.0\nfile 'secret.mp4'\n",
            "<?xml version='1.0'?><MPD xmlns='urn:mpeg:dash:schema:mpd:2011' \
             profiles='urn:mpeg:dash:profile:isoff-on-demand:2011' type='static'></MPD>",
        ] {
            let error = open(file.as_bytes()).err().expect(file);
            assert!(refused.contains(&error.as_str()), "{error}: {file}");
        }
        assert!(open(include_bytes!("../../../tests/media/index-at-end.mp4")).is_ok());
    }
}
