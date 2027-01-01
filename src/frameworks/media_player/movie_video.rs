/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Shared H.264 and MPEG-4 Visual decoding for MediaPlayer and AVFoundation.

use openh264::decoder::{Decoder, DecoderConfig, Flush};
use openh264::formats::YUVSource;
use openh264::OpenH264API;
use oxideav_mpeg4video::{decoder::Mpeg4VideoDecoder, DecodedFrame};
use std::collections::VecDeque;
use std::io::Cursor;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use symphonia::core::codecs::video::well_known::{
    extra_data::VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG, CODEC_ID_H264, CODEC_ID_MPEG4,
};
use symphonia::core::codecs::video::VIDEO_EXTRA_DATA_ID_NULL;
use symphonia::core::codecs::CodecParameters;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{TimeBase, Timestamp};

const MAX_QUEUED_FRAMES: usize = 4;
const MAX_FRAME_PIXELS: usize = 8_294_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MovieVideoInfo {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MovieMediaType {
    Audio,
    Video,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MovieMediaTrackInfo {
    pub track_id: u32,
    pub media_type: MovieMediaType,
}

pub struct MovieFrame {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub pts: f64,
    cycle: u64,
}

struct QueueState {
    frames: VecDeque<MovieFrame>,
    stopped: bool,
}

struct SharedFrames {
    state: Mutex<QueueState>,
    changed: Condvar,
}

enum VideoConfig {
    Avc {
        nal_length_size: usize,
        parameter_sets: Vec<u8>,
    },
    Mpeg4 {
        headers: Box<[u8]>,
    },
}

struct VideoTrackInfo {
    track_id: u32,
    time_base: TimeBase,
    config: VideoConfig,
    encoded: MovieVideoInfo,
    transform: TrackTransform,
}

pub struct MovieVideo {
    shared: Arc<SharedFrames>,
    worker: Option<JoinHandle<()>>,
    last_playback_time: Option<f64>,
    looping: bool,
    playback_cycle: u64,
}

// ISO BMFF / QuickTime tkhd stores the display transform independently
// of the encoded dimensions. Typical phone movies use quarter turns
// (occasionally mirrored). Translation only positions the transformed
// rectangle; for movie contents we normalize it to its own bounding box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TrackTransform {
    a: i32,
    b: i32,
    c: i32,
    d: i32,
}
impl TrackTransform {
    const IDENTITY: Self = Self { a: 1, b: 0, c: 0, d: 1 };

    fn dimensions(self, width: u32, height: u32) -> MovieVideoInfo {
        if self.a == 0 {
            MovieVideoInfo { width: height, height: width }
        } else {
            MovieVideoInfo { width, height }
        }
    }

    fn from_matrix(matrix: &[u8]) -> Option<Self> {
        let read = |offset: usize| -> Option<i32> {
            Some(i32::from_be_bytes(matrix.get(offset..offset + 4)?.try_into().ok()?))
        };
        let axis = |value: i32| {
            if i64::from(value).abs() < 256 { 0 } else { value.signum() }
        };
        let a = axis(read(0)?);
        let b = axis(read(4)?);
        let c = axis(read(12)?);
        let d = axis(read(16)?);
        // Only axis-aligned orthogonal transforms are supported. Don't
        // interpret arbitrary skew/perspective matrices as quarter turns.
        if a.abs() + b.abs() != 1 || c.abs() + d.abs() != 1
            || a.abs() + c.abs() != 1 || b.abs() + d.abs() != 1 {
            return None;
        }
        Some(Self { a, b, c, d })
    }

    fn pixel(self, x: usize, y: usize, width: usize, height: usize) -> (usize, usize) {
        let coord = |axis_x, axis_y| match (axis_x, axis_y) {
            (1, 0) => x,
            (-1, 0) => width - 1 - x,
            (0, 1) => y,
            (0, -1) => height - 1 - y,
            _ => unreachable!(),
        };
        (coord(self.a, self.c), coord(self.b, self.d))
    }
}

fn next_movie_box<'a>(data: &mut &'a [u8]) -> Option<([u8; 4], &'a [u8])> {
    let bytes = *data;
    let size32 = u32::from_be_bytes(bytes.get(0..4)?.try_into().ok()?);
    let kind = bytes.get(4..8)?.try_into().ok()?;
    let (size, header) = match size32 {
        0 => (bytes.len(), 8usize),
        1 => (usize::try_from(u64::from_be_bytes(bytes.get(8..16)?.try_into().ok()?)).ok()?, 16),
        n => (usize::try_from(n).ok()?, 8),
    };
    if size < header || size > bytes.len() { return None; }
    let body = &bytes[header..size];
    *data = &bytes[size..];
    Some((kind, body))
}

fn find_movie_box<'a>(mut data: &'a [u8], kind: [u8; 4]) -> Option<&'a [u8]> {
    while let Some((name, body)) = next_movie_box(&mut data) {
        if name == kind { return Some(body); }
    }
    None
}

/// ISO/IEC 14496-12, Movie Header Box. All ones means unknown duration,
/// with the field width determined by the FullBox version.
pub(crate) fn mp4_duration(movie: &[u8]) -> Option<f64> {
    let moov = find_movie_box(movie, *b"moov")?;
    let header = find_movie_box(moov, *b"mvhd")?;
    let (timescale, duration) = match *header.first()? {
        0 => {
            let scale = u32::from_be_bytes(header.get(12..16)?.try_into().ok()?);
            let ticks = u32::from_be_bytes(header.get(16..20)?.try_into().ok()?);
            (scale, u64::from((ticks != u32::MAX).then_some(ticks)?))
        }
        1 => {
            let scale = u32::from_be_bytes(header.get(20..24)?.try_into().ok()?);
            let ticks = u64::from_be_bytes(header.get(24..32)?.try_into().ok()?);
            (scale, (ticks != u64::MAX).then_some(ticks)?)
        }
        _ => return None,
    };
    if timescale == 0 || duration == 0 {
        return None;
    }
    Some(duration as f64 / f64::from(timescale))
}

fn read_track_transform(movie: &[u8], track_id: u32) -> TrackTransform {
    let Some(mut tracks) = find_movie_box(movie, *b"moov") else {
        return TrackTransform::IDENTITY;
    };
    let mut fallback = None;
    let mut video_tracks = 0;
    while let Some((kind, track)) = next_movie_box(&mut tracks) {
        if kind != *b"trak" { continue; }
        let Some(media) = find_movie_box(track, *b"mdia") else { continue; };
        let Some(handler) = find_movie_box(media, *b"hdlr") else { continue; };
        if handler.get(8..12) != Some(&b"vide"[..]) { continue; }
        video_tracks += 1;
        let Some(header) = find_movie_box(track, *b"tkhd") else { continue; };
        let (id_offset, matrix_offset) = match header.first().copied() {
            Some(0) => (12, 40),
            Some(1) => (20, 52),
            _ => continue,
        };
        let Some(id_bytes) = header.get(id_offset..id_offset + 4) else { continue; };
        let Ok(id_bytes) = <[u8; 4]>::try_from(id_bytes) else { continue; };
        let transform = header.get(matrix_offset..matrix_offset + 36)
            .and_then(TrackTransform::from_matrix)
            .unwrap_or(TrackTransform::IDENTITY);
        if u32::from_be_bytes(id_bytes) == track_id { return transform; }
        fallback = Some(transform);
    }
    // Some demuxers number tracks from zero instead of preserving tkhd IDs.
    // Only fall back when the file has exactly one video track.
    if video_tracks == 1 { fallback.unwrap_or(TrackTransform::IDENTITY) }
    else { TrackTransform::IDENTITY }
}

fn video_track_info(movie_bytes: Arc<[u8]>) -> Result<VideoTrackInfo, String> {
    let stream = MediaSourceStream::new(
        Box::new(Cursor::new(movie_bytes.clone())),
        Default::default(),
    );
    let format = symphonia::default::get_probe()
        .probe(
            &Hint::new(),
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|error| format!("container probe failed: {error}"))?;

    let (track, video) = format
        .tracks()
        .iter()
        .find_map(|track| {
            let Some(CodecParameters::Video(video)) = track.codec_params.as_ref() else {
                return None;
            };
            matches!(video.codec, CODEC_ID_H264 | CODEC_ID_MPEG4).then_some((track, video))
        })
        .ok_or_else(|| "no supported video track".to_string())?;
    let width = u32::from(
        video
            .width
            .ok_or_else(|| "video width is missing".to_string())?,
    );
    let height = u32::from(
        video
            .height
            .ok_or_else(|| "video height is missing".to_string())?,
    );
    let pixels = usize::try_from(width)
        .ok()
        .and_then(|width| {
            usize::try_from(height)
                .ok()
                .and_then(|height| width.checked_mul(height))
        })
        .ok_or_else(|| "video dimensions overflow".to_string())?;
    if width == 0 || height == 0 || pixels > MAX_FRAME_PIXELS {
        return Err(format!("unsupported video dimensions {width}x{height}"));
    }

    let time_base = track
        .time_base
        .unwrap_or_else(|| TimeBase::try_from_recip(24).unwrap());
    let config = if video.codec == CODEC_ID_H264 {
        let config = video
            .extra_data
            .iter()
            .find(|entry| entry.id == VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG)
            .ok_or("AVC decoder configuration is missing")?;
        let (nal_length_size, parameter_sets) = avcc_to_annex_b(&config.data)?;
        VideoConfig::Avc {
            nal_length_size,
            parameter_sets,
        }
    } else {
        // Symphonia exposes esds DecoderSpecificInfo without an extra-data
        // type. Some writers put the VOL header in the first sample instead.
        let headers = video
            .extra_data
            .iter()
            .find(|entry| entry.id == VIDEO_EXTRA_DATA_ID_NULL)
            .map(|entry| entry.data.clone())
            .unwrap_or_default();
        VideoConfig::Mpeg4 { headers }
    };

    let transform = read_track_transform(&movie_bytes, track.id);
    log!(
        "Movie video track: encoded {width}x{height}, display {:?}, tkhd {transform:?}",
        transform.dimensions(width, height)
    );
    Ok(VideoTrackInfo {
        track_id: track.id,
        time_base,
        config,
        encoded: MovieVideoInfo { width, height },
        transform,
    })
}

impl VideoTrackInfo {
    fn display_size(&self) -> MovieVideoInfo {
        self.transform.dimensions(self.encoded.width, self.encoded.height)
    }
}

pub(crate) fn media_tracks(movie_bytes: &[u8]) -> Vec<MovieMediaTrackInfo> {
    let stream = MediaSourceStream::new(
        Box::new(Cursor::new(movie_bytes.to_vec())),
        Default::default(),
    );
    let Ok(format) = symphonia::default::get_probe().probe(
        &Hint::new(),
        stream,
        FormatOptions::default(),
        MetadataOptions::default(),
    ) else {
        return Vec::new();
    };

    format
        .tracks()
        .iter()
        .filter_map(|track| {
            let parameters = track.codec_params.as_ref()?;
            let media_type = if parameters.is_audio() {
                MovieMediaType::Audio
            } else if parameters.is_video() {
                MovieMediaType::Video
            } else {
                return None;
            };
            Some(MovieMediaTrackInfo {
                track_id: track.id,
                media_type,
            })
        })
        .collect()
}

// Some old AVC encoders end the VUI immediately after pic_struct_present_flag.
// OpenH264 reads the RBSP stop bit as bitstream_restriction_flag and fails
// looking for the absent restriction parameters. Only supply the missing
// false flag if we have parsed the entire preceding syntax (H.264 E.1.1).
// https://github.com/FFmpeg/FFmpeg/blob/master/libavcodec/h264_ps.c
fn repair_truncated_vui(sps: &[u8]) -> Option<Vec<u8>> {
    // Baseline, Main and Extended have no chroma or scaling-list prefix.
    if sps.first()? & 31 != 7 || !matches!(sps.get(1)?, 66 | 77 | 88) {
        return None;
    }
    let mut rbsp = Vec::with_capacity(sps.len());
    let mut zeros = 0;
    for &byte in sps {
        if zeros == 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        rbsp.push(byte);
    }
    let last = *rbsp.last()?;
    if last == 0 {
        return None;
    }
    let stop = rbsp.len() * 8 - last.trailing_zeros() as usize - 1;
    let mut pos = 32;
    let mut read = |width: usize| {
        let mut value = 0u32;
        for _ in 0..width {
            if pos >= stop {
                return None;
            }
            value = (value << 1) | u32::from((rbsp[pos / 8] >> (7 - pos % 8)) & 1);
            pos += 1;
        }
        Some(value)
    };
    fn ue(read: &mut impl FnMut(usize) -> Option<u32>) -> Option<u32> {
        let mut n = 0;
        while read(1)? == 0 {
            n += 1;
            if n > 31 {
                return None;
            }
        }
        Some((1 << n) - 1 + read(n)?)
    }
    ue(&mut read)?; // seq_parameter_set_id
    ue(&mut read)?; // log2_max_frame_num_minus4
    match ue(&mut read)? {
        0 => {
            ue(&mut read)?;
        }
        1 => {
            read(1)?;
            ue(&mut read)?;
            ue(&mut read)?;
            let cycle = ue(&mut read)?;
            if cycle > 255 {
                return None;
            }
            for _ in 0..cycle {
                ue(&mut read)?;
            }
        }
        2 => {}
        _ => return None,
    }
    ue(&mut read)?; // max_num_ref_frames
    read(1)?;
    ue(&mut read)?; // width
    ue(&mut read)?; // height
    if read(1)? == 0 {
        read(1)?;
    }
    read(1)?;
    if read(1)? != 0 {
        for _ in 0..4 {
            ue(&mut read)?;
        }
    }
    if read(1)? == 0 {
        return None;
    }
    if read(1)? != 0 && read(8)? == 255 {
        read(32)?;
    }
    if read(1)? != 0 {
        read(1)?;
    }
    if read(1)? != 0 {
        read(4)?;
        if read(1)? != 0 {
            read(24)?;
        }
    }
    if read(1)? != 0 {
        ue(&mut read)?;
        ue(&mut read)?;
    }
    if read(1)? != 0 {
        read(32)?;
        read(32)?;
        read(1)?;
    }
    let mut hrd = false;
    for _ in 0..2 {
        if read(1)? != 0 {
            hrd = true;
            let count = ue(&mut read)?;
            if count > 31 {
                return None;
            }
            read(8)?;
            for _ in 0..=count {
                ue(&mut read)?;
                ue(&mut read)?;
                read(1)?;
            }
            read(20)?;
        }
    }
    if hrd {
        read(1)?;
    }
    read(1)?; // pic_struct_present_flag
    if pos != stop {
        return None;
    }
    let mut repaired = sps.to_vec();
    let bit = 1u8 << last.trailing_zeros();
    *repaired.last_mut()? = (last ^ bit) | (bit >> 1);
    if bit == 1 {
        repaired.push(0x80);
    }
    Some(repaired)
}

fn avcc_to_annex_b(config: &[u8]) -> Result<(usize, Vec<u8>), String> {
    if config.len() < 7 || config[0] != 1 {
        return Err("invalid AVCDecoderConfigurationRecord".to_string());
    }

    let nal_length_size = usize::from(config[4] & 3) + 1;
    if nal_length_size == 3 {
        return Err("reserved AVC NAL length size".to_string());
    }

    let mut position = 6;
    let sequence_count = usize::from(config[5] & 0x1f);
    let mut parameter_sets = Vec::new();
    for _ in 0..sequence_count {
        let length = usize::from(u16::from_be_bytes([
            *config.get(position).ok_or("missing SPS length")?,
            *config.get(position + 1).ok_or("missing SPS length")?,
        ]));
        position += 2;
        let end = position
            .checked_add(length)
            .ok_or_else(|| "SPS length overflow".to_string())?;
        let sequence = config
            .get(position..end)
            .ok_or_else(|| "truncated SPS".to_string())?;
        parameter_sets.extend_from_slice(&[0, 0, 0, 1]);
        let repaired = repair_truncated_vui(sequence);
        parameter_sets.extend_from_slice(repaired.as_deref().unwrap_or(sequence));
        position = end;
    }

    let picture_count = usize::from(*config.get(position).ok_or("missing PPS count")?);
    position += 1;
    for _ in 0..picture_count {
        let length = usize::from(u16::from_be_bytes([
            *config.get(position).ok_or("missing PPS length")?,
            *config.get(position + 1).ok_or("missing PPS length")?,
        ]));
        position += 2;
        let end = position
            .checked_add(length)
            .ok_or_else(|| "PPS length overflow".to_string())?;
        let picture = config
            .get(position..end)
            .ok_or_else(|| "truncated PPS".to_string())?;
        parameter_sets.extend_from_slice(&[0, 0, 0, 1]);
        parameter_sets.extend_from_slice(picture);
        position = end;
    }

    if parameter_sets.is_empty() {
        return Err("AVC configuration has no SPS/PPS".to_string());
    }
    Ok((nal_length_size, parameter_sets))
}

/// Split at start codes. Those are not supposed to be within a NAL unit, and
/// never are by accident, since a NAL unit can't contain the bytes 0, 0, 1
/// (ITU-T H.264 §7.4.1).
fn split_at_start_codes(mut data: &[u8]) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        if data.is_empty() {
            return None;
        }
        let start_code = data.windows(3).position(|bytes| bytes == [0, 0, 1]);
        let (unit, rest) = match start_code {
            Some(position) => (&data[..position], &data[position + 3..]),
            None => (data, &[][..]),
        };
        data = rest;
        // The last byte of a NAL unit is never zero either.
        let end = unit.iter().rposition(|&byte| byte != 0);
        Some(&unit[..end.map_or(0, |end| end + 1)])
    })
    .filter(|unit| !unit.is_empty())
}

/// Convert a sample, i.e. one picture, for the decoder.
///
/// Only slices and parameter sets are of use to it. Anything else must not
/// follow the slices: OpenH264 then finishes the picture before it is asked
/// for one, and drops it. There are movies where the last NAL unit of each
/// sample includes a start code and an access unit delimiter.
fn packet_to_annex_b(packet: &[u8], nal_length_size: usize) -> Result<(Vec<u8>, bool), String> {
    let mut position = 0;
    let mut has_picture = false;
    let mut annex_b = Vec::with_capacity(packet.len() + 16);
    while position < packet.len() {
        if packet.len() - position < nal_length_size {
            return Err("truncated NAL length".to_string());
        }
        let mut length = 0usize;
        for byte in &packet[position..position + nal_length_size] {
            length = length
                .checked_mul(256)
                .and_then(|length| length.checked_add(usize::from(*byte)))
                .ok_or_else(|| "NAL length overflow".to_string())?;
        }
        position += nal_length_size;
        if length == 0 {
            return Err("empty NAL unit".to_string());
        }
        let end = position
            .checked_add(length)
            .ok_or_else(|| "NAL length overflow".to_string())?;
        let nal = packet
            .get(position..end)
            .ok_or_else(|| "truncated NAL unit".to_string())?;
        position = end;
        for unit in split_at_start_codes(nal) {
            // Table 7-1 in ITU-T H.264
            let is_slice = matches!(unit[0] & 0x1f, 1..=5);
            let is_parameter_set = matches!(unit[0] & 0x1f, 7 | 8);
            has_picture |= is_slice;
            if is_slice || is_parameter_set {
                annex_b.extend_from_slice(&[0, 0, 0, 1]);
                annex_b.extend_from_slice(unit);
            }
        }
    }
    Ok((annex_b, has_picture))
}

fn next_pts(pending: &mut Vec<f64>, fallback: f64) -> f64 {
    let Some((index, _)) = pending
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| left.total_cmp(right))
    else {
        return fallback;
    };
    pending.remove(index)
}

fn make_frame(yuv: openh264::decoder::DecodedYUV<'_>, pts: f64, transform: TrackTransform, cycle: u64) -> Result<MovieFrame, String> {
    let (width, height) = yuv.dimensions();
    let pixel_count = width
        .checked_mul(height)
        .filter(|pixels| *pixels <= MAX_FRAME_PIXELS)
        .ok_or_else(|| format!("decoded frame dimensions are too large: {width}x{height}"))?;
    let byte_count = pixel_count
        .checked_mul(4)
        .ok_or_else(|| "decoded RGBA frame size overflow".to_string())?;
    let mut rgba = vec![0; byte_count];
    yuv.write_rgba8(&mut rgba);

    let display = transform.dimensions(width as u32, height as u32);
    if transform != TrackTransform::IDENTITY {
        let dw = display.width as usize;
        let dh = display.height as usize;
        let mut rotated = vec![0u8; byte_count];
        for y in 0..height {
            for x in 0..width {
                let (dx, dy) = transform.pixel(x, y, width, height);
                let from = (y * width + x) * 4;
                // The compositor consumes bottom-up pixel rows.
                let to = ((dh - 1 - dy) * dw + dx) * 4;
                rotated[to..to + 4].copy_from_slice(&rgba[from..from + 4]);
            }
        }
        return Ok(MovieFrame { rgba: rotated, width: display.width, height: display.height, pts, cycle });
    }
    let row_bytes = width
        .checked_mul(4)
        .ok_or_else(|| "decoded RGBA row size overflow".to_string())?;
    let mut row = vec![0; row_bytes];
    for top in 0..height / 2 {
        let bottom = height - top - 1;
        let top_start = top * row_bytes;
        let bottom_start = bottom * row_bytes;
        row.copy_from_slice(&rgba[top_start..top_start + row_bytes]);
        rgba.copy_within(bottom_start..bottom_start + row_bytes, top_start);
        rgba[bottom_start..bottom_start + row_bytes].copy_from_slice(&row);
    }

    Ok(MovieFrame {
        rgba,
        width: u32::try_from(width).map_err(|_| "frame width overflow".to_string())?,
        height: u32::try_from(height).map_err(|_| "frame height overflow".to_string())?,
        pts,
        cycle,
    })
}

fn is_stopped(shared: &SharedFrames) -> bool {
    shared.state.lock().unwrap().stopped
}

fn queue_frame(shared: &SharedFrames, frame: MovieFrame) -> bool {
    let mut state = shared.state.lock().unwrap();
    while state.frames.len() >= MAX_QUEUED_FRAMES && !state.stopped {
        state = shared.changed.wait(state).unwrap();
    }
    if state.stopped {
        return false;
    }
    state.frames.push_back(frame);
    true
}

// ISO/IEC 14496-2 §6.2. The object layer can arrive in esds or in-band,
// including a later sample. Check it before the decoder allocates reference
// pictures. The container's sample entry cannot bound those allocations.
fn check_mpeg4_headers(data: &[u8], mut profile: u8) -> Result<(), String> {
    for (offset, code) in data.windows(4).enumerate() {
        match code {
            [0, 0, 1, 0xb0] => {
                profile = *data.get(offset + 4).ok_or("truncated MPEG-4 profile")?;
            }
            [0, 0, 1, 0x20..=0x2f] => {
                let vol = oxideav_mpeg4video::parse_video_object_layer(&data[offset..], profile)
                    .map_err(|e| format!("invalid MPEG-4 Visual object layer: {e}"))?;
                let oversized = |w: u16, h: u16| usize::from(w) * usize::from(h) > MAX_FRAME_PIXELS;
                if oversized(vol.width, vol.height)
                    || vol.sprite_geometry.is_some_and(|s| oversized(s.width, s.height))
                {
                    return Err("oversized MPEG-4 Visual object layer".into());
                }
            }
            _ => {}
        }
    }
    Ok(())
}

// MPEG-4 Visual uses studio-range YCbCr 4:2:0. OxideAV keeps full 16x16
// macroblocks for prediction. Crop before applying the track matrix, then
// write bottom-up rows directly into the Core Animation texture.
fn mpeg4_frame(
    frame: &DecodedFrame,
    info: &VideoTrackInfo,
    cycle: u64,
) -> Result<MovieFrame, String> {
    let width = info.encoded.width as usize;
    let height = info.encoded.height as usize;
    let stride = frame.width();
    if frame.bits_per_pixel() != 8
        || width.next_multiple_of(16) != stride
        || height.next_multiple_of(16) != frame.height()
    {
        return Err("unsupported MPEG-4 Visual frame depth or dimensions".into());
    }
    let pts = frame
        .pts()
        .and_then(|pts| info.time_base.calc_time(Timestamp::new(pts)))
        .ok_or("missing MPEG-4 Visual presentation time")?
        .as_secs_f64()
        .max(0.0);
    let display = info.display_size();
    let mut rgba = vec![0; width * height * 4];
    let luma = frame.luma_samples();
    let cb = frame.cb_samples();
    let cr = frame.cr_samples();
    for y in 0..height {
        for x in 0..width {
            let chroma = (y / 2) * (stride / 2) + x / 2;
            let u = i32::from(cb[chroma]) - 128;
            let v = i32::from(cr[chroma]) - 128;
            // ITU-R BT.601, scaled by 256 with round-to-nearest.
            let l = 298 * (i32::from(luma[y * stride + x]) - 16) + 128;
            let channel = |delta: i32| ((l + delta) >> 8).clamp(0, 255) as u8;
            let (dx, dy) = info.transform.pixel(x, y, width, height);
            let i = ((display.height as usize - dy - 1) * display.width as usize + dx) * 4;
            rgba[i..i + 4].copy_from_slice(&[
                channel(409 * v),
                channel(-100 * u - 208 * v),
                channel(516 * u),
                255,
            ]);
        }
    }
    Ok(MovieFrame {
        rgba,
        width: display.width,
        height: display.height,
        pts,
        cycle,
    })
}

fn decode_cycle(
    movie_bytes: Arc<[u8]>,
    shared: &SharedFrames,
    info: &VideoTrackInfo,
    cycle: u64,
) -> Result<bool, String> {
    let stream = MediaSourceStream::new(Box::new(Cursor::new(movie_bytes)), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(
            &Hint::new(),
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|error| format!("container probe failed: {error}"))?;
    let mut next_sample = || loop {
        if is_stopped(shared) {
            return Ok(None);
        }
        match format.next_packet() {
            Ok(Some(packet)) if packet.track_id != info.track_id => continue,
            Ok(packet) => return Ok(packet),
            Err(SymphoniaError::IoError(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                return Ok(None);
            }
            Err(SymphoniaError::DecodeError(error)) => {
                log!("MPMoviePlayerController video: skipping malformed MP4 packet: {error}");
            }
            Err(error) => return Err(format!("packet read failed: {error}")),
        }
    };
    let mut decoded_any = false;
    let mut emit = |frame: MovieFrame| {
        if !decoded_any {
            log!("MPMoviePlayerController video: decoded first frame at {:.3}s", frame.pts);
            decoded_any = true;
        }
        queue_frame(shared, frame)
    };

    match &info.config {
        VideoConfig::Mpeg4 { headers } => {
            let mut decoder = Mpeg4VideoDecoder::new();
            if !headers.is_empty() {
                check_mpeg4_headers(headers, decoder.profile_level())?;
                decoder
                    .decode(headers)
                    .map_err(|e| format!("MPEG-4 headers: {e}"))?;
            }
            loop {
                let sample = next_sample()?;
                // The decoder carries packet PTS through display reordering.
                // Flush the final reference picture only at end of stream.
                let frames = match &sample {
                    Some(packet) => {
                        check_mpeg4_headers(&packet.data, decoder.profile_level())?;
                        decoder
                            .decode_with_pts(&packet.data, Some(packet.pts.get()))
                            .map_err(|e| format!("MPEG-4 Visual decode failed: {e}"))?
                    }
                    None => decoder.flush(),
                };
                for frame in frames {
                    if !emit(mpeg4_frame(&frame, info, cycle)?) {
                        return Ok(false);
                    }
                }
                if sample.is_none() {
                    break;
                }
            }
        }
        VideoConfig::Avc {
            nal_length_size,
            parameter_sets,
        } => {
            // Flushing each access unit breaks references for B-frames.
            let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
            let mut decoder = Decoder::with_api_config(OpenH264API::from_source(), config)
                .map_err(|e| format!("OpenH264 init failed: {e}"))?;
            decoder
                .decode(parameter_sets)
                .map_err(|e| format!("AVC headers: {e}"))?;

            let mut pending_pts = Vec::new();
            let mut last_pts: Option<f64> = None;
            let mut frame_duration = 1.0 / 24.0;
            loop {
                let sample = next_sample()?;
                let fallback = last_pts.map_or(0.0, |last| last + frame_duration);
                let mut output = |yuv, pending: &mut Vec<f64>| -> Result<bool, String> {
                    let predicted = last_pts.map_or(0.0, |last| last + frame_duration);
                    let pts = next_pts(pending, predicted).max(0.0);
                    let frame = make_frame(yuv, pts, info.transform, cycle)?;
                    if let Some(previous) = last_pts {
                        if pts > previous {
                            frame_duration = (pts - previous).clamp(1.0 / 240.0, 1.0);
                        }
                    }
                    last_pts = Some(pts);
                    Ok(emit(frame))
                };
                let Some(packet) = sample else {
                    let delayed = decoder
                        .flush_remaining()
                        .map_err(|e| format!("AVC flush: {e}"))?;
                    for yuv in delayed {
                        if !output(yuv, &mut pending_pts)? {
                            return Ok(false);
                        }
                    }
                    break;
                };
                let (annex_b, has_picture) = packet_to_annex_b(&packet.data, *nal_length_size)?;
                if !has_picture {
                    continue;
                }
                let pts = info
                    .time_base
                    .calc_time(packet.pts)
                    .map_or(fallback, |time| time.as_secs_f64());
                pending_pts.push(pts);
                match decoder.decode(&annex_b) {
                    Ok(Some(yuv)) => {
                        if !output(yuv, &mut pending_pts)? {
                            return Ok(false);
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        // One damaged picture doesn't end the movie.
                        log_once!(
                            "MPMoviePlayerController video: can't decode at {:.3}s: {}",
                            pts,
                            error
                        );
                        pending_pts.retain(|&pending| pending != pts);
                    }
                }
            }
        }
    }
    Ok(decoded_any)
}

fn decode_movie(
    movie_bytes: Arc<[u8]>,
    shared: Arc<SharedFrames>,
    looping: bool,
    info: VideoTrackInfo,
) {
    let mut cycle = 0u64;
    while !is_stopped(&shared) {
        match decode_cycle(movie_bytes.clone(), &shared, &info, cycle) {
            Ok(true) if looping => cycle = cycle.saturating_add(1),
            Ok(_) => break,
            Err(error) => {
                log!("MPMoviePlayerController video: {error}");
                break;
            }
        }
    }
}

impl MovieVideo {
    pub fn probe(movie_bytes: &[u8]) -> Option<MovieVideoInfo> {
        video_track_info(Arc::from(movie_bytes))
            .ok()
            .map(|info| info.display_size())
    }

    pub fn start(movie_bytes: &[u8], looping: bool) -> Option<MovieVideo> {
        let worker_bytes: Arc<[u8]> = Arc::from(movie_bytes);
        let info = match video_track_info(worker_bytes.clone()) {
            Ok(info) => info,
            Err(error) => {
                log!("MPMoviePlayerController video: {error}");
                return None;
            }
        };
        let video_info = info.display_size();
        let codec = match &info.config {
            VideoConfig::Avc { .. } => "H.264 (OpenH264)",
            VideoConfig::Mpeg4 { .. } => "MPEG-4 Visual (OxideAV)",
        };
        let shared = Arc::new(SharedFrames {
            state: Mutex::new(QueueState {
                frames: VecDeque::new(),
                stopped: false,
            }),
            changed: Condvar::new(),
        });
        let worker_shared = shared.clone();
        let worker = match thread::Builder::new()
            .name("touchhle-movie-video".to_string())
            .spawn(move || decode_movie(worker_bytes, worker_shared, looping, info))
        {
            Ok(worker) => worker,
            Err(error) => {
                log!("MPMoviePlayerController video: couldn't start decoder thread: {error}");
                return None;
            }
        };
        log!(
            "MPMoviePlayerController video: decoding {}x{} {codec} movie (looping: {})",
            video_info.width,
            video_info.height,
            looping
        );
        Some(MovieVideo {
            shared,
            worker: Some(worker),
            last_playback_time: None,
            looping,
            playback_cycle: 0,
        })
    }

    pub fn take_frame(&mut self, playback_time: f64) -> Option<MovieFrame> {
        if !playback_time.is_finite() {
            return None;
        }
        let playback_time = playback_time.max(0.0);
        if self.looping && self.last_playback_time.is_some_and(|previous| playback_time + 0.01 < previous) {
            self.playback_cycle = self.playback_cycle.saturating_add(1);
        }
        self.last_playback_time = Some(playback_time);

        let mut state = self.shared.state.lock().unwrap();
        let mut latest = None;
        let before = state.frames.len();
        // Predecoded frames from the next repeat have small timestamps.
        // Never show them before the playback clock actually wraps.
        while state.frames.front().is_some_and(|f| f.cycle < self.playback_cycle) {
            state.frames.pop_front();
        }
        while state.frames.front().is_some_and(|f|
            f.cycle == self.playback_cycle && f.pts <= playback_time + 0.01)
        {
            latest = state.frames.pop_front();
        }
        if state.frames.len() != before {
            self.shared.changed.notify_all();
        }
        latest
    }
}

impl Drop for MovieVideo {
    fn drop(&mut self) {
        {
            let mut state = self.shared.state.lock().unwrap();
            state.stopped = true;
            state.frames.clear();
        }
        self.shared.changed.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        avcc_to_annex_b, media_tracks, packet_to_annex_b, MovieMediaType, MovieVideo, MovieVideoInfo,
    };
    use std::thread;
    use std::time::{Duration, Instant};

    fn atom(name: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
        let mut out = ((8 + bytes.len()) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(name);
        out.extend_from_slice(bytes);
        out
    }

    #[test]
    fn movie_duration_respects_version_and_box_bounds() {
        // https://github.com/pdeljanov/Symphonia/blob/main/symphonia-format-isomp4/src/atoms/mvhd.rs
        for version in [0, 1] {
            let mut header = vec![0; if version == 0 { 12 } else { 20 }];
            header[0] = version;
            header.extend_from_slice(&1000u32.to_be_bytes());
            let duration = |ticks: &[u8]| {
                let mvhd = atom(b"mvhd", &[header.as_slice(), ticks].concat());
                super::mp4_duration(&atom(b"moov", &mvhd))
            };
            let len = if version == 0 { 4 } else { 8 };
            assert_eq!(duration(&1500u64.to_be_bytes()[8 - len..]), Some(1.5));
            assert_eq!(duration(&[0xff; 8][..len]), None);
            assert_eq!(duration(&[0; 8][..len]), None);
            assert_eq!(duration(&[1; 8][..len - 1]), None);
        }
    }

    #[test]
    fn quicktime_track_matrix_rotates_display_dimensions_and_pixels() {
        let transform = super::TrackTransform { a: 0, b: 1, c: -1, d: 0 };
        let mut matrix = [0u8; 36];
        matrix[4..8].copy_from_slice(&65536i32.to_be_bytes());
        matrix[12..16].copy_from_slice(&(-65536i32).to_be_bytes());
        assert_eq!(super::TrackTransform::from_matrix(&matrix), Some(transform));
        assert_eq!(transform.dimensions(64, 48), MovieVideoInfo { width: 48, height: 64 });
        assert_eq!(transform.pixel(0, 0, 64, 48), (47, 0));
        assert_eq!(transform.pixel(63, 47, 64, 48), (0, 63));
        let mut tkhd = vec![0u8; 84];
        tkhd[12..16].copy_from_slice(&7u32.to_be_bytes());
        tkhd[40..76].copy_from_slice(&matrix);
        let mut handler = [0u8; 24];
        handler[8..12].copy_from_slice(b"vide");
        let mut track = atom(b"tkhd", &tkhd);
        track.extend_from_slice(&atom(b"mdia", &atom(b"hdlr", &handler)));
        let movie = atom(b"moov", &atom(b"trak", &track));
        assert_eq!(super::read_track_transform(&movie, 7), transform);
    }

    #[test]
    fn missing_vui_restriction_flag_is_repaired_once() {
        let mut sps = [0x27, 0x42, 0xe0, 0x1e, 0xa9, 0x18, 0x3c, 0x11,
                       0xfd, 0x41, 0x85, 0x6b, 0xde, 0xf8, 0x10];
        let repaired = super::repair_truncated_vui(&sps).unwrap();
        sps[14] = 0x08;
        assert_eq!(repaired, sps);
        assert!(super::repair_truncated_vui(&sps).is_none());
        assert!(super::repair_truncated_vui(&sps[..9]).is_none());
    }

    #[test]
    fn avcc_parameter_sets_are_converted_to_annex_b() {
        let config = [
            1, 0x64, 0, 0x15, 0xff, 0xe1, 0, 2, 0x67, 0x64, 1, 0, 2, 0x68, 0xee,
        ];
        let (length_size, headers) = avcc_to_annex_b(&config).unwrap();
        assert_eq!(length_size, 4);
        assert_eq!(headers, [0, 0, 0, 1, 0x67, 0x64, 0, 0, 0, 1, 0x68, 0xee]);
    }

    #[test]
    fn avcc_samples_are_converted_and_identify_picture_nals() {
        let packet = [0, 0, 0, 2, 0x65, 0xaa];
        let (annex_b, has_picture) = packet_to_annex_b(&packet, 4).unwrap();
        assert!(has_picture);
        assert_eq!(annex_b, [0, 0, 0, 1, 0x65, 0xaa]);
    }

    #[test]
    fn avcc_samples_keep_only_slices_and_parameter_sets() {
        // Delimiter, SEI, SPS, PPS, slice, delimiter, filler data
        let units: [&[u8]; 7] = [
            &[0x09, 0xf0],
            &[0x06, 0x01],
            &[0x67, 0x4d],
            &[0x68, 0xee],
            &[0x65, 0xaa],
            &[0x09, 0xf0],
            &[0x0c, 0xff],
        ];
        let packet = units.map(|unit| [&[2], unit].concat()).concat();
        let (annex_b, has_picture) = packet_to_annex_b(&packet, 1).unwrap();
        assert!(has_picture);
        let expected = [2, 3, 4].map(|i| [&[0, 0, 0, 1], units[i]].concat());
        assert_eq!(annex_b, expected.concat());
        let (_, has_picture) = packet_to_annex_b(&[2, 0x09, 0xf0], 1).unwrap();
        assert!(!has_picture);
    }

    #[test]
    fn start_codes_within_samples_separate_nal_units() {
        // As in OP-DB.mp4 of Liberation Maiden
        let packet = [10, 0x41, 0, 0, 3, 0, 0, 0, 1, 0x09, 0x30];
        let (annex_b, has_picture) = packet_to_annex_b(&packet, 1).unwrap();
        assert!(has_picture);
        assert_eq!(annex_b, [0, 0, 0, 1, 0x41, 0, 0, 3]);
        let packet = [9, 0, 0, 0, 1, 0x65, 0xaa, 0, 0, 1];
        let (annex_b, _) = packet_to_annex_b(&packet, 1).unwrap();
        assert_eq!(annex_b, [0, 0, 0, 1, 0x65, 0xaa]);
    }

    #[test]
    fn avcc_samples_support_short_length_fields() {
        let packet = [0, 2, 0x41, 0xaa];
        let (annex_b, has_picture) = packet_to_annex_b(&packet, 2).unwrap();
        assert!(has_picture);
        assert_eq!(annex_b, [0, 0, 0, 1, 0x41, 0xaa]);
    }

    #[test]
    fn invalid_avcc_sample_length_is_rejected() {
        assert!(packet_to_annex_b(&[0, 0, 0, 2, 0x65], 4).is_err());
    }

    #[test]
    fn media_track_probe_reports_video_tracks() {
        let bytes = include_bytes!("../../../tests/fixtures/h264-smoke.mp4");
        let tracks = media_tracks(bytes);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].media_type, MovieMediaType::Video);
        assert_ne!(tracks[0].track_id, 0);
    }

    #[test]
    fn bundled_h264_decoder_outputs_timestamped_frames_without_host_tools() {
        let bytes = include_bytes!("../../../tests/fixtures/h264-smoke.mp4");
        assert_eq!(
            MovieVideo::probe(bytes),
            Some(MovieVideoInfo {
                width: 32,
                height: 32,
            })
        );
        let mut movie = MovieVideo::start(bytes, false).expect("H.264 fixture should open");

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut frame_count = 0;
        let mut last_pts = -1.0;
        while frame_count < 8 && Instant::now() < deadline {
            let playback_time = frame_count as f64 / 24.0;
            if let Some(frame) = movie.take_frame(playback_time) {
                assert_eq!((frame.width, frame.height), (32, 32));
                assert_eq!(frame.rgba.len(), 32 * 32 * 4);
                assert!(frame.pts > last_pts);
                last_pts = frame.pts;
                frame_count += 1;
            } else {
                thread::sleep(Duration::from_millis(1));
            }
        }
        assert_eq!(
            frame_count, 8,
            "decoder did not deliver eight frames in time"
        );
    }

    #[test]
    fn truncated_mpeg4_headers_are_rejected_before_picture_decode() {
        assert!(super::check_mpeg4_headers(&[0, 0, 1, 0xb0], 0).is_err());
        assert!(super::check_mpeg4_headers(&[0, 0, 1, 0x20], 0).is_err());
        assert!(super::check_mpeg4_headers(&[0, 0, 1, 0xb6], 0).is_ok());
    }

    // Fixture generated with ffmpeg -f lavfi -i testsrc2=size=34x18:rate=24
    // -frames:v 8 -c:v mpeg4 -bf 0 -q:v 3 -pix_fmt yuv420p -flags +bitexact
    // -fflags +bitexact -map_metadata -1 mpeg4-smoke.mp4
    // https://developer.apple.com/documentation/coremedia/kcmvideocodectype_mpeg4video
    #[test]
    fn mpeg4_visual_crops_padding_and_drains_the_last_picture() {
        let bytes = include_bytes!("../../../tests/fixtures/mpeg4-smoke.mp4");
        assert_eq!(
            MovieVideo::probe(bytes),
            Some(MovieVideoInfo {
                width: 34,
                height: 18,
            })
        );
        let mut movie = MovieVideo::start(bytes, false).expect("MPEG-4 Visual should open");
        let deadline = Instant::now() + Duration::from_secs(5);
        for index in 0..8 {
            let pts = f64::from(index) / 24.0;
            let frame = loop {
                if let Some(frame) = movie.take_frame(pts) {
                    break frame;
                }
                assert!(Instant::now() < deadline, "missing MPEG-4 frame {index}");
                thread::sleep(Duration::from_millis(1));
            };
            assert_eq!((frame.width, frame.height), (34, 18));
            assert_eq!(frame.rgba.len(), 34 * 18 * 4);
            assert!((frame.pts - pts).abs() < 0.001);
            assert!(frame.rgba.chunks_exact(4).all(|pixel| pixel[3] == 255));
            assert!(frame.rgba.chunks_exact(4).any(|pixel| pixel[0] > 180));
        }
    }

    #[test]
    fn bundled_h264_decoder_handles_b_frames_without_black_video() {
        let bytes = include_bytes!("../../../tests/fixtures/h264-bframes.mp4");
        assert_eq!(
            MovieVideo::probe(bytes),
            Some(MovieVideoInfo {
                width: 64,
                height: 48,
            })
        );
        let mut movie = MovieVideo::start(bytes, false).expect("B-frame H.264 fixture should open");

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut frame_count = 0;
        let mut last_pts = -1.0;
        while frame_count < 48 && Instant::now() < deadline {
            let playback_time = frame_count as f64 / 24.0;
            if let Some(frame) = movie.take_frame(playback_time) {
                assert_eq!((frame.width, frame.height), (64, 48));
                assert!(frame.pts > last_pts, "non-monotonic B-frame timestamp");
                assert!(
                    frame
                        .rgba
                        .chunks_exact(4)
                        .any(|pixel| pixel[0] != 0 || pixel[1] != 0 || pixel[2] != 0),
                    "decoder produced a black frame"
                );
                last_pts = frame.pts;
                frame_count += 1;
            } else {
                thread::sleep(Duration::from_millis(1));
            }
        }
        assert_eq!(frame_count, 48, "decoder did not deliver every B-frame");
    }
}
