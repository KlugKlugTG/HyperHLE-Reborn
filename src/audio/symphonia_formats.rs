/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Quick-and-dirty decoding of miscellaneous formats (MP3, AAC, CAF) to linear
//! PCM.
//!
//! This should be the only module in touchHLE that makes use of [symphonia].
//!
//! Note on the Symphonia 0.6 API (which differs substantially from 0.5):
//!
//! - [`symphonia::default::get_probe`]'s `probe()` returns the
//!   [`symphonia::core::formats::FormatReader`] directly (boxed), not a
//!   `ProbeResult` with a `format` field.
//! - [`symphonia::core::formats::probe::Hint`] is the probe hint type.
//! - [`symphonia::core::formats::Track::codec_params`] is
//!   `Option<CodecParameters>`, where [`CodecParameters`] is an enum whose
//!   `Audio` variant carries [`AudioCodecParameters`].
//! - Decoders are created with
//!   [`symphonia::core::codecs::registry::CodecRegistry::make_audio_decoder`],
//!   taking `&AudioCodecParameters` and [`AudioDecoderOptions`].
//! - `FormatReader::next_packet()` returns `Result<Option<Packet>>`; `Ok(None)`
//!   signals the end of the stream.
//! - Decoded audio is a [`symphonia::core::audio::GenericAudioBufferRef`],
//!   which exposes `copy_bytes_to_vec_interleaved_as::<i16>()` to produce
//!   interleaved little-endian 16-bit PCM bytes directly.
//! - The signal specification type is [`symphonia::core::audio::AudioSpec`]
//!   (with `rate()` and `channels()` accessors), replacing 0.5's `SignalSpec`.

use crate::audio::{adts_header_for_stream, AudioFormat, CompressedPackets};
use std::io::Cursor;
use symphonia::core::audio::{Channels, Position};
use symphonia::core::codecs::audio::well_known::{CODEC_ID_AAC, CODEC_ID_MP3};
use symphonia::core::codecs::audio::{
    AudioCodecParameters, AudioDecoder, AudioDecoderOptions, CODEC_ID_NULL_AUDIO,
};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::packet::PacketRef;
use symphonia::core::units::{Duration, Timestamp};

const MAX_CONSECUTIVE_DEMUX_ERRORS: usize = 256;

/// PCM data decoded from a miscellaneous format file.
#[derive(Clone)]
pub struct SymphoniaDecodedToPcm {
    /// 16-bit little-endian PCM samples, grouped in frames (one sample per
    /// channel in each frame).
    pub bytes: Vec<u8>,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Channel count.
    pub channels: u32,
}

pub fn decode_symphonia_to_pcm(file: Cursor<Vec<u8>>) -> Result<SymphoniaDecodedToPcm, ()> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        decode_symphonia_to_pcm_inner(file)
    })) {
        Ok(res) => res,
        Err(_) => {
            log!("Symphonia container demux/decode panicked");
            Err(())
        }
    }
}

fn decode_symphonia_to_pcm_inner(file: Cursor<Vec<u8>>) -> Result<SymphoniaDecodedToPcm, ()> {
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let hint = Hint::new();
    let fmt_opts = FormatOptions::default();
    let meta_opts = MetadataOptions::default();

    // In Symphonia 0.6, `probe()` returns the boxed `FormatReader` directly.
    let mut format = match symphonia::default::get_probe().probe(&hint, mss, fmt_opts, meta_opts) {
        Ok(reader) => reader,
        Err(e) => {
            log!("Symphonia probe failed: {:?}", e);
            return Err(());
        }
    };

    // Find the first audio track with a known codec. `codec_params` is an
    // `Option<CodecParameters>`; we want the `Audio` variant with a non-null
    // codec ID.
    let track = match format.tracks().iter().find(|t| {
        matches!(
            &t.codec_params,
            Some(CodecParameters::Audio(a)) if a.codec != CODEC_ID_NULL_AUDIO
        )
    }) {
        Some(t) => t,
        None => {
            log!("Symphonia: no supported audio tracks found in file");
            return Err(());
        }
    };

    let track_id = track.id;
    // Clone the audio codec parameters so we don't keep a borrow on `format`.
    let audio_params = match &track.codec_params {
        Some(CodecParameters::Audio(a)) => a.clone(),
        // Unreachable: the `find` above already guaranteed the audio variant.
        _ => {
            log!("Symphonia: selected track is not an audio track");
            return Err(());
        }
    };

    // Create the decoder via `get_codecs().make_audio_decoder(...)`.
    let dec_opts = AudioDecoderOptions::default();
    let mut decoder =
        match symphonia::default::get_codecs().make_audio_decoder(&audio_params, &dec_opts) {
            Ok(d) => d,
            Err(e) => {
                log!("Symphonia failed to create decoder: {:?}", e);
                return Err(());
            }
        };

    let mut out_pcm = Vec::<u8>::new();
    // Reused scratch buffer for the interleaved bytes of each decoded packet.
    let mut packet_bytes = Vec::<u8>::new();
    let mut out_rate: Option<u32> = None;
    let mut out_channels: Option<usize> = None;
    let mut consecutive_demux_errors: usize = 0;

    loop {
        // `next_packet()` returns `Ok(None)` at the end of the stream. An
        // `IoError` is also treated as a normal end-of-stream. Recoverable
        // `DecodeError`s (e.g. resyncing across junk/tag padding mid-MP3)
        // skip the bad packet rather than truncating the rest of the track.
        let packet = match format.next_packet() {
            Ok(Some(packet)) => {
                consecutive_demux_errors = 0;
                packet
            }
            Ok(None) => break,
            Err(SymphoniaError::IoError(_)) => break,
            // Chained OGG and similar formats — just stop here.
            Err(SymphoniaError::ResetRequired) => break,
            Err(SymphoniaError::DecodeError(e)) => {
                consecutive_demux_errors += 1;
                if consecutive_demux_errors > MAX_CONSECUTIVE_DEMUX_ERRORS {
                    log!("Symphonia demux error limit reached: {:?}", e);
                    break;
                }
                log_dbg!("Symphonia recoverable demux error: {:?}", e);
                continue;
            }
            Err(e) => {
                log!("Symphonia packet read error: {:?} (stopping decode)", e);
                break;
            }
        };

        if packet.track_id != track_id {
            continue;
        }

        // Symphonia has had panics on unusual-but-valid AAC streams (e.g. an
        // out-of-bounds scalefactor band index in its section-data parser).
        // Catch any such panic so a malformed file can't take down the whole
        // emulator: the packet is dropped and decoding continues.
        let decode_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            decoder.decode(&packet).map(|decoded| {
                // Remember the signal spec from the first successfully decoded
                // packet, then convert this packet's samples to interleaved
                // little-endian i16 bytes. Everything must happen inside the
                // closure because the decoded buffer borrows the decoder.
                let spec = decoded.spec();
                let spec_pair = (spec.rate(), spec.channels().count());
                decoded.copy_bytes_to_vec_interleaved_as::<i16>(&mut packet_bytes);
                spec_pair
            })
        }));

        let (rate, channels) = match decode_result {
            Ok(Ok(pair)) => {
                out_pcm.extend_from_slice(&packet_bytes);
                pair
            }
            Ok(Err(SymphoniaError::DecodeError(e))) => {
                // Corrupt frame — skip it and keep going.
                log!("Symphonia decode error (recoverable): {:?}", e);
                continue;
            }
            Ok(Err(e)) => {
                log!("Symphonia fatal decode error: {:?}", e);
                break;
            }
            Err(_) => {
                // The decoder's internal state can't be trusted after a panic,
                // so there's no point in trying to decode further packets.
                log!("Symphonia decoder panicked (skipping rest of stream)");
                break;
            }
        };

        if out_rate.is_none() {
            out_rate = Some(rate);
            out_channels = Some(channels);
        }
    }

    let (sample_rate, channels) = match (out_rate, out_channels) {
        (Some(rate), Some(channels)) => (rate, channels),
        _ => {
            log!("Symphonia: file yielded no valid audio data");
            return Err(());
        }
    };

    if out_pcm.is_empty() {
        log!("Symphonia: decoded PCM buffer is empty");
        return Err(());
    }

    Ok(SymphoniaDecodedToPcm {
        bytes: out_pcm,
        sample_rate,
        channels: channels.try_into().unwrap(),
    })
}

/// Demuxes an ISO-MP4 / M4A container into compressed AAC-LC (ADTS-framed) or
/// MP3 packets via Symphonia without decoding the audio to PCM up front.
pub fn demux_isomp4_to_packets(bytes: &[u8]) -> Option<(AudioFormat, CompressedPackets)> {
    if bytes.len() < 12 || &bytes[4..8] != b"ftyp" {
        return None;
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        demux_isomp4_to_packets_inner(bytes)
    }))
    .ok()
    .flatten()
}

fn demux_isomp4_to_packets_inner(bytes: &[u8]) -> Option<(AudioFormat, CompressedPackets)> {
    let mss = MediaSourceStream::new(Box::new(Cursor::new(bytes.to_vec())), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(
            &Hint::new(),
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .ok()?;

    let (track_id, params) = format.tracks().iter().find_map(|track| {
        let Some(CodecParameters::Audio(ref a)) = track.codec_params else {
            return None;
        };
        if a.codec == CODEC_ID_AAC || a.codec == CODEC_ID_MP3 {
            Some((track.id, a.clone()))
        } else {
            None
        }
    })?;

    let sample_rate = params.sample_rate?;
    let channels_per_frame = params
        .channels
        .as_ref()
        .map(|c| c.count() as u32)
        .unwrap_or(2);
    let is_aac = params.codec == CODEC_ID_AAC;
    let frames_per_packet = params
        .max_frames_per_packet
        .map(|n| n as u32)
        .unwrap_or(if is_aac { 1024 } else { 1152 });
    let magic_cookie = params
        .extra_data
        .as_ref()
        .map(|b| b.to_vec())
        .unwrap_or_default();

    let mut packet_bytes = Vec::new();
    let mut packet_offsets = vec![0usize];
    let mut consecutive_errors = 0usize;

    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => {
                consecutive_errors = 0;
                packet
            }
            Ok(None) => break,
            Err(SymphoniaError::IoError(_)) => break,
            Err(SymphoniaError::ResetRequired) => break,
            Err(SymphoniaError::DecodeError(_)) => {
                consecutive_errors += 1;
                if consecutive_errors > MAX_CONSECUTIVE_DEMUX_ERRORS {
                    break;
                }
                continue;
            }
            Err(_) => break,
        };
        if packet.track_id != track_id || packet.data.is_empty() {
            continue;
        }
        if is_aac {
            let already_adts = packet.data.len() >= 7
                && packet.data[0] == 0xFF
                && (packet.data[1] & 0xF6) == 0xF0;
            if !already_adts {
                let header =
                    adts_header_for_stream(sample_rate, channels_per_frame, packet.data.len())?;
                packet_bytes.extend_from_slice(&header);
            }
        }
        packet_bytes.extend_from_slice(&packet.data);
        packet_offsets.push(packet_bytes.len());
    }

    if packet_offsets.len() < 2 {
        return None;
    }

    let audio_format = if is_aac {
        AudioFormat::Mpeg4Aac
    } else {
        AudioFormat::MpegLayer3
    };
    Some((
        audio_format,
        CompressedPackets {
            sample_rate: f64::from(sample_rate),
            channels_per_frame,
            frames_per_packet,
            packet_bytes,
            packet_offsets,
            magic_cookie,
        },
    ))
}

/// MP3 or AAC decoder fed one frame at a time, keeping its state between
/// frames.
///
/// Layer III frames borrow bits from the frames before them (the "bit
/// reservoir"), and AAC frames overlap-add with the previous frame's MDCT
/// output, so a stream that arrives a frame or two at a time, like the packets
/// an app enqueues on an `AudioQueue`, can't be decoded by starting afresh for
/// each chunk.
pub struct FrameDecoder {
    decoder: Box<dyn AudioDecoder>,
    packet_bytes: Vec<u8>,
    is_aac: bool,
}

impl FrameDecoder {
    pub fn new_mp3() -> Option<Self> {
        let mut params = AudioCodecParameters::new();
        params.for_codec(CODEC_ID_MP3);
        Self::with_params(&params, "MP3", false)
    }

    /// AAC-LC decoder for raw access units (or ADTS-wrapped AAC frames) of a
    /// stream with the given sample rate and channel count.
    pub fn new_aac(sample_rate: u32, channels: u32) -> Option<Self> {
        let channels = match channels {
            1 => Position::FRONT_CENTER,
            2 => Position::FRONT_LEFT | Position::FRONT_RIGHT,
            _ => {
                log!("AAC: unsupported channel count {}", channels);
                return None;
            }
        };
        let mut params = AudioCodecParameters::new();
        params
            .for_codec(CODEC_ID_AAC)
            .with_sample_rate(sample_rate)
            .with_channels(Channels::Positioned(channels));
        Self::with_params(&params, "AAC", true)
    }

    fn with_params(params: &AudioCodecParameters, name: &str, is_aac: bool) -> Option<Self> {
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(|e| log!("Symphonia failed to create {} decoder: {:?}", name, e))
            .ok()?;
        Some(FrameDecoder {
            decoder,
            packet_bytes: Vec::new(),
            is_aac,
        })
    }

    pub fn reset(&mut self) {
        self.decoder.reset();
        self.packet_bytes.clear();
    }

    /// Decodes a single frame (an MPEG audio frame with its header, or a raw
    /// or ADTS-wrapped AAC access unit) to 16-bit little-endian interleaved
    /// PCM. Returns the PCM with its sample rate and channel count, or [None]
    /// if the frame couldn't be decoded, which is normal for the first frames
    /// after a discontinuity.
    pub fn decode_frame(&mut self, frame: &[u8]) -> Option<(&[u8], u32, u32)> {
        let payload = if self.is_aac
            && frame.len() >= 7
            && frame[0] == 0xFF
            && (frame[1] & 0xF6) == 0xF0
        {
            let hdr_len = if (frame[1] & 0x01) != 0 { 7 } else { 9 };
            frame.get(hdr_len..)?
        } else {
            frame
        };
        if payload.is_empty() {
            return None;
        }
        let packet = PacketRef::new(0, Timestamp::new(0), Duration::new(0), payload);
        let decoder = &mut self.decoder;
        let packet_bytes = &mut self.packet_bytes;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            decoder.decode_ref(&packet).map(|decoded| {
                let spec = decoded.spec();
                let spec_pair = (spec.rate(), spec.channels().count());
                decoded.copy_bytes_to_vec_interleaved_as::<i16>(packet_bytes);
                spec_pair
            })
        }));
        match result {
            Ok(Ok((rate, channels))) => Some((&self.packet_bytes, rate, channels as u32)),
            Ok(Err(e)) => {
                log_dbg!("Audio frame could not be decoded: {:?}", e);
                None
            }
            Err(_) => {
                log!("Symphonia frame decoder panicked; resetting it");
                self.decoder.reset();
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_mp3_fixture_both_whole_and_frame_by_frame() {
        let mp3 = include_bytes!("../../tests/fixtures/sine-440hz-mono.mp3").to_vec();
        let whole = decode_symphonia_to_pcm(Cursor::new(mp3.clone())).unwrap();
        assert_eq!(whole.sample_rate, 44100);
        assert_eq!(whole.channels, 1);
        assert!(whole.bytes.len() > 20_000);
        assert!(whole.bytes.iter().any(|&b| b != 0));

        let file = crate::audio::AudioFile::read_mp3_packets_from_vec(mp3).unwrap();
        let packets = file.compressed_packets().unwrap();
        let mut frame_dec = FrameDecoder::new_mp3().unwrap();
        let mut streamed_pcm = Vec::new();
        for idx in 0..packets.packet_count() {
            let (off, sz) = packets.packet_info(idx).unwrap();
            let slice = &packets.packet_bytes[off as usize..(off as usize + sz as usize)];
            if let Some((pcm, rate, ch)) = frame_dec.decode_frame(slice) {
                assert_eq!(rate, 44100);
                assert_eq!(ch, 1);
                streamed_pcm.extend_from_slice(pcm);
            }
        }
        assert!(streamed_pcm.len() > 20_000);
        assert!(streamed_pcm.iter().any(|&b| b != 0));
    }
}
