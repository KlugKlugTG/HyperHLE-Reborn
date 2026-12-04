/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! `AudioConverter.h` — Audio format conversion.
//!
//! Implements real LPCM -> LPCM conversion: sample-rate conversion
//! (linear interpolation), channel count conversion (mono <-> stereo
//! up/downmix), bit depth conversion (8/16/24/32-bit) and integer
//! <-> floating point, in both little- and big-endian layouts.
//!
//! `AudioConverterFillComplexBuffer` uses a staging buffer in guest memory
//! when the source and destination formats differ (the game's input
//! callback fills source-format data, which is then converted into the
//! caller's output buffer). When the formats match, it stays a zero-copy
//! passthrough like before.

use crate::abi::{CallFromHost, GuestFunction};
use crate::audio::decode_ima4;
use crate::dyld::FunctionExports;
use crate::export_c_func;
use crate::frameworks::carbon_core::OSStatus;
use crate::frameworks::core_audio_types::{
    debug_fourcc, fourcc, kAudioFormatAppleIMA4, kAudioFormatFlagIsBigEndian,
    kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved, kAudioFormatLinearPCM,
    AudioStreamBasicDescription,
};
use crate::mem::{guest_size_of, ConstPtr, MutPtr, MutVoidPtr, SafeRead};
use crate::Environment;

const kAudioConverterErr_InvalidInputSize: OSStatus = -50;
const kAudioConverterErr_FormatNotSupported: OSStatus = fourcc(b"!cnv") as i32;

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct AudioBuffer {
    pub mNumberChannels: u32,
    pub mDataByteSize: u32,
    pub mData: MutVoidPtr,
}
unsafe impl SafeRead for AudioBuffer {}

#[repr(C, packed)]
pub struct AudioBufferList {
    pub mNumberBuffers: u32,
    pub mBuffers: [AudioBuffer; 1],
}
unsafe impl SafeRead for AudioBufferList {}

#[repr(C, packed)]
#[derive(Clone, Copy, Debug)]
pub struct AudioStreamPacketDescription {
    pub mStartOffset: i64,
    pub mVariableFramesInPacket: u32,
    pub mDataByteSize: u32,
}
unsafe impl SafeRead for AudioStreamPacketDescription {}

pub type AudioConverterComplexInputDataProc = GuestFunction;

#[repr(C, packed)]
struct OpaqueAudioConverter {
    source_format: AudioStreamBasicDescription,
    dest_format: AudioStreamBasicDescription,
    /// Stored `kAudioConverterSampleRateConverterQuality` value.
    src_quality: u32,
    /// Stored `kAudioConverterSampleRateConverterComplexity` value.
    src_complexity: u32,
}
unsafe impl SafeRead for OpaqueAudioConverter {}

type AudioConverterRef = MutPtr<OpaqueAudioConverter>;

/// `kAudioConverterSampleRateConverterQuality` ('srcq') and related constants
/// from Apple's `AudioConverter.h`.
const kAudioConverterSampleRateConverterQuality: u32 = fourcc(b"srcq");
const kAudioConverterSampleRateConverterComplexity: u32 = fourcc(b"srca");
const kAudioConverterCurrentInputStreamDescription: u32 = fourcc(b"acis");
const kAudioConverterCurrentOutputStreamDescription: u32 = fourcc(b"acos");
const kAudioConverterPropertyMaximumOutputPacketSize: u32 = fourcc(b"xops");
#[allow(dead_code)]
pub mod converter_quality {
    pub const MAX: u32 = 0x7F00_0000;
    pub const HIGH: u32 = 0x6000_0000;
    pub const MEDIUM: u32 = 0x4000_0000;
    pub const LOW: u32 = 0x3000_0000;
}

// ---------------------------------------------------------------------------
// PCM shape + real conversion core
// ---------------------------------------------------------------------------

/// The parts of an `AudioStreamBasicDescription` needed to interpret a
/// byte buffer of interleaved linear PCM data.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PcmShape {
    pub sample_rate: f64,
    pub channels: u32,
    pub bits: u32,
    pub is_float: bool,
    pub is_big_endian: bool,
    pub bytes_per_frame: u32,
}

/// Extract a [PcmShape] from an ASBD. Returns [None] for non-LPCM formats or
/// nonsensical ones.
pub fn pcm_shape_from_asbd(asbd: &AudioStreamBasicDescription) -> Option<PcmShape> {
    if asbd.format_id != kAudioFormatLinearPCM {
        return None;
    }
    let channels = asbd.channels_per_frame;
    let bits = asbd.bits_per_channel;
    if channels == 0 || channels > 8 || !matches!(bits, 8 | 16 | 24 | 32) {
        return None;
    }
    let bytes_per_channel = (bits / 8) as u32;
    let bytes_per_frame = if asbd.bytes_per_frame > 0 {
        asbd.bytes_per_frame
    } else {
        channels * bytes_per_channel
    };
    if bytes_per_frame < channels * bytes_per_channel {
        return None;
    }
    Some(PcmShape {
        sample_rate: asbd.sample_rate,
        channels,
        bits,
        is_float: (asbd.format_flags & kAudioFormatFlagIsFloat) != 0,
        is_big_endian: (asbd.format_flags & kAudioFormatFlagIsBigEndian) != 0,
        bytes_per_frame,
    })
}

/// Whether two shapes need no conversion at all.
pub fn pcm_shapes_equal(a: &PcmShape, b: &PcmShape) -> bool {
    a.sample_rate == b.sample_rate
        && a.channels == b.channels
        && a.bits == b.bits
        && a.is_float == b.is_float
        && a.is_big_endian == b.is_big_endian
        && a.bytes_per_frame == b.bytes_per_frame
}

fn read_f32_sample(data: &[u8], shape: &PcmShape, frame: usize, channel: usize) -> f32 {
    let bytes_per_channel = (shape.bits / 8) as usize;
    let offset = frame * shape.bytes_per_frame as usize + channel * bytes_per_channel;
    let bytes = &data[offset..offset + bytes_per_channel];
    let sample = if shape.is_big_endian {
        match shape.bits {
            8 => ((bytes[0] as i32) - 128) as f64 / 128.0,
            16 => i16::from_be_bytes(bytes.try_into().unwrap()) as f64 / 32768.0,
            24 => {
                let v = ((bytes[0] as i32) << 16)
                    | ((bytes[1] as i32) << 8)
                    | (bytes[2] as i32);
                let v = (v << 8) >> 8; // sign-extend 24 -> 32
                v as f64 / 8388608.0
            }
            32 => {
                if shape.is_float {
                    f32::from_be_bytes(bytes.try_into().unwrap()) as f64
                } else {
                    i32::from_be_bytes(bytes.try_into().unwrap()) as f64 / 2147483648.0
                }
            }
            _ => 0.0,
        }
    } else {
        match shape.bits {
            8 => ((bytes[0] as i32) - 128) as f64 / 128.0,
            16 => i16::from_le_bytes(bytes.try_into().unwrap()) as f64 / 32768.0,
            24 => {
                let v = ((bytes[0] as i32) << 16)
                    | ((bytes[1] as i32) << 8)
                    | (bytes[2] as i32);
                let v = (v << 8) >> 8; // sign-extend 24 -> 32
                v as f64 / 8388608.0
            }
            32 => {
                if shape.is_float {
                    f32::from_le_bytes(bytes.try_into().unwrap()) as f64
                } else {
                    i32::from_le_bytes(bytes.try_into().unwrap()) as f64 / 2147483648.0
                }
            }
            _ => 0.0,
        }
    };
    // 8-bit WAV PCM is unsigned, handled above; float samples can exceed
    // [-1, 1] slightly — clamp at the end of conversion instead of here so
    // intermediate math keeps headroom.
    sample as f32
}

fn write_f32_sample(out: &mut Vec<u8>, shape: &PcmShape, sample: f32) {
    let sample = sample.clamp(-1.0, 1.0);
    let bytes_per_channel = (shape.bits / 8) as usize;
    let mut buf = [0u8; 4];
    match shape.bits {
        8 => {
            buf[0] = ((sample * 127.0) as i32 + 128).clamp(0, 255) as u8;
        }
        16 => {
            let v = (sample * 32767.0) as i16;
            if shape.is_big_endian {
                buf[..2].copy_from_slice(&v.to_be_bytes());
            } else {
                buf[..2].copy_from_slice(&v.to_le_bytes());
            }
        }
        24 => {
            let v = (sample * 8388607.0) as i32;
            if shape.is_big_endian {
                buf[..3].copy_from_slice(&[(v >> 16) as u8, (v >> 8) as u8, v as u8]);
            } else {
                buf[..3].copy_from_slice(&[v as u8, (v >> 8) as u8, (v >> 16) as u8]);
            }
        }
        32 => {
            if shape.is_float {
                let v = sample;
                if shape.is_big_endian {
                    buf.copy_from_slice(&v.to_be_bytes());
                } else {
                    buf.copy_from_slice(&v.to_le_bytes());
                }
            } else {
                let v = (sample * 2147483647.0) as i32;
                if shape.is_big_endian {
                    buf.copy_from_slice(&v.to_be_bytes());
                } else {
                    buf.copy_from_slice(&v.to_le_bytes());
                }
            }
        }
        _ => {}
    }
    out.extend_from_slice(&buf[..bytes_per_channel]);
}

/// Convert interleaved PCM bytes from one shape to another. Handles sample
/// rate (linear interpolation), channel count (up/downmix) and sample
/// encoding (bit depth / float / endian) conversion.
pub fn convert_pcm(src: &[u8], src_shape: &PcmShape, dst_shape: &PcmShape) -> Vec<u8> {
    let src_bytes_per_frame = src_shape.bytes_per_frame as usize;
    let src_frames = if src_bytes_per_frame > 0 {
        src.len() / src_bytes_per_frame
    } else {
        return Vec::new();
    };

    // 1. Decode to interleaved f32.
    let mut samples: Vec<f32> = Vec::with_capacity(src_frames * src_shape.channels as usize);
    for frame in 0..src_frames {
        for ch in 0..src_shape.channels as usize {
            samples.push(read_f32_sample(src, src_shape, frame, ch));
        }
    }

    // 2. Sample-rate conversion (linear interpolation).
    let src_rate = src_shape.sample_rate.max(1.0);
    let dst_rate = dst_shape.sample_rate.max(1.0);
    let resampled: Vec<f32> = if (src_rate - dst_rate).abs() < f64::EPSILON {
        samples
    } else {
        let dst_frames = ((src_frames as f64) * dst_rate / src_rate).round() as usize;
        let mut out = Vec::with_capacity(dst_frames * src_shape.channels as usize);
        for i in 0..dst_frames {
            let pos = (i as f64) * src_rate / dst_rate;
            let idx = pos.floor() as usize;
            let frac = (pos - idx as f64) as f32;
            let idx1 = idx.min(src_frames.saturating_sub(1));
            let idx2 = (idx + 1).min(src_frames.saturating_sub(1));
            for ch in 0..src_shape.channels as usize {
                let a = samples[idx1 * src_shape.channels as usize + ch];
                let b = samples[idx2 * src_shape.channels as usize + ch];
                out.push(a + (b - a) * frac);
            }
        }
        out
    };
    let frames = resampled.len() / src_shape.channels as usize;

    // 3. Channel conversion.
    let src_ch = src_shape.channels as usize;
    let dst_ch = dst_shape.channels as usize;
    let mixed: Vec<f32> = if src_ch == dst_ch {
        resampled
    } else {
        let mut out = Vec::with_capacity(frames * dst_ch);
        for frame in 0..frames {
            let frame_samples = &resampled[frame * src_ch..(frame + 1) * src_ch];
            match (src_ch, dst_ch) {
                (1, _) => {
                    // Mono -> N: duplicate.
                    for _ in 0..dst_ch {
                        out.push(frame_samples[0]);
                    }
                }
                (_, 1) => {
                    // N -> Mono: average.
                    let sum: f32 = frame_samples.iter().sum();
                    out.push(sum / src_ch as f32);
                }
                _ => {
                    // General N -> M: average when narrowing, duplicate the
                    // last available channel when widening (keeps stereo
                    // width for 5.1 -> stereo-style cases reasonable).
                    for c in 0..dst_ch {
                        if c < src_ch {
                            out.push(frame_samples[c]);
                        } else {
                            out.push(frame_samples[src_ch - 1]);
                        }
                    }
                }
            }
        }
        out
    };

    // 4. Encode to destination sample format.
    let mut out = Vec::with_capacity(frames * dst_shape.bytes_per_frame as usize);
    for frame in 0..frames {
        for ch in 0..dst_ch {
            write_f32_sample(&mut out, dst_shape, mixed[frame * dst_ch + ch]);
        }
    }
    out
}

/// Decode Apple IMA 4:1 ADPCM bytes into 16-bit LE interleaved PCM + shape.
fn decode_ima4_to_pcm(src: &[u8], source_format: &AudioStreamBasicDescription) -> Option<(Vec<u8>, PcmShape)> {
    if source_format.format_id != kAudioFormatAppleIMA4 {
        return None;
    }
    let ch = source_format.channels_per_frame;
    if ch != 1 && ch != 2 {
        return None;
    }
    let pkt_bytes = 34 * ch as usize;
    let valid_len = (src.len() / pkt_bytes) * pkt_bytes;
    let mut pcm = Vec::with_capacity((valid_len / 34) * 64 * 2);
    if ch == 1 {
        for sub in src[..valid_len].chunks_exact(34) {
            let decoded = decode_ima4(sub.try_into().unwrap());
            for s in decoded {
                pcm.extend_from_slice(&s.to_le_bytes());
            }
        }
    } else {
        for pair in src[..valid_len].chunks_exact(68) {
            let left = decode_ima4(pair[..34].try_into().unwrap());
            let right = decode_ima4(pair[34..].try_into().unwrap());
            for (l, r) in left.iter().zip(right.iter()) {
                pcm.extend_from_slice(&l.to_le_bytes());
                pcm.extend_from_slice(&r.to_le_bytes());
            }
        }
    }
    let shape = PcmShape {
        sample_rate: source_format.sample_rate.max(1.0),
        channels: ch,
        bits: 16,
        is_float: false,
        is_big_endian: false,
        bytes_per_frame: ch * 2,
    };
    Some((pcm, shape))
}

// ---------------------------------------------------------------------------
// Host-side property access
// ---------------------------------------------------------------------------

fn AudioConverterNew(
    env: &mut Environment,
    in_source_format: ConstPtr<AudioStreamBasicDescription>,
    in_destination_format: ConstPtr<AudioStreamBasicDescription>,
    out_audio_converter: MutPtr<AudioConverterRef>,
) -> OSStatus {
    let source_format = env.mem.read(in_source_format);
    let dest_format = env.mem.read(in_destination_format);

    log_dbg!(
        "AudioConverterNew: {} -> {}",
        debug_fourcc(source_format.format_id),
        debug_fourcc(dest_format.format_id)
    );
    let src_supported = pcm_shape_from_asbd(&source_format).is_some()
        || (source_format.format_id == kAudioFormatAppleIMA4
            && matches!(source_format.channels_per_frame, 1 | 2));
    let dst_supported = pcm_shape_from_asbd(&dest_format).is_some();
    if (!src_supported || !dst_supported) && source_format != dest_format {
        let src_sr = source_format.sample_rate;
        let src_ch = source_format.channels_per_frame;
        let dst_sr = dest_format.sample_rate;
        let dst_ch = dest_format.channels_per_frame;
        log!(
            "Warning: AudioConverterNew created with unsupported conversion \
             {} ({}Hz, {}ch) -> {} ({}Hz, {}ch)",
            debug_fourcc(source_format.format_id),
            src_sr,
            src_ch,
            debug_fourcc(dest_format.format_id),
            dst_sr,
            dst_ch,
        );
    }

    let converter_data = OpaqueAudioConverter {
        source_format,
        dest_format,
        // Apple's default quality is medium.
        src_quality: converter_quality::MEDIUM,
        src_complexity: 0,
    };

    let converter: AudioConverterRef = env.mem.alloc_and_write(converter_data);
    env.mem.write(out_audio_converter, converter);

    0 // noErr
}

fn AudioConverterDispose(env: &mut Environment, in_audio_converter: AudioConverterRef) -> OSStatus {
    if in_audio_converter.is_null() {
        return kAudioConverterErr_InvalidInputSize;
    }
    env.mem.free(in_audio_converter.cast());
    0
}

fn AudioConverterReset(_env: &mut Environment, _in_audio_converter: AudioConverterRef) -> OSStatus {
    0
}

fn AudioConverterGetProperty(
    env: &mut Environment,
    in_audio_converter: AudioConverterRef,
    in_property_id: u32,
    io_data_size: MutPtr<u32>,
    out_property_data: MutPtr<u8>,
) -> OSStatus {
    if in_audio_converter.is_null() {
        return kAudioConverterErr_InvalidInputSize;
    }
    let converter: OpaqueAudioConverter = env.mem.read(in_audio_converter);
    let src_fmt = converter.source_format;
    let dst_fmt = converter.dest_format;
    match in_property_id {
        kAudioConverterSampleRateConverterQuality => {
            let size = env.mem.read(io_data_size);
            if size < 4 {
                return kAudioConverterErr_InvalidInputSize;
            }
            env.mem.write(io_data_size, 4u32);
            env.mem.write(out_property_data.cast(), converter.src_quality);
            0
        }
        kAudioConverterSampleRateConverterComplexity => {
            let size = env.mem.read(io_data_size);
            if size < 4 {
                return kAudioConverterErr_InvalidInputSize;
            }
            env.mem.write(io_data_size, 4u32);
            env.mem.write(out_property_data.cast(), converter.src_complexity);
            0
        }
        kAudioConverterCurrentInputStreamDescription => {
            let needed = guest_size_of::<AudioStreamBasicDescription>();
            let size = env.mem.read(io_data_size);
            if size < needed || out_property_data.is_null() {
                return kAudioConverterErr_InvalidInputSize;
            }
            env.mem.write(io_data_size, needed);
            env.mem.write(out_property_data.cast(), src_fmt);
            0
        }
        kAudioConverterCurrentOutputStreamDescription => {
            let needed = guest_size_of::<AudioStreamBasicDescription>();
            let size = env.mem.read(io_data_size);
            if size < needed || out_property_data.is_null() {
                return kAudioConverterErr_InvalidInputSize;
            }
            env.mem.write(io_data_size, needed);
            env.mem.write(out_property_data.cast(), dst_fmt);
            0
        }
        kAudioConverterPropertyMaximumOutputPacketSize => {
            let size = env.mem.read(io_data_size);
            if size < 4 || out_property_data.is_null() {
                return kAudioConverterErr_InvalidInputSize;
            }
            let max_pkt = dst_fmt
                .bytes_per_packet
                .max(dst_fmt.bytes_per_frame)
                .max(4);
            env.mem.write(io_data_size, 4u32);
            env.mem.write(out_property_data.cast(), max_pkt);
            0
        }
        _ => {
            log_once!(
                "Warning: AudioConverterGetProperty({:?}, {}) unimplemented",
                in_audio_converter,
                debug_fourcc(in_property_id),
            );
            -1 // Unimplemented
        }
    }
}

fn AudioConverterSetProperty(
    env: &mut Environment,
    in_audio_converter: AudioConverterRef,
    in_property_id: u32,
    in_data_size: u32,
    in_property_data: ConstPtr<u8>,
) -> OSStatus {
    if in_audio_converter.is_null() {
        return kAudioConverterErr_InvalidInputSize;
    }
    let mut converter: OpaqueAudioConverter = env.mem.read(in_audio_converter);
    match in_property_id {
        kAudioConverterSampleRateConverterQuality => {
            if in_data_size < 4 {
                return kAudioConverterErr_InvalidInputSize;
            }
            converter.src_quality = env.mem.read(in_property_data.cast());
            env.mem.write(in_audio_converter, converter);
            0
        }
        kAudioConverterSampleRateConverterComplexity => {
            if in_data_size < 4 {
                return kAudioConverterErr_InvalidInputSize;
            }
            converter.src_complexity = env.mem.read(in_property_data.cast());
            env.mem.write(in_audio_converter, converter);
            0
        }
        _ => {
            log_once!(
                "Warning: AudioConverterSetProperty({:?}, {}, size={}) unimplemented",
                in_audio_converter,
                debug_fourcc(in_property_id),
                in_data_size,
            );
            0
        }
    }
}

// ---------------------------------------------------------------------------
// Conversion entry points
// ---------------------------------------------------------------------------

/// Simple one-shot conversion between two flat buffers
/// (`AudioConverterConvertBuffer`).
fn AudioConverterConvertBuffer(
    env: &mut Environment,
    in_audio_converter: AudioConverterRef,
    input_data_size: u32,
    input_data: ConstPtr<u8>,
    io_output_data_size: MutPtr<u32>,
    output_data: MutVoidPtr,
) -> OSStatus {
    if in_audio_converter.is_null() {
        return kAudioConverterErr_InvalidInputSize;
    }
    let converter: OpaqueAudioConverter = env.mem.read(in_audio_converter);
    let src_fmt = converter.source_format;
    let dst_fmt = converter.dest_format;
    let Some(dst_shape) = pcm_shape_from_asbd(&dst_fmt) else {
        log_once!(
            "AudioConverterConvertBuffer: unsupported destination format {:#?}",
            dst_fmt
        );
        return kAudioConverterErr_FormatNotSupported;
    };

    let raw_src = env
        .mem
        .bytes_at(input_data.cast(), input_data_size)
        .to_vec();
    let converted = if let Some(src_shape) = pcm_shape_from_asbd(&src_fmt) {
        convert_pcm(&raw_src, &src_shape, &dst_shape)
    } else if let Some((ima_pcm, ima_shape)) = decode_ima4_to_pcm(&raw_src, &src_fmt) {
        convert_pcm(&ima_pcm, &ima_shape, &dst_shape)
    } else {
        log_once!(
            "AudioConverterConvertBuffer: unsupported source format {:#?}",
            src_fmt
        );
        return kAudioConverterErr_FormatNotSupported;
    };

    let out_capacity = env.mem.read(io_output_data_size) as usize;
    let out_bytes = converted.len().min(out_capacity);
    let out_slice = env.mem.bytes_at_mut(output_data.cast(), out_bytes as u32);
    out_slice.copy_from_slice(&converted[..out_bytes]);
    env.mem.write(io_output_data_size, out_bytes as u32);
    if converted.len() > out_capacity {
        log!(
            "AudioConverterConvertBuffer: output buffer too small ({} > {}); truncated.",
            converted.len(),
            out_capacity
        );
        return kAudioConverterErr_InvalidInputSize;
    }
    0
}

/// `AudioConverterConvertComplexBuffer` — the simple (non-callback)
/// conversion API: converts `in_number_frames` from `in_input_data` into
/// `out_output_data` in one shot.
fn AudioConverterConvertComplexBuffer(
    env: &mut Environment,
    in_audio_converter: AudioConverterRef,
    in_number_frames: u32,
    in_input_data: ConstPtr<AudioBufferList>,
    out_output_data: MutPtr<AudioBufferList>,
) -> OSStatus {
    if in_audio_converter.is_null() {
        return kAudioConverterErr_InvalidInputSize;
    }
    let converter: OpaqueAudioConverter = env.mem.read(in_audio_converter);
    let src_fmt = converter.source_format;
    let dst_fmt = converter.dest_format;
    let Some(dst_shape) = pcm_shape_from_asbd(&dst_fmt) else {
        log_once!(
            "AudioConverterConvertComplexBuffer: unsupported destination format {:#?}",
            dst_fmt
        );
        return kAudioConverterErr_FormatNotSupported;
    };

    let in_abl: AudioBufferList = env.mem.read(in_input_data);
    let in_buf = in_abl.mBuffers[0];
    let converted = if let Some(src_shape) = pcm_shape_from_asbd(&src_fmt) {
        let src_bytes = (in_number_frames as usize) * src_shape.bytes_per_frame as usize;
        let src_bytes = src_bytes.min(in_buf.mDataByteSize as usize);
        let src = env
            .mem
            .bytes_at(in_buf.mData.cast(), src_bytes as u32)
            .to_vec();
        convert_pcm(&src, &src_shape, &dst_shape)
    } else if src_fmt.format_id == kAudioFormatAppleIMA4 {
        let src = env
            .mem
            .bytes_at(in_buf.mData.cast(), in_buf.mDataByteSize)
            .to_vec();
        let Some((ima_pcm, ima_shape)) = decode_ima4_to_pcm(&src, &src_fmt) else {
            return kAudioConverterErr_FormatNotSupported;
        };
        let max_bytes = (in_number_frames as usize) * ima_shape.bytes_per_frame as usize;
        let used = ima_pcm.len().min(max_bytes);
        convert_pcm(&ima_pcm[..used], &ima_shape, &dst_shape)
    } else {
        log_once!(
            "AudioConverterConvertComplexBuffer: unsupported source format {:#?}",
            src_fmt
        );
        return kAudioConverterErr_FormatNotSupported;
    };

    let mut out_abl: AudioBufferList = env.mem.read(out_output_data);
    let out_capacity = out_abl.mBuffers[0].mDataByteSize as usize;
    let out_bytes = converted.len().min(out_capacity);
    let out_slice = env
        .mem
        .bytes_at_mut(out_abl.mBuffers[0].mData.cast(), out_bytes as u32);
    out_slice.copy_from_slice(&converted[..out_bytes]);
    out_abl.mBuffers[0].mDataByteSize = out_bytes as u32;
    env.mem.write(out_output_data, out_abl);
    0
}

/// Complex buffer conversion with a game-provided input callback.
///
/// When the source and destination shapes match this stays a zero-copy
/// passthrough: the callback fills the caller's output buffer directly.
/// When they differ, the callback fills a staging buffer in source format
/// and the data is converted into the caller's output buffer.
fn AudioConverterFillComplexBuffer(
    env: &mut Environment,
    in_audio_converter: AudioConverterRef,
    in_input_data_proc: AudioConverterComplexInputDataProc,
    in_input_data_proc_user_data: MutVoidPtr,
    io_output_data_packet_size: MutPtr<u32>,
    out_output_data: MutPtr<AudioBufferList>,
    out_packet_description: MutPtr<MutPtr<AudioStreamPacketDescription>>,
) -> OSStatus {
    if in_audio_converter.is_null() {
        return kAudioConverterErr_InvalidInputSize;
    }

    let converter: OpaqueAudioConverter = env.mem.read(in_audio_converter);
    let src_fmt = converter.source_format;
    let dst_fmt = converter.dest_format;
    let src_shape = pcm_shape_from_asbd(&src_fmt);
    let dst_shape = pcm_shape_from_asbd(&dst_fmt);

    // Fast path: identical formats -> the game can write straight into the
    // output buffer (previous passthrough behaviour).
    let same_interleaving = (src_fmt.format_flags & kAudioFormatFlagIsNonInterleaved)
        == (dst_fmt.format_flags & kAudioFormatFlagIsNonInterleaved);
    let passthrough = match (&src_shape, &dst_shape) {
        (Some(s), Some(d)) => pcm_shapes_equal(s, d) && same_interleaving,
        (None, None) => src_fmt == dst_fmt,
        _ => false,
    };
    if passthrough {
        return in_input_data_proc.call_from_host(
            env,
            (
                in_audio_converter,
                io_output_data_packet_size,
                out_output_data,
                out_packet_description,
                in_input_data_proc_user_data,
            ),
        );
    }

    let Some(dst_shape) = dst_shape else {
        log_once!(
            "AudioConverterFillComplexBuffer: unsupported conversion {} -> {}; \
             returning kAudioConverterErr_FormatNotSupported",
            debug_fourcc(src_fmt.format_id),
            debug_fourcc(dst_fmt.format_id)
        );
        return kAudioConverterErr_FormatNotSupported;
    };

    let out_abl: AudioBufferList = env.mem.read(out_output_data);
    let out_capacity = out_abl.mBuffers[0].mDataByteSize as usize;
    let dst_frames_capacity = out_capacity / dst_shape.bytes_per_frame as usize;

    // Apple IMA4 -> LPCM conversion via staging buffer.
    if src_fmt.format_id == kAudioFormatAppleIMA4 {
        let ch = src_fmt.channels_per_frame;
        if ch != 1 && ch != 2 {
            log_once!(
                "AudioConverterFillComplexBuffer: unsupported IMA4 channel count {}",
                ch
            );
            return kAudioConverterErr_FormatNotSupported;
        }
        let src_rate = src_fmt.sample_rate.max(1.0);
        let src_frames_max =
            ((dst_frames_capacity as f64) * src_rate / dst_shape.sample_rate.max(1.0)).ceil()
                as usize;
        let src_packets_max = src_frames_max.div_ceil(64).max(1);
        let pkt_bytes = 34 * ch as usize;
        let staging_size = (src_packets_max * pkt_bytes) as u32;

        let staging_data: MutVoidPtr = env.mem.alloc(staging_size);
        if staging_data.is_null() {
            return kAudioConverterErr_InvalidInputSize;
        }
        let staging_abl_ptr: MutPtr<AudioBufferList> =
            env.mem.alloc(guest_size_of::<AudioBufferList>()).cast();
        if staging_abl_ptr.is_null() {
            env.mem.free(staging_data);
            return kAudioConverterErr_InvalidInputSize;
        }
        env.mem.write(
            staging_abl_ptr,
            AudioBufferList {
                mNumberBuffers: 1,
                mBuffers: [AudioBuffer {
                    mNumberChannels: ch,
                    mDataByteSize: staging_size,
                    mData: staging_data,
                }],
            },
        );
        let packets_ptr: MutPtr<u32> = env.mem.alloc_and_write(src_packets_max as u32);
        let callback_status: OSStatus = in_input_data_proc.call_from_host(
            env,
            (
                in_audio_converter,
                packets_ptr,
                staging_abl_ptr,
                MutPtr::<MutPtr<AudioStreamPacketDescription>>::null(),
                in_input_data_proc_user_data,
            ),
        );
        if callback_status == 0 {
            let packets = (env.mem.read(packets_ptr) as usize).min(src_packets_max);
            let src_bytes = packets * pkt_bytes;
            let raw = env
                .mem
                .bytes_at(staging_data.cast(), src_bytes as u32)
                .to_vec();
            if let Some((ima_pcm, ima_shape)) = decode_ima4_to_pcm(&raw, &src_fmt) {
                let converted = convert_pcm(&ima_pcm, &ima_shape, &dst_shape);
                let frame_bytes = dst_shape.bytes_per_frame as usize;
                let max_aligned = (out_capacity / frame_bytes) * frame_bytes;
                let out_bytes = converted.len().min(max_aligned);
                let out_slice = env
                    .mem
                    .bytes_at_mut(out_abl.mBuffers[0].mData.cast(), out_bytes as u32);
                out_slice.copy_from_slice(&converted[..out_bytes]);
                env.mem
                    .write(io_output_data_packet_size, (out_bytes / frame_bytes) as u32);
                let mut updated = out_abl;
                updated.mBuffers[0].mDataByteSize = out_bytes as u32;
                env.mem.write(out_output_data, updated);
            }
        }
        env.mem.free(packets_ptr.cast());
        env.mem.free(staging_abl_ptr.cast());
        env.mem.free(staging_data);
        return callback_status;
    }

    let Some(src_shape) = src_shape else {
        log_once!(
            "AudioConverterFillComplexBuffer: unsupported conversion {} -> {}; \
             returning kAudioConverterErr_FormatNotSupported",
            debug_fourcc(src_fmt.format_id),
            debug_fourcc(dst_fmt.format_id)
        );
        return kAudioConverterErr_FormatNotSupported;
    };

    // Determine how many source frames we can ask for, based on the output
    // buffer capacity in destination frames.
    let src_frames_max = ((dst_frames_capacity as f64) * src_shape.sample_rate
        / dst_shape.sample_rate)
        .ceil() as usize;
    let src_frames_max = src_frames_max.max(1);
    let staging_size = (src_frames_max * src_shape.bytes_per_frame as usize) as u32;

    // Staging buffer + ABL in guest memory, freed before returning.
    let staging_data: MutVoidPtr = env.mem.alloc(staging_size);
    if staging_data.is_null() {
        return kAudioConverterErr_InvalidInputSize;
    }
    let staging_abl_ptr: MutPtr<AudioBufferList> =
        env.mem.alloc(guest_size_of::<AudioBufferList>()).cast();
    if staging_abl_ptr.is_null() {
        env.mem.free(staging_data);
        return kAudioConverterErr_InvalidInputSize;
    }
    let staging_abl = AudioBufferList {
        mNumberBuffers: 1,
        mBuffers: [AudioBuffer {
            mNumberChannels: src_shape.channels,
            mDataByteSize: staging_size,
            mData: staging_data,
        }],
    };
    env.mem.write(staging_abl_ptr, staging_abl);

    let mut packets = src_frames_max as u32;
    let packets_ptr: MutPtr<u32> = env.mem.alloc_and_write(packets);
    let callback_status: OSStatus = in_input_data_proc.call_from_host(
        env,
        (
            in_audio_converter,
            packets_ptr,
            staging_abl_ptr,
            MutPtr::<MutPtr<AudioStreamPacketDescription>>::null(),
            in_input_data_proc_user_data,
        ),
    );

    if callback_status == 0 {
        packets = env.mem.read(packets_ptr);
        let src_frames = (packets as usize).min(src_frames_max);
        let src_bytes = src_frames * src_shape.bytes_per_frame as usize;
        let src = env
            .mem
            .bytes_at(staging_data.cast(), src_bytes as u32)
            .to_vec();
        let converted = convert_pcm(&src, &src_shape, &dst_shape);
        let out_bytes = converted.len().min(out_capacity);
        let out_slice = env
            .mem
            .bytes_at_mut(out_abl.mBuffers[0].mData.cast(), out_bytes as u32);
        out_slice.copy_from_slice(&converted[..out_bytes]);
        let produced_frames = out_bytes / dst_shape.bytes_per_frame as usize;
        env.mem.write(io_output_data_packet_size, produced_frames as u32);
        let mut updated = out_abl;
        updated.mBuffers[0].mDataByteSize = out_bytes as u32;
        env.mem.write(out_output_data, updated);
    }

    env.mem.free(packets_ptr.cast());
    env.mem.free(staging_abl_ptr.cast());
    env.mem.free(staging_data);

    callback_status
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(AudioConverterNew(_, _, _)),
    export_c_func!(AudioConverterDispose(_)),
    export_c_func!(AudioConverterReset(_)),
    export_c_func!(AudioConverterGetProperty(_, _, _, _)),
    export_c_func!(AudioConverterSetProperty(_, _, _, _)),
    export_c_func!(AudioConverterConvertBuffer(_, _, _, _, _)),
    export_c_func!(AudioConverterConvertComplexBuffer(_, _, _, _)),
    export_c_func!(AudioConverterFillComplexBuffer(_, _, _, _, _, _)),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_ima4_packet_to_pcm_shape() {
        let asbd = AudioStreamBasicDescription {
            sample_rate: 22050.0,
            format_id: kAudioFormatAppleIMA4,
            format_flags: 0,
            bytes_per_packet: 34,
            frames_per_packet: 64,
            bytes_per_frame: 0,
            channels_per_frame: 1,
            bits_per_channel: 0,
            _reserved: 0,
        };
        let packet = [0u8; 34];
        let (pcm, shape) = decode_ima4_to_pcm(&packet, &asbd).unwrap();
        assert_eq!(pcm.len(), 64 * 2);
        assert_eq!(shape.sample_rate, 22050.0);
        assert_eq!(shape.channels, 1);
        assert_eq!(shape.bits, 16);
    }
}
