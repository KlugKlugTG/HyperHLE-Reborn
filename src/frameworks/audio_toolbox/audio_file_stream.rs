/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! `AudioFileStream.h` — incremental ("streaming") parsing of audio files.
//!
//! Apps that play data of unknown length (music players waiting on a download,
//! games whose sound banks are unpacked at runtime) call
//! `AudioFileStreamOpen`, hand every chunk to `AudioFileStreamParseBytes`, and
//! learn about the format through the property listener, and about the audio
//! data through the packets callback. Compressed streams (MP3, AAC) are
//! delivered as compressed packets for an `AudioQueue` or `AudioConverter`,
//! while linear PCM / container-decoded streams (WAV, CAF, AIFF/AIFC, AU) are
//! delivered as PCM frames with `inPacketDescriptions == NULL`, matching iOS.
//!
//! Apple's header documents the contract we follow: the property listener is
//! called as soon as a property's value means something,
//! `kAudioFileStreamProperty_ReadyToProducePackets` is reported before the
//! first packet callback, and packet descriptions carry the byte offset of
//! each packet in the buffer handed to the callback (or `NULL` for LPCM/CBR).
//! <https://developer.apple.com/documentation/audiotoolbox/audio_file_stream_services>

use super::audio_converter::AudioStreamPacketDescription;
use crate::abi::{CallFromHost, GuestFunction};
use crate::audio::{AudioDescription, AudioFile, AudioFormat};
use crate::environment::Environment;
use crate::frameworks::carbon_core::OSStatus;
use crate::frameworks::core_audio_types::{
    debug_fourcc, fourcc, kAudioFormatFlagIsBigEndian, kAudioFormatFlagIsFloat,
    kAudioFormatFlagIsPacked, kAudioFormatFlagIsSignedInteger, kAudioFormatLinearPCM,
    kAudioFormatMPEG4AAC, kAudioFormatMPEGLayer3, AudioStreamBasicDescription,
};
use crate::mem::{guest_size_of, ConstVoidPtr, MutPtr, MutVoidPtr, SafeRead};
use std::collections::HashMap;

pub type AudioFileStreamID = MutPtr<OpaqueAudioFileStreamID>;
type AudioFileTypeID = u32;

/// kAudioFileStreamError_UnsupportedFileType
const kAudioFileStreamError_UnsupportedFileType: OSStatus = fourcc(b"typ?") as i32;
/// kAudioFileStreamError_PropertyNotSupported
const kAudioFileStreamError_PropertyNotSupported: OSStatus = fourcc(b"prp?") as i32;
/// kAudioFileStreamError_ValueUnknown
const kAudioFileStreamError_ValueUnknown: OSStatus = fourcc(b"unk?") as i32;

pub type AudioFileStreamPropertyID = u32;
const kAudioFileStreamProperty_ReadyToProducePackets: AudioFileStreamPropertyID = fourcc(b"redy");
const kAudioFileStreamProperty_FileFormat: AudioFileStreamPropertyID = fourcc(b"ffmt");
const kAudioFileStreamProperty_DataFormat: AudioFileStreamPropertyID = fourcc(b"dfmt");
const kAudioFileStreamProperty_FormatList: AudioFileStreamPropertyID = fourcc(b"flst");
const kAudioFileStreamProperty_AudioDataByteCount: AudioFileStreamPropertyID = fourcc(b"bcnt");
const kAudioFileStreamProperty_AudioDataPacketCount: AudioFileStreamPropertyID = fourcc(b"pcnt");
const kAudioFileStreamProperty_MaximumPacketSize: AudioFileStreamPropertyID = fourcc(b"psze");
const kAudioFileStreamProperty_PacketSizeUpperBound: AudioFileStreamPropertyID = fourcc(b"pkub");
const kAudioFileStreamProperty_PacketSizeUpperBoundAlias: AudioFileStreamPropertyID =
    fourcc(b"pksz");
const kAudioFileStreamProperty_DataOffset: AudioFileStreamPropertyID = fourcc(b"doff");
const kAudioFileStreamProperty_MagicCookieData: AudioFileStreamPropertyID = fourcc(b"mgic");
const kAudioFileStreamProperty_MagicCookieDataAlias: AudioFileStreamPropertyID = fourcc(b"mgc ");
const kAudioFileStreamProperty_BitRate: AudioFileStreamPropertyID = fourcc(b"brat");

/// Apple `AudioFileStreamPropertyFlags`.
const kAudioFileStreamPropertyFlag_PropertyIsCached: u32 = 1;
#[allow(dead_code)]
const kAudioFileStreamPropertyFlag_CacheProperty: u32 = 2;

type AudioFileStreamPropertyListenerProc = GuestFunction;
type AudioFileStreamPacketsProc = GuestFunction;

#[repr(C, packed)]
pub struct OpaqueAudioFileStreamID {
    _pad: u8,
}
unsafe impl SafeRead for OpaqueAudioFileStreamID {}

/// Audio payload parsed so far.
#[derive(Clone)]
enum StreamPayload {
    /// Compressed packets (AAC, MP3) with per-packet offsets and optional
    /// codec magic cookie.
    Compressed(crate::audio::CompressedPackets),
    /// Uncompressed or container-decoded linear PCM frames. Every packet is a
    /// single frame of `bytes_per_packet` bytes, and iOS passes `NULL` for
    /// `inPacketDescriptions` in `AudioFileStreamPacketsProc`.
    LinearPcm {
        /// PCM bytes available so far, always a whole number of frames.
        pcm_bytes: Vec<u8>,
        /// Total audio data byte count declared by the container header.
        total_byte_count: u64,
        bytes_per_packet: u32,
        /// True when `pcm_bytes` is a verbatim slice of `buffer[data_offset..]`
        /// (e.g. uncompressed RIFF WAVE), allowing zero-copy delivery from the
        /// caller's `inData` buffer when contiguous.
        raw_in_buffer: bool,
    },
}

impl StreamPayload {
    fn byte_count(&self) -> u64 {
        match self {
            StreamPayload::Compressed(packets) => packets.byte_count(),
            StreamPayload::LinearPcm {
                total_byte_count, ..
            } => *total_byte_count,
        }
    }

    fn packet_count(&self) -> u64 {
        match self {
            StreamPayload::Compressed(packets) => packets.packet_count(),
            StreamPayload::LinearPcm {
                total_byte_count,
                bytes_per_packet,
                ..
            } => {
                if *bytes_per_packet > 0 {
                    total_byte_count / u64::from(*bytes_per_packet)
                } else {
                    0
                }
            }
        }
    }

    fn packet_size_upper_bound(&self) -> u32 {
        match self {
            StreamPayload::Compressed(packets) => packets.packet_size_upper_bound(),
            StreamPayload::LinearPcm {
                bytes_per_packet, ..
            } => *bytes_per_packet,
        }
    }

    fn magic_cookie(&self) -> &[u8] {
        match self {
            StreamPayload::Compressed(packets) => &packets.magic_cookie,
            StreamPayload::LinearPcm { .. } => &[],
        }
    }
}

/// What `AudioFileStreamParseBytes` learns from the bytes seen so far.
#[derive(Clone)]
struct ParsedStream {
    payload: StreamPayload,
    description: AudioStreamBasicDescription,
    file_type: AudioFileTypeID,
    data_offset: i64,
    /// Set once the property listener has been told about it, so each
    /// property is reported exactly once.
    reported: ReportedProperties,
}

#[derive(Default, Clone)]
struct ReportedProperties {
    data_format: bool,
    file_format: bool,
    data_offset: bool,
    audio_data_byte_count: bool,
    audio_data_packet_count: bool,
    magic_cookie: bool,
    bit_rate: bool,
    ready_to_produce_packets: bool,
}

pub struct AudioFileStreamHostObject {
    client_data: MutVoidPtr,
    property_listener: Option<AudioFileStreamPropertyListenerProc>,
    packets_proc: Option<AudioFileStreamPacketsProc>,
    file_type_hint: AudioFileTypeID,
    /// Everything the app has parsed so far. The parser is incremental in the
    /// sense that it re-reads this buffer, not in the sense that it keeps a
    /// partially consumed parse state.
    buffer: Vec<u8>,
    parsed: Option<ParsedStream>,
    /// Index of the first packet the app has not been given yet.
    next_packet: u64,
    /// A magic cookie the app supplied itself, for formats where the cookie
    /// is not inside the stream (the app gets it from elsewhere, e.g. an
    /// `AudioFile`).
    client_magic_cookie: Option<Vec<u8>>,
    /// Guest buffers allocated to hold reassembled/decoded packet data until
    /// `AudioFileStreamClose` (matching apps that hold `inInputData` pointers
    /// until closing the stream).
    allocated_buffers: Vec<MutVoidPtr>,
}

#[derive(Default)]
pub struct State {
    pub audio_file_streams: HashMap<AudioFileStreamID, AudioFileStreamHostObject>,
}
impl State {
    pub fn get(framework_state: &mut crate::frameworks::State) -> &mut Self {
        &mut framework_state.audio_toolbox.audio_file_stream
    }
}

fn registration(
    env: &mut Environment,
    stream: AudioFileStreamID,
) -> Option<&mut AudioFileStreamHostObject> {
    State::get(&mut env.framework_state)
        .audio_file_streams
        .get_mut(&stream)
}

/// Reports a property to the app's listener, with the flags iOS uses: a
/// property the app asked to have cached comes back flagged as cached.
fn notify_property(
    env: &mut Environment,
    stream: AudioFileStreamID,
    property_id: AudioFileStreamPropertyID,
) {
    let Some(host_object) = registration(env, stream) else {
        return;
    };
    let (Some(proc), user_data) = (host_object.property_listener, host_object.client_data) else {
        return;
    };
    // Apple's `AudioFileStream_PropertyListenerProc` receives `UInt32 *ioFlags`
    // (a pointer in guest memory, NOT a by-value integer!), so allocate a
    // guest `u32` initialized to `PropertyIsCached` for the duration of the
    // callback.
    let flags_ptr: MutPtr<u32> = env
        .mem
        .alloc_and_write(kAudioFileStreamPropertyFlag_PropertyIsCached);
    <GuestFunction as CallFromHost<
        (),
        (MutVoidPtr, AudioFileStreamID, u32, MutPtr<u32>),
    >>::call_from_host(&proc, env, (user_data, stream, property_id, flags_ptr));
    env.mem.free(flags_ptr.cast());
}

fn take_magic_cookie(host_object: &AudioFileStreamHostObject) -> Option<Vec<u8>> {
    if let Some(cookie) = &host_object.client_magic_cookie {
        return Some(cookie.clone());
    }
    let parsed = host_object.parsed.as_ref()?;
    let cookie = parsed.payload.magic_cookie();
    if cookie.is_empty() {
        None
    } else {
        Some(cookie.to_vec())
    }
}

pub fn AudioFileStreamOpen(
    env: &mut Environment,
    in_client_data: MutVoidPtr,
    in_property_listener_proc: MutVoidPtr,
    in_packets_proc: MutVoidPtr,
    in_file_type_hint: AudioFileTypeID,
    out_audio_file_stream: MutPtr<AudioFileStreamID>,
) -> OSStatus {
    let property_listener = if in_property_listener_proc.is_null() {
        None
    } else {
        Some(GuestFunction::from_addr_with_thumb_bit(
            in_property_listener_proc.to_bits(),
        ))
    };
    let packets_proc = if in_packets_proc.is_null() {
        None
    } else {
        Some(GuestFunction::from_addr_with_thumb_bit(
            in_packets_proc.to_bits(),
        ))
    };

    let stream: AudioFileStreamID = env.mem.alloc_and_write(OpaqueAudioFileStreamID { _pad: 0 });
    State::get(&mut env.framework_state)
        .audio_file_streams
        .insert(
            stream,
            AudioFileStreamHostObject {
                client_data: in_client_data,
                property_listener,
                packets_proc,
                file_type_hint: in_file_type_hint,
                buffer: Vec::new(),
                parsed: None,
                next_packet: 0,
                client_magic_cookie: None,
                allocated_buffers: Vec::new(),
            },
        );
    env.mem.write(out_audio_file_stream, stream);

    log_dbg!(
        "AudioFileStreamOpen(client_data={:?}, hint={}) -> {:?}",
        in_client_data,
        debug_fourcc(in_file_type_hint),
        stream
    );
    0
}

pub fn AudioFileStreamClose(
    env: &mut Environment,
    in_audio_file_stream: AudioFileStreamID,
) -> OSStatus {
    if in_audio_file_stream.is_null() {
        return kAudioFileStreamError_UnsupportedFileType;
    }
    if let Some(host_object) = State::get(&mut env.framework_state)
        .audio_file_streams
        .remove(&in_audio_file_stream)
    {
        for ptr in host_object.allocated_buffers {
            env.mem.free(ptr);
        }
    }
    env.mem.free(in_audio_file_stream.cast());
    0
}

/// Builds the ASBD the stream is described with. Mirrors what
/// `AudioFileGetProperty(kAudioFilePropertyDataFormat)` reports for the same
/// file (see `audio_file.rs`), so an app that switches from one API to the
/// other sees the same format and endianness/signedness flags.
fn describe_format(description: &AudioDescription) -> AudioStreamBasicDescription {
    // `CoreAudioTypes.h`: for linear PCM a packet is one frame, so the frame
    // and packet byte sizes are the same and neither may be zero. Compressed
    // formats keep a zero frame size because frames are not byte-aligned.
    let (is_linear_pcm, format_flags) = match description.format {
        AudioFormat::LinearPcm {
            is_float,
            is_little_endian,
        } => {
            let is_packed = description.bits_per_channel > 0
                && (description.bits_per_channel * description.channels_per_frame)
                    == (description.bytes_per_packet * 8);
            let flags = (u32::from(is_float) * kAudioFormatFlagIsFloat)
                | (u32::from(!is_float && matches!(description.bits_per_channel, 16 | 24 | 32))
                    * kAudioFormatFlagIsSignedInteger)
                | (u32::from(is_packed) * kAudioFormatFlagIsPacked)
                | (u32::from(!is_little_endian) * kAudioFormatFlagIsBigEndian);
            (true, flags)
        }
        AudioFormat::Mpeg4Aac | AudioFormat::MpegLayer3 => (false, 0),
    };
    AudioStreamBasicDescription {
        sample_rate: description.sample_rate,
        format_id: match description.format {
            AudioFormat::Mpeg4Aac => kAudioFormatMPEG4AAC,
            AudioFormat::MpegLayer3 => kAudioFormatMPEGLayer3,
            AudioFormat::LinearPcm { .. } => kAudioFormatLinearPCM,
        },
        format_flags,
        bytes_per_packet: description.bytes_per_packet,
        frames_per_packet: if is_linear_pcm {
            1
        } else {
            description.frames_per_packet
        },
        bytes_per_frame: if is_linear_pcm {
            description.bytes_per_packet
        } else {
            0
        },
        channels_per_frame: description.channels_per_frame,
        bits_per_channel: description.bits_per_channel,
        _reserved: 0,
    }
}

/// Detects the CoreAudio container `AudioFileTypeID` from leading magic bytes.
fn detect_container_file_type(buffer: &[u8], hint: AudioFileTypeID) -> AudioFileTypeID {
    if buffer.len() >= 12 && &buffer[0..4] == b"RIFF" && &buffer[8..12] == b"WAVE" {
        fourcc(b"WAVE")
    } else if buffer.starts_with(b"caff") {
        fourcc(b"caff")
    } else if buffer.len() >= 12 && &buffer[0..4] == b"FORM" && &buffer[8..12] == b"AIFC" {
        fourcc(b"AIFC")
    } else if buffer.len() >= 12 && &buffer[0..4] == b"FORM" && &buffer[8..12] == b"AIFF" {
        fourcc(b"AIFF")
    } else if buffer.starts_with(b".snd") {
        fourcc(b"snd ")
    } else if hint != 0 {
        hint
    } else {
        fourcc(b"WAVE")
    }
}

/// Incremental parser for uncompressed RIFF WAVE streams (8/16/24/32-bit PCM
/// and 32-bit IEEE float). Returns:
/// - `Some(Ok(...))` once the `fmt ` chunk and `data` chunk header are present
///   (even when only a prefix of the sample payload has arrived so far),
/// - `Some(Err(()))` when the buffer looks like a RIFF WAVE header that is
///   still arriving across chunks,
/// - `None` when the buffer is not an uncompressed RIFF WAVE stream so the
///   caller can fall back to MP3/AAC/Symphonia container decoders.
fn try_parse_riff_wave_lpcm(
    buffer: &[u8],
) -> Option<Result<(AudioDescription, StreamPayload, AudioFileTypeID, i64), ()>> {
    if buffer.is_empty() {
        return Some(Err(()));
    }
    if buffer.len() < 12 {
        if b"RIFF".starts_with(buffer) || buffer.starts_with(b"RIFF") {
            return Some(Err(()));
        }
        return None;
    }
    if &buffer[0..4] != b"RIFF" || &buffer[8..12] != b"WAVE" {
        return None;
    }

    let mut offset = 12usize;
    // (eff_tag, channels, sample_rate, block_align, bits_per_sample)
    let mut fmt_info: Option<(u16, u16, u32, u16, u16)> = None;

    while offset + 8 <= buffer.len() {
        let chunk_id = &buffer[offset..offset + 4];
        let chunk_size =
            u32::from_le_bytes(buffer[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let payload_start = offset + 8;

        if chunk_id == b"fmt " {
            if payload_start.saturating_add(chunk_size) > buffer.len() {
                return Some(Err(()));
            }
            if chunk_size < 16 {
                return None;
            }
            let fmt = &buffer[payload_start..payload_start + chunk_size];
            let raw_tag = u16::from_le_bytes([fmt[0], fmt[1]]);
            let channels = u16::from_le_bytes([fmt[2], fmt[3]]);
            let sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
            let block_align = u16::from_le_bytes([fmt[12], fmt[13]]);
            let bits_per_sample = u16::from_le_bytes([fmt[14], fmt[15]]);

            // Support WAVE_FORMAT_EXTENSIBLE (0xFFFE) for PCM/IEEE-float.
            let eff_tag = if raw_tag == 0xFFFE && chunk_size >= 40 {
                const KSDATAFORMAT_TAIL: [u8; 14] = [
                    0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B,
                    0x71,
                ];
                if fmt[26..40] == KSDATAFORMAT_TAIL {
                    u16::from_le_bytes([fmt[24], fmt[25]])
                } else {
                    raw_tag
                }
            } else {
                raw_tag
            };

            let is_valid_pcm = (eff_tag == 0x0001 && matches!(bits_per_sample, 8 | 16 | 24 | 32))
                || (eff_tag == 0x0003 && bits_per_sample == 32);
            if !is_valid_pcm || channels == 0 || sample_rate == 0 {
                // Compressed WAVE (e.g. ADPCM 0x0011, mu-law 0x0007): hand off
                // to AudioFile::read_from_vec.
                return None;
            }
            let expected_bpf = u32::from(channels) * u32::from(bits_per_sample) / 8;
            if expected_bpf == 0 || u32::from(block_align) != expected_bpf {
                return None;
            }
            fmt_info = Some((eff_tag, channels, sample_rate, block_align, bits_per_sample));
        } else if chunk_id == b"data" {
            let Some((eff_tag, channels, sample_rate, block_align, bits_per_sample)) = fmt_info
            else {
                return None;
            };
            let bpf = u32::from(block_align);
            let bpf_usize = bpf as usize;
            let avail = buffer.len().saturating_sub(payload_start).min(chunk_size);
            let complete_avail = (avail / bpf_usize) * bpf_usize;
            let total_byte_count = ((chunk_size / bpf_usize) * bpf_usize) as u64;
            let pcm_bytes = buffer[payload_start..payload_start + complete_avail].to_vec();

            let description = AudioDescription {
                sample_rate: f64::from(sample_rate),
                format: AudioFormat::LinearPcm {
                    is_float: eff_tag == 0x0003,
                    is_little_endian: true,
                },
                bytes_per_packet: bpf,
                frames_per_packet: 1,
                channels_per_frame: u32::from(channels),
                bits_per_channel: u32::from(bits_per_sample),
            };
            let payload = StreamPayload::LinearPcm {
                pcm_bytes,
                total_byte_count,
                bytes_per_packet: bpf,
                raw_in_buffer: true,
            };
            return Some(Ok((
                description,
                payload,
                fourcc(b"WAVE"),
                payload_start as i64,
            )));
        }

        let padded = chunk_size.saturating_add(chunk_size & 1);
        offset = match payload_start.checked_add(padded) {
            Some(next) => next,
            None => return None,
        };
    }

    // Still waiting for the remaining header chunks (`fmt ` or `data`).
    Some(Err(()))
}

/// Returns true when `buffer` (or `file_type_hint`) identifies a raw MP3 or
/// ADTS AAC bitstream rather than a PCM/ADPCM container. Falling back to
/// Symphonia's up-front PCM decode on an incomplete MP3/ADTS prefix would
/// misreport `kAudioFormatLinearPCM` instead of waiting for compressed frames.
fn is_raw_mpeg_or_adts_stream(buffer: &[u8], file_type_hint: AudioFileTypeID) -> bool {
    if file_type_hint == fourcc(b"MPG3")
        || file_type_hint == fourcc(b".mp3")
        || file_type_hint == fourcc(b"adts")
        || file_type_hint == fourcc(b"aac ")
    {
        return true;
    }
    if b"ID3".starts_with(buffer) || buffer.starts_with(b"ID3") {
        return true;
    }
    buffer.len() >= 2 && buffer[0] == 0xFF && (buffer[1] & 0xE0) == 0xE0
}

fn parse_stream_buffer(
    buffer: &[u8],
    file_type_hint: AudioFileTypeID,
) -> Option<(AudioDescription, StreamPayload, AudioFileTypeID, i64)> {
    if buffer.is_empty() {
        return None;
    }

    match try_parse_riff_wave_lpcm(buffer) {
        Some(Ok(parsed)) => return Some(parsed),
        Some(Err(())) => return None,
        None => {}
    }

    if let Some(mp3_file) = AudioFile::read_mp3_packets_from_vec(buffer.to_vec()) {
        let description = mp3_file.audio_description();
        let packets = mp3_file.compressed_packets()?.clone();
        return Some((
            description,
            StreamPayload::Compressed(packets),
            fourcc(b"MPG3"),
            0,
        ));
    }

    // ISO-MP4 / M4A (`ftyp`): demux compressed AAC-LC / MP3 packets via
    // Symphonia without decoding them to PCM up front.
    if let Some((format, packets)) =
        crate::audio::symphonia_formats::demux_isomp4_to_packets(buffer)
    {
        let description = AudioDescription {
            sample_rate: packets.sample_rate,
            format,
            bytes_per_packet: 0,
            frames_per_packet: packets.frames_per_packet,
            channels_per_frame: packets.channels_per_frame,
            bits_per_channel: 0,
        };
        return Some((
            description,
            StreamPayload::Compressed(packets),
            fourcc(b"m4af"),
            0,
        ));
    }

    let mut file = AudioFile::read_from_vec(buffer.to_vec()).ok()?;
    let description = file.audio_description();
    if let Some(packets) = file.compressed_packets().cloned() {
        let file_type = if buffer.starts_with(b"caff") {
            fourcc(b"caff")
        } else if matches!(description.format, AudioFormat::Mpeg4Aac) {
            fourcc(b"adts")
        } else {
            fourcc(b"MPG3")
        };
        return Some((
            description,
            StreamPayload::Compressed(packets),
            file_type,
            0,
        ));
    }

    if is_raw_mpeg_or_adts_stream(buffer, file_type_hint) {
        return None;
    }

    // Container-decoded linear PCM (CAF LPCM/IMA4, AIFF/AIFC, compressed WAV,
    // NeXT/Sun .au, etc.).
    let bpf = description.bytes_per_packet.max(1);
    let bpf_usize = bpf as usize;
    let total_bytes = (file.byte_count() / u64::from(bpf)) * u64::from(bpf);
    let mut pcm_bytes = vec![0u8; total_bytes as usize];
    let actual = file.read_bytes(0, &mut pcm_bytes).unwrap_or(0);
    let actual = (actual / bpf_usize) * bpf_usize;
    pcm_bytes.truncate(actual);
    let file_type = detect_container_file_type(buffer, file_type_hint);
    Some((
        description,
        StreamPayload::LinearPcm {
            pcm_bytes,
            total_byte_count: actual as u64,
            bytes_per_packet: bpf,
            raw_in_buffer: false,
        },
        file_type,
        0,
    ))
}

/// Delivers every packet completed since the last call to `ParseBytes`.
fn deliver_packets(
    env: &mut Environment,
    stream: AudioFileStreamID,
    in_data: ConstVoidPtr,
    prev_buf_len: usize,
    in_data_byte_size: u32,
) {
    // Take the stream out of the map for the duration of the loop: the
    // callbacks run guest code, and holding a borrow of `env.framework_state`
    // would make `env.mem` unusable.
    let Some(mut host_object) = State::get(&mut env.framework_state)
        .audio_file_streams
        .remove(&stream)
    else {
        return;
    };
    deliver_packets_inner(
        env,
        &mut host_object,
        in_data,
        prev_buf_len,
        in_data_byte_size,
    );
    State::get(&mut env.framework_state)
        .audio_file_streams
        .insert(stream, host_object);
}

fn deliver_packets_inner(
    env: &mut Environment,
    host_object: &mut AudioFileStreamHostObject,
    in_data: ConstVoidPtr,
    prev_buf_len: usize,
    in_data_byte_size: u32,
) {
    let Some(proc) = host_object.packets_proc else {
        return;
    };
    let Some(parsed) = host_object.parsed.clone() else {
        return;
    };
    let client_data = host_object.client_data;

    match parsed.payload {
        StreamPayload::LinearPcm {
            ref pcm_bytes,
            bytes_per_packet,
            raw_in_buffer,
            ..
        } => {
            if bytes_per_packet == 0 {
                return;
            }
            let bpp = u64::from(bytes_per_packet);
            let available_packets = (pcm_bytes.len() as u64) / bpp;
            if host_object.next_packet >= available_packets {
                return;
            }
            let start_byte = (host_object.next_packet * bpp) as usize;
            let packet_count = (available_packets - host_object.next_packet) as u32;
            let run_bytes = packet_count * bytes_per_packet;
            let data = &pcm_bytes[start_byte..start_byte + run_bytes as usize];

            // When the PCM payload lies contiguously inside the caller's
            // current `inData` buffer (e.g. an uncompressed RIFF WAVE passed
            // to `AudioFileStreamParseBytes`), hand back a pointer directly
            // into `inData`, matching Apple's zero-copy parser on iOS.
            // Otherwise keep the temporary guest buffer alive until
            // `AudioFileStreamClose` rather than freeing (and scrubbing) it
            // before `AudioFileStreamParseBytes` returns.
            let buf_start = (parsed.data_offset.max(0) as usize).saturating_add(start_byte);
            let buf_end = buf_start.saturating_add(run_bytes as usize);
            let input_ptr: ConstVoidPtr = if raw_in_buffer
                && !in_data.is_null()
                && buf_start >= prev_buf_len
                && buf_end <= prev_buf_len.saturating_add(in_data_byte_size as usize)
            {
                let rel_offset = (buf_start - prev_buf_len) as u32;
                (in_data.cast::<u8>() + rel_offset).cast()
            } else {
                let guest_data: MutPtr<u8> = env.mem.alloc(run_bytes).cast();
                env.mem
                    .bytes_at_mut(guest_data, run_bytes)
                    .copy_from_slice(data);
                host_object.allocated_buffers.push(guest_data.cast());
                guest_data.cast_const().cast()
            };

            let nz = if crate::log::is_module_enabled(module_path!()) {
                data.iter().filter(|&&b| b != 0).count()
            } else {
                0
            };
            log_dbg!(
                "AudioFileStreamPacketsProc(LPCM: input={:?}, bytes={}, packets={}, sr={}, bpc={}, nonzero={})",
                input_ptr,
                run_bytes,
                packet_count,
                { parsed.description.sample_rate },
                { parsed.description.bits_per_channel },
                nz
            );

            <GuestFunction as CallFromHost<
                (),
                (MutVoidPtr, u32, u32, ConstVoidPtr, ConstVoidPtr),
            >>::call_from_host(
                &proc,
                env,
                (
                    client_data,
                    run_bytes,
                    packet_count,
                    input_ptr,
                    ConstVoidPtr::null(),
                ),
            );

            host_object.next_packet = available_packets;
        }
        StreamPayload::Compressed(ref packets) => {
            let total_packets = packets.packet_count();
            let mut index = host_object.next_packet;
            while index < total_packets {
                // One callback per run of packets that are contiguous in the
                // buffer, which is how iOS batches them too.
                let Some((start, _)) = packets.packet_info(index) else {
                    break;
                };
                let mut run_end = index;
                let mut run_bytes = 0u32;
                let mut descriptions = Vec::new();
                while run_end < total_packets {
                    let Some((offset, size)) = packets.packet_info(run_end) else {
                        break;
                    };
                    descriptions.push(AudioStreamPacketDescription {
                        mStartOffset: (offset - start) as i64,
                        mVariableFramesInPacket: 0,
                        mDataByteSize: size,
                    });
                    run_bytes += size;
                    run_end += 1;
                }
                if descriptions.is_empty() {
                    break;
                }
                let packet_count = descriptions.len() as u32;
                let data = packets
                    .packet_bytes
                    .get(start as usize..(start + u64::from(run_bytes)) as usize)
                    .unwrap_or_default();
                let guest_data: MutPtr<u8> = env.mem.alloc(data.len() as u32).cast();
                env.mem
                    .bytes_at_mut(guest_data, data.len() as u32)
                    .copy_from_slice(data);
                host_object.allocated_buffers.push(guest_data.cast());
                let guest_descriptions = if desc_is_uniform(&descriptions) {
                    // iOS passes NULL when every packet has the same size, and
                    // the size is then `number_bytes / number_packets`.
                    ConstVoidPtr::null()
                } else {
                    let notes: MutPtr<AudioStreamPacketDescription> = env
                        .mem
                        .alloc(
                            descriptions.len() as u32
                                * guest_size_of::<AudioStreamPacketDescription>(),
                        )
                        .cast();
                    for (idx, description) in descriptions.iter().enumerate() {
                        env.mem.write(notes + idx as u32, *description);
                    }
                    notes.cast_const().cast()
                };

                <GuestFunction as CallFromHost<
                    (),
                    (MutVoidPtr, u32, u32, ConstVoidPtr, ConstVoidPtr),
                >>::call_from_host(
                    &proc,
                    env,
                    (
                        client_data,
                        run_bytes,
                        packet_count,
                        guest_data.cast_const().cast(),
                        guest_descriptions,
                    ),
                );

                if !guest_descriptions.is_null() {
                    env.mem.free(guest_descriptions.cast().cast_mut());
                }
                host_object.next_packet = run_end;
                index = run_end;
            }
        }
    }
}

fn desc_is_uniform(descriptions: &[AudioStreamPacketDescription]) -> bool {
    let Some(first) = descriptions.first() else {
        return true;
    };
    let size = first.mDataByteSize;
    descriptions.iter().all(|desc| desc.mDataByteSize == size)
}

pub fn AudioFileStreamParseBytes(
    env: &mut Environment,
    in_audio_file_stream: AudioFileStreamID,
    in_data_byte_size: u32,
    in_data: ConstVoidPtr,
    _in_discontinuity: u32,
) -> OSStatus {
    if in_data_byte_size > 0 && in_data.is_null() {
        return kAudioFileStreamError_UnsupportedFileType;
    }
    let data = if in_data_byte_size == 0 {
        Vec::new()
    } else {
        env.mem.bytes_at(in_data.cast(), in_data_byte_size).to_vec()
    };

    let Some(host_object) = registration(env, in_audio_file_stream) else {
        return kAudioFileStreamError_UnsupportedFileType;
    };
    let prev_buf_len = host_object.buffer.len();
    host_object.buffer.extend_from_slice(&data);
    let hint = host_object.file_type_hint;
    let buffer = host_object.buffer.clone();

    // Re-parse the buffer: an incomplete header or packet at the end of the
    // previous chunk may now be complete.
    let Some((description, payload, file_type, data_offset)) = parse_stream_buffer(&buffer, hint)
    else {
        return 0;
    };

    let host_object = registration(env, in_audio_file_stream).unwrap();
    let prev_reported = host_object
        .parsed
        .as_ref()
        .map(|parsed| parsed.reported.clone())
        .unwrap_or_default();
    let asbd = describe_format(&description);
    let in_nz = if crate::log::is_module_enabled(module_path!()) {
        data.iter().filter(|&&b| b != 0).count()
    } else {
        0
    };
    log_dbg!(
        "AudioFileStreamParseBytes({:?}, in_data={:?}, +{} bytes, in_nonzero={}, total={}) -> file={} fmt={} sr={} ch={} bpc={} bytes={}",
        in_audio_file_stream,
        in_data,
        in_data_byte_size,
        in_nz,
        buffer.len(),
        debug_fourcc(file_type),
        debug_fourcc(asbd.format_id),
        { asbd.sample_rate },
        { asbd.channels_per_frame },
        { asbd.bits_per_channel },
        payload.byte_count()
    );
    host_object.parsed = Some(ParsedStream {
        payload,
        description: asbd,
        file_type,
        data_offset,
        reported: prev_reported,
    });

    // Report properties in the order iOS does: format and byte/packet counts
    // first so the app can allocate buffers in its property listener, then the
    // cookie and bit rate, and `ReadyToProducePackets` last before delivering
    // packet callbacks.
    report_once(
        env,
        in_audio_file_stream,
        |reported| &mut reported.file_format,
        kAudioFileStreamProperty_FileFormat,
    );
    report_once(
        env,
        in_audio_file_stream,
        |reported| &mut reported.data_format,
        kAudioFileStreamProperty_DataFormat,
    );
    report_once(
        env,
        in_audio_file_stream,
        |reported| &mut reported.data_offset,
        kAudioFileStreamProperty_DataOffset,
    );
    report_once(
        env,
        in_audio_file_stream,
        |reported| &mut reported.audio_data_byte_count,
        kAudioFileStreamProperty_AudioDataByteCount,
    );
    report_once(
        env,
        in_audio_file_stream,
        |reported| &mut reported.audio_data_packet_count,
        kAudioFileStreamProperty_AudioDataPacketCount,
    );
    if take_magic_cookie(registration(env, in_audio_file_stream).unwrap()).is_some() {
        report_once(
            env,
            in_audio_file_stream,
            |reported| &mut reported.magic_cookie,
            kAudioFileStreamProperty_MagicCookieData,
        );
    }
    report_once(
        env,
        in_audio_file_stream,
        |reported| &mut reported.bit_rate,
        kAudioFileStreamProperty_BitRate,
    );
    report_once(
        env,
        in_audio_file_stream,
        |reported| &mut reported.ready_to_produce_packets,
        kAudioFileStreamProperty_ReadyToProducePackets,
    );

    deliver_packets(
        env,
        in_audio_file_stream,
        in_data,
        prev_buf_len,
        in_data_byte_size,
    );
    0
}

pub fn AudioFileStreamSeek(
    env: &mut Environment,
    in_audio_file_stream: AudioFileStreamID,
    in_packet_offset: i64,
    out_data_byte_offset: MutPtr<i64>,
    io_flags: MutPtr<u32>,
) -> OSStatus {
    if in_packet_offset < 0 {
        return kAudioFileStreamError_ValueUnknown;
    }
    let pkt = in_packet_offset as u64;
    let byte_offset = {
        let Some(host_object) = registration(env, in_audio_file_stream) else {
            return kAudioFileStreamError_UnsupportedFileType;
        };
        let Some(ref parsed) = host_object.parsed else {
            return kAudioFileStreamError_ValueUnknown;
        };
        let rel = match parsed.payload {
            StreamPayload::LinearPcm {
                bytes_per_packet, ..
            } => pkt.saturating_mul(u64::from(bytes_per_packet)) as i64,
            StreamPayload::Compressed(ref packets) => {
                let Some((off, _)) = packets.packet_info(pkt) else {
                    return kAudioFileStreamError_ValueUnknown;
                };
                off as i64
            }
        };
        host_object.next_packet = pkt;
        rel
    };
    if !out_data_byte_offset.is_null() {
        env.mem.write(out_data_byte_offset, byte_offset);
    }
    if !io_flags.is_null() {
        env.mem.write(io_flags, 0);
    }
    0
}

fn report_once(
    env: &mut Environment,
    stream: AudioFileStreamID,
    reported: impl FnOnce(&mut ReportedProperties) -> &mut bool,
    property_id: AudioFileStreamPropertyID,
) {
    let Some(host_object) = registration(env, stream) else {
        return;
    };
    let Some(parsed) = host_object.parsed.as_mut() else {
        return;
    };
    let flag = reported(&mut parsed.reported);
    if *flag {
        return;
    }
    *flag = true;
    notify_property(env, stream, property_id);
}

fn bit_rate(parsed: &ParsedStream) -> u32 {
    let seconds = if parsed.description.sample_rate > 0.0 {
        parsed.payload.packet_count() as f64 * parsed.description.frames_per_packet as f64
            / parsed.description.sample_rate
    } else {
        0.0
    };
    if seconds > 0.0 {
        (parsed.payload.byte_count() as f64 * 8.0 / seconds) as u32
    } else {
        0
    }
}

fn property_size(
    host_object: &AudioFileStreamHostObject,
    property_id: AudioFileStreamPropertyID,
) -> Option<u32> {
    let parsed = host_object.parsed.as_ref();
    let size = match property_id {
        kAudioFileStreamProperty_FileFormat
        | kAudioFileStreamProperty_BitRate
        | kAudioFileStreamProperty_PacketSizeUpperBound
        | kAudioFileStreamProperty_PacketSizeUpperBoundAlias
        | kAudioFileStreamProperty_MaximumPacketSize
        | kAudioFileStreamProperty_ReadyToProducePackets => 4,
        kAudioFileStreamProperty_AudioDataByteCount
        | kAudioFileStreamProperty_AudioDataPacketCount
        | kAudioFileStreamProperty_DataOffset => 8,
        kAudioFileStreamProperty_DataFormat => {
            std::mem::size_of::<AudioStreamBasicDescription>() as u32
        }
        // A FormatList is one FormatListItem: an ASBD plus the channel layout
        // tag that follows it.
        kAudioFileStreamProperty_FormatList => {
            (std::mem::size_of::<AudioStreamBasicDescription>() + 4) as u32
        }
        kAudioFileStreamProperty_MagicCookieData
        | kAudioFileStreamProperty_MagicCookieDataAlias => {
            return Some(take_magic_cookie(host_object)?.len() as u32)
        }
        _ => return None,
    };
    parsed?;
    Some(size)
}

fn is_writable_property(property_id: AudioFileStreamPropertyID) -> bool {
    // Apple lets the app correct these two: the cookie for streams that carry
    // it out of band, and the bit rate for what it is about to play.
    matches!(
        property_id,
        kAudioFileStreamProperty_MagicCookieData
            | kAudioFileStreamProperty_MagicCookieDataAlias
            | kAudioFileStreamProperty_BitRate
    )
}

pub fn AudioFileStreamGetPropertyInfo(
    env: &mut Environment,
    in_audio_file_stream: AudioFileStreamID,
    in_property_id: AudioFileStreamPropertyID,
    out_property_data_size: MutPtr<u32>,
    out_writable: MutPtr<u8>,
) -> OSStatus {
    let Some(host_object) = registration(env, in_audio_file_stream) else {
        return kAudioFileStreamError_UnsupportedFileType;
    };
    let Some(size) = property_size(host_object, in_property_id) else {
        return kAudioFileStreamError_PropertyNotSupported;
    };
    if !out_property_data_size.is_null() {
        env.mem.write(out_property_data_size, size);
    }
    if !out_writable.is_null() {
        env.mem
            .write(out_writable, u8::from(is_writable_property(in_property_id)));
    }
    0
}

/// What `AudioFileStreamGetProperty` should hand back. The value is computed
/// while the stream is borrowed, then written after the borrow ends, because
/// `env.mem` and `env.framework_state` cannot both be borrowed at once.
fn property_is_known(property_id: AudioFileStreamPropertyID) -> bool {
    matches!(
        property_id,
        kAudioFileStreamProperty_FileFormat
            | kAudioFileStreamProperty_DataFormat
            | kAudioFileStreamProperty_FormatList
            | kAudioFileStreamProperty_AudioDataByteCount
            | kAudioFileStreamProperty_AudioDataPacketCount
            | kAudioFileStreamProperty_DataOffset
            | kAudioFileStreamProperty_MaximumPacketSize
            | kAudioFileStreamProperty_PacketSizeUpperBound
            | kAudioFileStreamProperty_PacketSizeUpperBoundAlias
            | kAudioFileStreamProperty_MagicCookieData
            | kAudioFileStreamProperty_MagicCookieDataAlias
            | kAudioFileStreamProperty_BitRate
            | kAudioFileStreamProperty_ReadyToProducePackets
    )
}

fn read_property(
    host_object: &AudioFileStreamHostObject,
    property_id: AudioFileStreamPropertyID,
) -> Option<Vec<u8>> {
    // Before the header is parsed every property reads as zero, which is what
    // an app polling them early sees on iOS.
    let parsed = host_object.parsed.as_ref();
    match property_id {
        kAudioFileStreamProperty_FileFormat => Some(
            parsed
                .map_or(0u32, |parsed| parsed.file_type)
                .to_le_bytes()
                .to_vec(),
        ),
        kAudioFileStreamProperty_DataFormat => Some(
            parsed
                .map_or([0u8; 40], |parsed| asbd_bytes(&parsed.description))
                .to_vec(),
        ),
        kAudioFileStreamProperty_FormatList => {
            let Some(parsed) = parsed else {
                return Some(Vec::new());
            };
            let mut data = asbd_bytes(&parsed.description).to_vec();
            // kAudioChannelLayoutTag_UseChannelDescriptions is zero, and a
            // layout tag of zero means "use the ASBD": what iOS reports for a
            // plain stereo/mono stream.
            data.extend_from_slice(&0u32.to_le_bytes());
            Some(data)
        }
        kAudioFileStreamProperty_AudioDataByteCount => Some(
            parsed
                .map_or(0u64, |p| p.payload.byte_count())
                .to_le_bytes()
                .to_vec(),
        ),
        kAudioFileStreamProperty_AudioDataPacketCount => Some(
            parsed
                .map_or(0u64, |p| p.payload.packet_count())
                .to_le_bytes()
                .to_vec(),
        ),
        kAudioFileStreamProperty_DataOffset => Some(
            parsed
                .map_or(0i64, |p| p.data_offset)
                .to_le_bytes()
                .to_vec(),
        ),
        kAudioFileStreamProperty_PacketSizeUpperBound
        | kAudioFileStreamProperty_PacketSizeUpperBoundAlias
        | kAudioFileStreamProperty_MaximumPacketSize => Some(
            parsed
                .map_or(0u32, |p| p.payload.packet_size_upper_bound())
                .to_le_bytes()
                .to_vec(),
        ),
        kAudioFileStreamProperty_MagicCookieData
        | kAudioFileStreamProperty_MagicCookieDataAlias => take_magic_cookie(host_object),
        kAudioFileStreamProperty_BitRate => {
            Some(parsed.map_or(0u32, bit_rate).to_le_bytes().to_vec())
        }
        kAudioFileStreamProperty_ReadyToProducePackets => {
            Some(u32::from(parsed.is_some()).to_le_bytes().to_vec())
        }
        _ => None,
    }
}

pub fn AudioFileStreamGetProperty(
    env: &mut Environment,
    in_audio_file_stream: AudioFileStreamID,
    in_property_id: AudioFileStreamPropertyID,
    io_property_data_size: MutPtr<u32>,
    out_property_data: MutVoidPtr,
) -> OSStatus {
    if !property_is_known(in_property_id) {
        log!(
            "AudioFileStreamGetProperty: property {} is not implemented",
            debug_fourcc(in_property_id)
        );
        return kAudioFileStreamError_PropertyNotSupported;
    }
    let Some(reply) = registration(env, in_audio_file_stream)
        .and_then(|host_object| read_property(host_object, in_property_id))
    else {
        return kAudioFileStreamError_PropertyNotSupported;
    };

    let size = env.mem.read(io_property_data_size) as usize;
    let n = size.min(reply.len());
    if !out_property_data.is_null() && n > 0 {
        env.mem
            .bytes_at_mut(out_property_data.cast(), n as u32)
            .copy_from_slice(&reply[..n]);
    }
    env.mem.write(io_property_data_size, n as u32);
    log_dbg!(
        "AudioFileStreamGetProperty({:?}, prop={}, req_size={} -> {}, out={:?})",
        in_audio_file_stream,
        debug_fourcc(in_property_id),
        size,
        n,
        out_property_data
    );
    0
}

fn asbd_bytes(description: &AudioStreamBasicDescription) -> [u8; 40] {
    // `AudioStreamBasicDescription` is 40 bytes on 32-bit ARM iOS:
    // `mSampleRate` is an 8-byte `Float64`, followed by eight 4-byte `UInt32`
    // fields.
    let mut bytes = [0u8; 40];
    bytes[0..8].copy_from_slice(&description.sample_rate.to_le_bytes());
    bytes[8..12].copy_from_slice(&description.format_id.to_le_bytes());
    bytes[12..16].copy_from_slice(&description.format_flags.to_le_bytes());
    bytes[16..20].copy_from_slice(&description.bytes_per_packet.to_le_bytes());
    bytes[20..24].copy_from_slice(&description.frames_per_packet.to_le_bytes());
    bytes[24..28].copy_from_slice(&description.bytes_per_frame.to_le_bytes());
    bytes[28..32].copy_from_slice(&description.channels_per_frame.to_le_bytes());
    bytes[32..36].copy_from_slice(&description.bits_per_channel.to_le_bytes());
    bytes[36..40].copy_from_slice(&description._reserved.to_le_bytes());
    bytes
}

pub fn AudioFileStreamSetProperty(
    env: &mut Environment,
    in_audio_file_stream: AudioFileStreamID,
    in_property_id: AudioFileStreamPropertyID,
    in_property_data_size: u32,
    in_property_data: ConstVoidPtr,
) -> OSStatus {
    let data = env
        .mem
        .bytes_at(in_property_data.cast(), in_property_data_size)
        .to_vec();
    let Some(host_object) = registration(env, in_audio_file_stream) else {
        return kAudioFileStreamError_UnsupportedFileType;
    };
    match in_property_id {
        kAudioFileStreamProperty_MagicCookieData
        | kAudioFileStreamProperty_MagicCookieDataAlias => {
            host_object.client_magic_cookie = Some(data);
            0
        }
        kAudioFileStreamProperty_BitRate | kAudioFileStreamProperty_AudioDataPacketCount => {
            // Advisory: nothing in the pipeline uses a corrected count yet.
            0
        }
        _ => {
            log!(
                "AudioFileStreamSetProperty: property {} is not writable",
                debug_fourcc(in_property_id)
            );
            kAudioFileStreamError_PropertyNotSupported
        }
    }
}

pub const FUNCTIONS: crate::dyld::FunctionExports = &[
    crate::dyld::export_c_func!(AudioFileStreamOpen(_, _, _, _, _)),
    crate::dyld::export_c_func!(AudioFileStreamClose(_)),
    crate::dyld::export_c_func!(AudioFileStreamParseBytes(_, _, _, _)),
    crate::dyld::export_c_func!(AudioFileStreamSeek(_, _, _, _)),
    crate::dyld::export_c_func!(AudioFileStreamGetPropertyInfo(_, _, _, _)),
    crate::dyld::export_c_func!(AudioFileStreamGetProperty(_, _, _, _)),
    crate::dyld::export_c_func!(AudioFileStreamSetProperty(_, _, _, _)),
];

#[cfg(test)]
mod stream_format_tests {
    use super::*;
    use crate::audio::{AudioDescription, AudioFormat, CompressedPackets};

    fn description(format: AudioFormat) -> AudioDescription {
        AudioDescription {
            sample_rate: 44100.0,
            format,
            bytes_per_packet: 417,
            frames_per_packet: 1152,
            channels_per_frame: 2,
            bits_per_channel: 0,
        }
    }

    fn make_wav(bits_per_sample: u16, channels: u16, sample_rate: u32, payload: &[u8]) -> Vec<u8> {
        let block_align = channels * (bits_per_sample / 8);
        let byte_rate = sample_rate * u32::from(block_align);
        let data_len = payload.len() as u32;
        let riff_len = 36 + data_len;
        let mut wav = Vec::with_capacity(44 + payload.len());
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&riff_len.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&byte_rate.to_le_bytes());
        wav.extend_from_slice(&block_align.to_le_bytes());
        wav.extend_from_slice(&bits_per_sample.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        wav.extend_from_slice(payload);
        wav
    }

    #[test]
    fn describes_compressed_formats_with_their_core_audio_format_ids() {
        // Apple `CoreAudioTypes.h`: kAudioFormatMPEGLayer3 = '.mp3',
        // kAudioFormatMPEG4AAC = 'aac '. The stream reports the same ids in
        // its DataFormat, and apps compare them to pick a decoder.
        let mp3 = describe_format(&description(AudioFormat::MpegLayer3));
        let mp3_format = mp3.format_id;
        let mp3_frames = mp3.frames_per_packet;
        let mp3_bytes_per_frame = mp3.bytes_per_frame;
        assert_eq!(mp3_format, fourcc(b".mp3"));
        assert_eq!(mp3_frames, 1152);
        assert_eq!(mp3_bytes_per_frame, 0);

        let aac = describe_format(&description(AudioFormat::Mpeg4Aac));
        let aac_format = aac.format_id;
        let aac_channels = aac.channels_per_frame;
        assert_eq!(aac_format, fourcc(b"aac "));
        assert_eq!(aac_channels, 2);
    }

    #[test]
    fn describes_linear_pcm_with_a_real_bytes_per_frame() {
        let pcm = describe_format(&description(AudioFormat::LinearPcm {
            is_float: false,
            is_little_endian: true,
        }));
        let pcm_format = pcm.format_id;
        let pcm_frames = pcm.frames_per_packet;
        let pcm_bytes_per_frame = pcm.bytes_per_frame;
        assert_eq!(pcm_format, kAudioFormatLinearPCM);
        // A PCM "packet" is one frame, so its byte size must be per frame
        // rather than zero like the compressed formats above.
        assert_eq!(pcm_frames, 1);
        assert_eq!(pcm_bytes_per_frame, 417);
    }

    #[test]
    fn sets_linear_pcm_flags_for_8bit_and_16bit_wav() {
        let pcm16 = describe_format(&AudioDescription {
            sample_rate: 22050.0,
            format: AudioFormat::LinearPcm {
                is_float: false,
                is_little_endian: true,
            },
            bytes_per_packet: 2,
            frames_per_packet: 1,
            channels_per_frame: 1,
            bits_per_channel: 16,
        });
        let flags16 = pcm16.format_flags;
        assert_eq!(
            flags16,
            kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked
        );
        assert_eq!(flags16 & kAudioFormatFlagIsBigEndian, 0);

        // 8-bit WAV PCM is unsigned on iOS/CoreAudio (`Packed`, not `Signed`).
        let pcm8 = describe_format(&AudioDescription {
            sample_rate: 22050.0,
            format: AudioFormat::LinearPcm {
                is_float: false,
                is_little_endian: true,
            },
            bytes_per_packet: 1,
            frames_per_packet: 1,
            channels_per_frame: 1,
            bits_per_channel: 8,
        });
        let flags8 = pcm8.format_flags;
        assert_eq!(flags8, kAudioFormatFlagIsPacked);
    }

    #[test]
    fn serializes_40_byte_asbd_with_f64_sample_rate() {
        let desc = AudioStreamBasicDescription {
            sample_rate: 22050.0,
            format_id: kAudioFormatLinearPCM,
            format_flags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
            bytes_per_packet: 2,
            frames_per_packet: 1,
            bytes_per_frame: 2,
            channels_per_frame: 1,
            bits_per_channel: 16,
            _reserved: 0,
        };
        let bytes = asbd_bytes(&desc);
        assert_eq!(f64::from_le_bytes(bytes[0..8].try_into().unwrap()), 22050.0);
        assert_eq!(
            u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
            kAudioFormatLinearPCM
        );
        assert_eq!(
            u32::from_le_bytes(bytes[12..16].try_into().unwrap()),
            kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked
        );
        assert_eq!(u32::from_le_bytes(bytes[16..20].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(bytes[20..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(bytes[28..32].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(bytes[32..36].try_into().unwrap()), 16);
        assert_eq!(u32::from_le_bytes(bytes[36..40].try_into().unwrap()), 0);
    }

    #[test]
    fn parses_riff_wave_lpcm_incrementally_and_in_one_shot() {
        let samples: [u8; 8] = [0x10, 0x01, 0x20, 0x02, 0x30, 0x03, 0x40, 0x04];
        let wav = make_wav(16, 1, 22050, &samples);

        // Incomplete header (< 44 bytes) yields None rather than an error.
        assert!(parse_stream_buffer(&wav[..20], 0).is_none());

        // Header + 5 payload bytes (2 complete 16-bit frames + 1 half-sample).
        let (desc, payload, ftype, data_off) = parse_stream_buffer(&wav[..49], 0).unwrap();
        assert_eq!(ftype, fourcc(b"WAVE"));
        assert_eq!(data_off, 44);
        assert_eq!(desc.sample_rate, 22050.0);
        assert_eq!(desc.bits_per_channel, 16);
        assert_eq!(payload.byte_count(), 8);
        assert_eq!(payload.packet_count(), 4);
        match payload {
            StreamPayload::LinearPcm { pcm_bytes, .. } => {
                assert_eq!(pcm_bytes, &samples[..4]);
            }
            StreamPayload::Compressed(_) => panic!("expected LinearPcm"),
        }

        // Full buffer delivers all 8 bytes (4 frames).
        let (_, full_payload, _, _) = parse_stream_buffer(&wav, 0).unwrap();
        match full_payload {
            StreamPayload::LinearPcm { pcm_bytes, .. } => {
                assert_eq!(pcm_bytes, &samples[..]);
            }
            StreamPayload::Compressed(_) => panic!("expected LinearPcm"),
        }
    }

    #[test]
    fn parses_mp3_stream_as_compressed_packets() {
        let mp3_bytes = include_bytes!("../../../tests/fixtures/sine-440hz-mono.mp3");
        let (desc, payload, ftype, _) = parse_stream_buffer(mp3_bytes, 0).unwrap();
        assert_eq!(ftype, fourcc(b"MPG3"));
        assert!(matches!(desc.format, AudioFormat::MpegLayer3));
        assert!(matches!(payload, StreamPayload::Compressed(_)));
        assert!(payload.packet_count() > 0);
    }

    #[test]
    fn reports_a_bit_rate_from_the_packet_count_and_frame_size() {
        // 40 one-byte packets of 1152 frames at 44.1 kHz last
        // 40 * 1152 / 44100 = 1.0449 s, so 320 payload bits are 306 bits/s.
        let packets = CompressedPackets {
            sample_rate: 44100.0,
            channels_per_frame: 2,
            frames_per_packet: 1152,
            packet_bytes: vec![0; 40],
            packet_offsets: (0..=40).collect(),
            magic_cookie: Vec::new(),
        };
        let parsed = ParsedStream {
            description: describe_format(&description(AudioFormat::MpegLayer3)),
            file_type: fourcc(b"MPG3"),
            data_offset: 0,
            reported: ReportedProperties::default(),
            payload: StreamPayload::Compressed(packets),
        };
        assert_eq!(bit_rate(&parsed), 306);
    }

    #[test]
    fn treats_equal_packet_sizes_as_uniform() {
        let mut descriptions = [
            AudioStreamPacketDescription {
                mStartOffset: 0,
                mVariableFramesInPacket: 0,
                mDataByteSize: 417,
            },
            AudioStreamPacketDescription {
                mStartOffset: 417,
                mVariableFramesInPacket: 0,
                mDataByteSize: 417,
            },
        ];
        assert!(desc_is_uniform(&descriptions));
        descriptions[1].mDataByteSize = 418;
        assert!(!desc_is_uniform(&descriptions));
        assert!(desc_is_uniform(&[]));
    }

    #[test]
    fn skips_odd_sized_riff_chunks_and_preserves_raw_in_buffer_offset() {
        let samples: [u8; 6] = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66];
        // Build a RIFF WAVE with a 3-byte odd-sized JUNK chunk (+ 1 pad byte)
        // between `fmt ` and `data`, verifying RIFF even-byte chunk alignment
        // and exact `data_offset` tracking for zero-copy `inData` delivery.
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        let riff_len: u32 = 4 + (8 + 16) + (8 + 4) + (8 + samples.len() as u32);
        wav.extend_from_slice(&riff_len.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&16000u32.to_le_bytes());
        wav.extend_from_slice(&32000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"JUNK");
        wav.extend_from_slice(&3u32.to_le_bytes());
        wav.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0x00]); // 3 bytes + 1 pad
        let expected_data_off = wav.len() + 8;
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(samples.len() as u32).to_le_bytes());
        wav.extend_from_slice(&samples);

        let (desc, payload, ftype, data_off) = parse_stream_buffer(&wav, 0).unwrap();
        assert_eq!(ftype, fourcc(b"WAVE"));
        assert_eq!(data_off, expected_data_off as i64);
        assert_eq!(desc.sample_rate, 16000.0);
        match payload {
            StreamPayload::LinearPcm {
                pcm_bytes,
                total_byte_count,
                bytes_per_packet,
                raw_in_buffer,
            } => {
                assert!(raw_in_buffer);
                assert_eq!(total_byte_count, 6);
                assert_eq!(bytes_per_packet, 2);
                assert_eq!(pcm_bytes, &samples[..]);
            }
            StreamPayload::Compressed(_) => panic!("expected LinearPcm"),
        }
    }

    #[test]
    fn supports_canonical_and_alias_property_fourccs() {
        let samples: [u8; 4] = [0x01, 0x02, 0x03, 0x04];
        let wav = make_wav(16, 1, 22050, &samples);
        let (desc, payload, file_type, data_offset) = parse_stream_buffer(&wav, 0).unwrap();
        let mut host = AudioFileStreamHostObject {
            client_data: MutVoidPtr::null(),
            property_listener: None,
            packets_proc: None,
            file_type_hint: 0,
            buffer: wav,
            parsed: Some(ParsedStream {
                payload,
                description: describe_format(&desc),
                file_type,
                data_offset,
                reported: ReportedProperties::default(),
            }),
            next_packet: 0,
            client_magic_cookie: Some(vec![0xDE, 0xAD]),
            allocated_buffers: Vec::new(),
        };

        for id in [fourcc(b"pkub"), fourcc(b"pksz")] {
            assert!(property_is_known(id));
            assert_eq!(property_size(&host, id), Some(4));
            assert_eq!(read_property(&host, id).unwrap(), 2u32.to_le_bytes());
        }
        for id in [fourcc(b"mgic"), fourcc(b"mgc ")] {
            assert!(property_is_known(id));
            assert!(is_writable_property(id));
            assert_eq!(property_size(&host, id), Some(2));
            assert_eq!(read_property(&host, id).unwrap(), vec![0xDE, 0xAD]);
        }
        host.client_magic_cookie = None;
        assert_eq!(property_size(&host, fourcc(b"mgic")), None);
    }

    #[test]
    fn mp3_stream_arriving_in_small_chunks_never_falls_back_to_lpcm() {
        let mp3_bytes = include_bytes!("../../../tests/fixtures/sine-440hz-mono.mp3");
        // Partial ID3v2 header must wait (`None`), not decode as PCM.
        assert!(parse_stream_buffer(&mp3_bytes[..16], 0).is_none());

        // Find the end of the first audio frame + 2 trailing bytes of the next
        // header (the exact boundary that used to fail `parse_mp3_packets` and
        // fall through to Symphonia PCM decode).
        for split in (64..mp3_bytes.len().min(1200)).step_by(17) {
            if let Some((desc, payload, ftype, _)) = parse_stream_buffer(&mp3_bytes[..split], 0) {
                assert_eq!(ftype, fourcc(b"MPG3"));
                assert!(matches!(desc.format, AudioFormat::MpegLayer3));
                assert!(matches!(payload, StreamPayload::Compressed(_)));
            }
        }
    }
}
