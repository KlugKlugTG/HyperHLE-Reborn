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
use crate::audio::symphonia_formats::FrameDecoder;
use crate::audio::{decode_ima4, parse_mp3_frame_header};
use crate::dyld::FunctionExports;
use crate::export_c_func;
use crate::frameworks::carbon_core::OSStatus;
use crate::frameworks::core_audio_types::{
    debug_fourcc, fourcc, kAudioFormatAppleIMA4, kAudioFormatFlagIsBigEndian,
    kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved, kAudioFormatLinearPCM,
    kAudioFormatMPEG4AAC, kAudioFormatMPEGLayer3, AudioStreamBasicDescription,
};
use crate::mem::{guest_size_of, ConstPtr, GuestUSize, MutPtr, MutVoidPtr, SafeRead};
use crate::Environment;
use std::collections::HashMap;

const kAudioConverterErr_InvalidInputSize: OSStatus = -50;
// https://github.com/phracker/MacOSX-SDKs/blob/master/MacOSX10.8.sdk/System/Library/Frameworks/AudioToolbox.framework/Versions/A/Headers/AudioConverter.h
const kAudioConverterErr_FormatNotSupported: OSStatus = fourcc(b"fmt?") as i32;
const kAudioConverterErr_PropertyNotSupported: OSStatus = fourcc(b"prop") as i32;
const kAudioConverterErr_BadPropertySizeError: OSStatus = fourcc(b"!siz") as i32;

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

#[derive(Default)]
struct ConverterHostState {
    frame_decoder: Option<FrameDecoder>,
    pending_dst: Vec<u8>,
}

#[derive(Default)]
pub struct State {
    converters: HashMap<AudioConverterRef, ConverterHostState>,
}
impl State {
    fn get(framework_state: &mut crate::frameworks::State) -> &mut Self {
        &mut framework_state.audio_toolbox.audio_converter
    }
}

/// `kAudioConverterSampleRateConverterQuality` ('srcq') and related constants
/// from Apple's `AudioConverter.h`.
const kAudioConverterSampleRateConverterQuality: u32 = fourcc(b"srcq");
const kAudioConverterSampleRateConverterComplexity: u32 = fourcc(b"srca");
const kAudioConverterCurrentInputStreamDescription: u32 = fourcc(b"acid");
const kAudioConverterCurrentOutputStreamDescription: u32 = fourcc(b"acod");
const kAudioConverterPropertyMinimumInputBufferSize: u32 = fourcc(b"mibs");
const kAudioConverterPropertyMinimumOutputBufferSize: u32 = fourcc(b"mobs");
const kAudioConverterPropertyMaximumInputPacketSize: u32 = fourcc(b"xips");
const kAudioConverterPropertyMaximumOutputPacketSize: u32 = fourcc(b"xops");
const kAudioConverterPropertyCalculateInputBufferSize: u32 = fourcc(b"cibs");
const kAudioConverterPropertyCalculateOutputBufferSize: u32 = fourcc(b"cobs");
const kAudioConverterPrimeMethod: u32 = fourcc(b"prmm");
const kAudioConverterPrimeInfo: u32 = fourcc(b"prim");
const kConverterPrimeMethod_Normal: u32 = 1;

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
    let bytes_per_channel = bits / 8;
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
    let Some(src_frames) = src.len().checked_div(src_bytes_per_frame) else {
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

/// Core Audio's non-interleaved ASBD describes one channel per buffer.
/// Internally convert via tightly packed interleaved samples.
#[derive(Clone, Copy)]
pub(super) struct PcmLayout {
    pub(super) shape: PcmShape,
    planar: bool,
    inferred_planar: bool,
    stride: u32,
    fraction_bits: u32,
}

impl PcmLayout {
    pub(super) fn from_asbd(asbd: &AudioStreamBasicDescription) -> Option<Self> {
        let explicit_planar = asbd.format_flags & kAudioFormatFlagIsNonInterleaved != 0;
        let mut packed = *asbd;
        let channels = packed.channels_per_frame;
        let bits = packed.bits_per_channel;
        if !matches!(bits, 8 | 16 | 24 | 32) || !(1..=8).contains(&channels) {
            return None;
        }
        let rate = packed.sample_rate;
        if !rate.is_finite() || !(1.0..=384000.0).contains(&rate) {
            return None;
        }
        // Some legacy clients (including PvZ) omit IsNonInterleaved while
        // specifying one sample per frame/packet for a multi-channel stream.
        // Infer planes from the stride; validate the real ABL at each call.
        let inferred_planar = !explicit_planar && channels > 1
            && packed.bytes_per_frame == bits / 8
            && packed.bytes_per_packet == bits / 8;
        let planar = explicit_planar || inferred_planar;
        let minimum = bits / 8 * if planar { 1 } else { channels };
        let stride = if packed.bytes_per_frame == 0 { minimum } else { packed.bytes_per_frame };
        if stride != minimum || packed.frames_per_packet > 1 {
            return None;
        }
        let fraction_bits = (packed.format_flags >> 7) & 0x3f;
        if fraction_bits != 0 && (bits != 32 || fraction_bits >= 32
            || packed.format_flags & kAudioFormatFlagIsFloat != 0) {
            return None;
        }
        packed.bytes_per_frame = bits / 8 * channels;
        packed.format_flags &= !kAudioFormatFlagIsNonInterleaved;
        if fraction_bits != 0 {
            // Fixed-point AudioUnitSampleType (e.g. signed 8.24 on iOS).
            packed.format_flags |= kAudioFormatFlagIsFloat;
        }
        let shape = pcm_shape_from_asbd(&packed)?;
        Some(Self { shape, planar, inferred_planar, stride, fraction_bits })
    }

    fn for_buffer_count(mut self, count: u32) -> Option<Self> {
        if self.inferred_planar && count == 1 {
            // A single interleaved buffer is also used by legacy clients.
            // Use the full frame stride so no partial frames are written.
            self.planar = false;
            self.stride = self.shape.bytes_per_frame;
        }
        (count == self.buffers()).then_some(self)
    }

    fn flat_shape(self) -> Option<PcmShape> {
        if self.fraction_bits != 0 || (self.planar && !self.inferred_planar && self.shape.channels > 1) {
            return None;
        }
        Some(self.shape)
    }

    fn buffers(self) -> u32 {
        if self.planar { self.shape.channels } else { 1 }
    }

    fn channels_per_buffer(self) -> u32 {
        if self.planar { 1 } else { self.shape.channels }
    }
}

fn abl_buffer<const MUT: bool>(
    env: &Environment,
    abl: crate::mem::Ptr<AudioBufferList, MUT>,
    index: u32,
) -> AudioBuffer {
    env.mem.read((abl.cast::<u8>() + 4 + index * guest_size_of::<AudioBuffer>()).cast())
}

pub(super) fn abl_frames<const MUT: bool>(
    env: &Environment,
    abl: crate::mem::Ptr<AudioBufferList, MUT>,
    layout: PcmLayout,
) -> Option<u32> {
    if abl.is_null() { return None; }
    let layout = layout.for_buffer_count(env.mem.read(abl.cast::<u32>()))?;
    let mut frames = u32::MAX;
    for index in 0..layout.buffers() {
        let buffer = abl_buffer(env, abl, index);
        if buffer.mNumberChannels != layout.channels_per_buffer()
            || (buffer.mDataByteSize != 0 && buffer.mData.is_null()) {
            return None;
        }
        frames = frames.min(buffer.mDataByteSize / layout.stride);
    }
    Some(frames)
}

pub(super) fn read_pcm_abl(
    env: &Environment,
    abl: ConstPtr<AudioBufferList>,
    layout: PcmLayout,
    frames: u32,
) -> Option<Vec<u8>> {
    let frames = frames.min(abl_frames(env, abl, layout)?);
    let layout = layout.for_buffer_count(env.mem.read(abl.cast::<u32>()))?;
    let bytes = frames.checked_mul(layout.shape.bytes_per_frame)?;
    let mut pcm = vec![0; bytes as usize];
    let sample_bytes = (layout.shape.bits / 8) as usize;
    for index in 0..layout.buffers() {
        let buffer = abl_buffer(env, abl, index);
        if frames == 0 { break; }
        let data = env.mem.bytes_at(buffer.mData.cast(), frames * layout.stride);
        if !layout.planar {
            pcm.copy_from_slice(data);
        } else {
            for (frame, sample) in data.chunks_exact(sample_bytes).enumerate() {
                let offset = frame * layout.shape.bytes_per_frame as usize + index as usize * sample_bytes;
                pcm[offset..offset + sample_bytes].copy_from_slice(sample);
            }
        }
    }
    if layout.fraction_bits != 0 {
        let scale = (1u64 << layout.fraction_bits) as f32;
        for bytes in pcm.chunks_exact_mut(4) {
            let raw = if layout.shape.is_big_endian {
                i32::from_be_bytes(bytes.try_into().unwrap())
            } else {
                i32::from_le_bytes(bytes.try_into().unwrap())
            };
            let sample = raw as f32 / scale;
            bytes.copy_from_slice(&if layout.shape.is_big_endian {
                sample.to_be_bytes()
            } else {
                sample.to_le_bytes()
            });
        }
    }
    Some(pcm)
}

/// Writes only complete frames, and updates every plane's byte count.
pub(super) fn write_pcm_abl(
    env: &mut Environment,
    abl: MutPtr<AudioBufferList>,
    layout: PcmLayout,
    pcm: &[u8],
) -> Option<u32> {
    let frames = (pcm.len() / layout.shape.bytes_per_frame as usize)
        .min(abl_frames(env, abl, layout)? as usize) as u32;
    let layout = layout.for_buffer_count(env.mem.read(abl.cast::<u32>()))?;
    let sample_bytes = (layout.shape.bits / 8) as usize;
    let size = frames * layout.stride;
    for index in 0..layout.buffers() {
        let mut buffer = abl_buffer(env, abl, index);
        if size != 0 {
            let data = env.mem.bytes_at_mut(buffer.mData.cast(), size);
            if !layout.planar {
                data.copy_from_slice(&pcm[..size as usize]);
            } else {
                for (frame, sample) in data.chunks_exact_mut(sample_bytes).enumerate() {
                    let offset = frame * layout.shape.bytes_per_frame as usize + index as usize * sample_bytes;
                    sample.copy_from_slice(&pcm[offset..offset + sample_bytes]);
                }
            }
            if layout.fraction_bits != 0 {
                let scale = (1u64 << layout.fraction_bits) as f32;
                for bytes in data.chunks_exact_mut(4) {
                    let sample = if layout.shape.is_big_endian {
                        f32::from_be_bytes(bytes.try_into().unwrap())
                    } else {
                        f32::from_le_bytes(bytes.try_into().unwrap())
                    };
                    let raw = (sample * scale).round() as i32;
                    bytes.copy_from_slice(&if layout.shape.is_big_endian {
                        raw.to_be_bytes()
                    } else {
                        raw.to_le_bytes()
                    });
                }
            }
        }
        buffer.mDataByteSize = size;
        env.mem.write((abl.cast::<u8>() + 4 + index * guest_size_of::<AudioBuffer>()).cast(), buffer);
    }
    Some(frames)
}

#[allow(clippy::too_many_arguments)]
fn fill_pcm_to_pcm(
    env: &mut Environment,
    converter: AudioConverterRef,
    src: PcmLayout,
    dst: PcmLayout,
    callback: GuestFunction,
    user_data: MutVoidPtr,
    packet_count: MutPtr<u32>,
    output: MutPtr<AudioBufferList>,
) -> OSStatus {
    if packet_count.is_null() {
        return kAudioConverterErr_InvalidInputSize;
    }
    let Some(capacity) = abl_frames(env, output, dst) else {
        log_once!("AudioConverterFillComplexBuffer: invalid PCM output AudioBufferList");
        return kAudioConverterErr_InvalidInputSize;
    };
    let requested = capacity.min(env.mem.read(packet_count));
    let Some(target) = requested.checked_mul(dst.shape.bytes_per_frame) else {
        return kAudioConverterErr_InvalidInputSize;
    };
    let mut state = State::get(&mut env.framework_state).converters.remove(&converter).unwrap_or_default();
    let mut status = 0;
    // Keep surplus converted frames for the next request (odd request sizes
    // are common with 2x upsampling). Limit callback work in one invocation.
    for _ in 0..64 {
        if state.pending_dst.len() >= target as usize { break; }
        let missing = (target as usize - state.pending_dst.len()) / dst.shape.bytes_per_frame as usize;
        let frames = ((missing as f64 * src.shape.sample_rate / dst.shape.sample_rate).ceil() as u32).clamp(1, 8192);
        let plane_size = frames * src.stride;
        let data = env.mem.alloc(plane_size * src.buffers());
        let abl: MutPtr<AudioBufferList> = env.mem.alloc(4 + src.buffers() * guest_size_of::<AudioBuffer>()).cast();
        let count = env.mem.alloc_and_write(frames);
        env.mem.write(abl.cast::<u32>(), src.buffers());
        for index in 0..src.buffers() {
            env.mem.write((abl.cast::<u8>() + 4 + index * guest_size_of::<AudioBuffer>()).cast(), AudioBuffer {
                mNumberChannels: src.channels_per_buffer(),
                mDataByteSize: plane_size,
                mData: (data.cast::<u8>() + index * plane_size).cast(),
            });
        }
        status = callback.call_from_host(env, (converter, count, abl,
            MutPtr::<MutPtr<AudioStreamPacketDescription>>::null(), user_data));
        let got = env.mem.read(count).min(frames);
        let raw = if status == 0 { read_pcm_abl(env, abl.cast_const(), src, got) } else { None };
        env.mem.free(count.cast());
        env.mem.free(abl.cast());
        env.mem.free(data);
        if status != 0 { break; }
        let Some(raw) = raw else {
            log_once!("AudioConverterFillComplexBuffer: invalid PCM input AudioBufferList from callback");
            status = kAudioConverterErr_InvalidInputSize;
            break;
        };
        if raw.is_empty() { break; }
        let converted = convert_pcm(&raw, &src.shape, &dst.shape);
        state.pending_dst.extend_from_slice(&converted);
    }
    let available = state.pending_dst.len().min(target as usize);
    let produced = write_pcm_abl(env, output, dst, &state.pending_dst[..available]).unwrap_or(0);
    state.pending_dst.drain(..produced as usize * dst.shape.bytes_per_frame as usize);
    State::get(&mut env.framework_state).converters.insert(converter, state);
    env.mem.write(packet_count, produced);
    if produced != 0 { 0 } else { status }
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
    let src_supported = PcmLayout::from_asbd(&source_format).is_some()
        || (source_format.format_id == kAudioFormatAppleIMA4
            && matches!(source_format.channels_per_frame, 1 | 2))
        || matches!(
            source_format.format_id,
            kAudioFormatMPEGLayer3 | kAudioFormatMPEG4AAC
        );
    let dst_supported = PcmLayout::from_asbd(&dest_format).is_some();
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
        log!("AudioConverterNew unsupported ASBD: source={source_format:?}, destination={dest_format:?}; flags={:#x}->{:#x}", {source_format.format_flags}, {dest_format.format_flags});
    } else {
        log_dbg!("AudioConverterNew supported ASBD: source={source_format:?}, destination={dest_format:?}; flags={:#x}->{:#x}", {source_format.format_flags}, {dest_format.format_flags});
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
    State::get(&mut env.framework_state)
        .converters
        .remove(&in_audio_converter);
    env.mem.free(in_audio_converter.cast());
    0
}

fn AudioConverterReset(env: &mut Environment, in_audio_converter: AudioConverterRef) -> OSStatus {
    if in_audio_converter.is_null() {
        return kAudioConverterErr_InvalidInputSize;
    }
    if let Some(state) = State::get(&mut env.framework_state)
        .converters
        .get_mut(&in_audio_converter)
    {
        if let Some(ref mut decoder) = state.frame_decoder {
            decoder.reset();
        }
        state.pending_dst.clear();
    }
    0
}

/// The most bytes that a packet of this format can have.
fn max_packet_size(format: &AudioStreamBasicDescription) -> u32 {
    let channels = format.channels_per_frame.max(1);
    match format.format_id {
        _ if format.bytes_per_packet != 0 => format.bytes_per_packet,
        // An AAC packet has at most 6144 bits per channel.
        kAudioFormatMPEG4AAC => 768 * channels,
        // 320 kbit/s at 32 kHz, with padding.
        kAudioFormatMPEGLayer3 => 1441,
        kAudioFormatAppleIMA4 => 34 * channels,
        _ => (format.bytes_per_frame * format.frames_per_packet.max(1)).max(4),
    }
}

fn frames_per_packet(format: &AudioStreamBasicDescription) -> u32 {
    match format.format_id {
        _ if format.frames_per_packet != 0 => format.frames_per_packet,
        kAudioFormatMPEG4AAC => 1024,
        kAudioFormatMPEGLayer3 => 1152,
        kAudioFormatAppleIMA4 => 64,
        _ => 1,
    }
}

/// How many bytes of `to` as much audio as in `bytes` of `from` can have.
fn converted_size(
    bytes: u32,
    from: &AudioStreamBasicDescription,
    to: &AudioStreamBasicDescription,
) -> u32 {
    let packets = bytes / max_packet_size(from).max(1);
    let frames = f64::from(packets) * f64::from(frames_per_packet(from));
    let frames = if from.sample_rate > 0.0 && to.sample_rate > 0.0 {
        frames * to.sample_rate / from.sample_rate
    } else {
        frames
    };
    let packets = (frames / f64::from(frames_per_packet(to))).ceil() as u32;
    packets.saturating_mul(max_packet_size(to))
}

#[derive(Debug, PartialEq)]
enum PropertyValue {
    U32(u32),
    Format(AudioStreamBasicDescription),
    PrimeInfo { leading: u32, trailing: u32 },
}
impl PropertyValue {
    fn size(&self) -> GuestUSize {
        match self {
            PropertyValue::U32(_) => 4,
            PropertyValue::Format(_) => guest_size_of::<AudioStreamBasicDescription>(),
            PropertyValue::PrimeInfo { .. } => 8,
        }
    }
}

/// Value of a property, or [None] if the converter doesn't have it. `argument`
/// is what the app put in the buffer, for those that calculate something.
fn property_value(
    converter: &OpaqueAudioConverter,
    property_id: u32,
    argument: u32,
) -> Option<PropertyValue> {
    let source = converter.source_format;
    let dest = converter.dest_format;
    Some(match property_id {
        kAudioConverterSampleRateConverterQuality => PropertyValue::U32(converter.src_quality),
        kAudioConverterSampleRateConverterComplexity => {
            PropertyValue::U32(converter.src_complexity)
        }
        kAudioConverterCurrentInputStreamDescription => PropertyValue::Format(source),
        kAudioConverterCurrentOutputStreamDescription => PropertyValue::Format(dest),
        kAudioConverterPropertyMinimumInputBufferSize
        | kAudioConverterPropertyMaximumInputPacketSize => {
            PropertyValue::U32(max_packet_size(&source))
        }
        kAudioConverterPropertyMinimumOutputBufferSize
        | kAudioConverterPropertyMaximumOutputPacketSize => {
            PropertyValue::U32(max_packet_size(&dest))
        }
        kAudioConverterPropertyCalculateInputBufferSize => {
            PropertyValue::U32(converted_size(argument, &dest, &source))
        }
        kAudioConverterPropertyCalculateOutputBufferSize => {
            PropertyValue::U32(converted_size(argument, &source, &dest))
        }
        kAudioConverterPrimeMethod => PropertyValue::U32(kConverterPrimeMethod_Normal),
        kAudioConverterPrimeInfo => PropertyValue::PrimeInfo {
            leading: 0,
            trailing: 0,
        },
        _ => return None,
    })
}

/// Apps ask with this whether there is e.g. a magic cookie, and how long it is.
fn AudioConverterGetPropertyInfo(
    env: &mut Environment,
    in_audio_converter: AudioConverterRef,
    in_property_id: u32,
    out_size: MutPtr<u32>,
    out_writable: MutPtr<bool>,
) -> OSStatus {
    if in_audio_converter.is_null() {
        return kAudioConverterErr_InvalidInputSize;
    }
    let converter: OpaqueAudioConverter = env.mem.read(in_audio_converter);
    let Some(value) = property_value(&converter, in_property_id, 0) else {
        log_dbg!(
            "AudioConverterGetPropertyInfo({:?}, {}): not supported",
            in_audio_converter,
            debug_fourcc(in_property_id),
        );
        return kAudioConverterErr_PropertyNotSupported;
    };
    if !out_size.is_null() {
        env.mem.write(out_size, value.size());
    }
    if !out_writable.is_null() {
        let writable = matches!(
            in_property_id,
            kAudioConverterSampleRateConverterQuality
                | kAudioConverterSampleRateConverterComplexity
        );
        env.mem.write(out_writable, writable);
    }
    0
}

fn AudioConverterGetProperty(
    env: &mut Environment,
    in_audio_converter: AudioConverterRef,
    in_property_id: u32,
    io_data_size: MutPtr<u32>,
    out_property_data: MutPtr<u8>,
) -> OSStatus {
    if in_audio_converter.is_null() || io_data_size.is_null() || out_property_data.is_null() {
        return kAudioConverterErr_InvalidInputSize;
    }
    let converter: OpaqueAudioConverter = env.mem.read(in_audio_converter);
    let size = env.mem.read(io_data_size);
    let argument = if size >= 4 {
        env.mem.read(out_property_data.cast())
    } else {
        0
    };
    let Some(value) = property_value(&converter, in_property_id, argument) else {
        log_once!(
            "Warning: AudioConverterGetProperty({:?}, {}): not supported",
            in_audio_converter,
            debug_fourcc(in_property_id),
        );
        return kAudioConverterErr_PropertyNotSupported;
    };
    if size < value.size() {
        return kAudioConverterErr_BadPropertySizeError;
    }
    env.mem.write(io_data_size, value.size());
    match value {
        PropertyValue::U32(value) => env.mem.write(out_property_data.cast(), value),
        PropertyValue::Format(format) => env.mem.write(out_property_data.cast(), format),
        PropertyValue::PrimeInfo { leading, trailing } => {
            let out: MutPtr<u32> = out_property_data.cast();
            env.mem.write(out, leading);
            env.mem.write(out + 1, trailing);
        }
    }
    0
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
    let Some(dst_shape) = PcmLayout::from_asbd(&dst_fmt).and_then(PcmLayout::flat_shape) else {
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
    let converted = if let Some(src_shape) = PcmLayout::from_asbd(&src_fmt).and_then(PcmLayout::flat_shape) {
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
    if let (Some(src), Some(dst)) = (PcmLayout::from_asbd(&src_fmt), PcmLayout::from_asbd(&dst_fmt)) {
        let Some(raw) = read_pcm_abl(env, in_input_data, src, in_number_frames) else {
            return kAudioConverterErr_InvalidInputSize;
        };
        let converted = convert_pcm(&raw, &src.shape, &dst.shape);
        return match write_pcm_abl(env, out_output_data, dst, &converted) {
            Some(frames) if frames as usize * dst.shape.bytes_per_frame as usize == converted.len() => 0,
            _ => kAudioConverterErr_InvalidInputSize,
        };
    }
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
    if src_fmt != dst_fmt {
      if let (Some(src), Some(dst)) = (PcmLayout::from_asbd(&src_fmt), PcmLayout::from_asbd(&dst_fmt)) {
        return fill_pcm_to_pcm(env, in_audio_converter, src, dst,
            in_input_data_proc, in_input_data_proc_user_data,
            io_output_data_packet_size, out_output_data);
      }
    }
    let src_shape = pcm_shape_from_asbd(&src_fmt);
    let dst_shape = pcm_shape_from_asbd(&dst_fmt);
    log_dbg!(
        "AudioConverterFillComplexBuffer({} sr={} ch={} bpc={} -> {} sr={} ch={} bpc={}, req_pkts={})",
        debug_fourcc(src_fmt.format_id),
        { src_fmt.sample_rate },
        { src_fmt.channels_per_frame },
        { src_fmt.bits_per_channel },
        debug_fourcc(dst_fmt.format_id),
        { dst_fmt.sample_rate },
        { dst_fmt.channels_per_frame },
        { dst_fmt.bits_per_channel },
        if io_output_data_packet_size.is_null() {
            0
        } else {
            env.mem.read(io_output_data_packet_size)
        }
    );

    // Compressed-to-LPCM decode path (.mp3 / aac via Symphonia FrameDecoder,
    // ima4 via decode_ima4) so compressed packets from the input callback are
    // decoded rather than copied raw into the caller's PCM output buffer.
    if src_shape.is_none() {
        if let Some(ref dst) = dst_shape {
            if matches!(
                src_fmt.format_id,
                kAudioFormatMPEGLayer3 | kAudioFormatMPEG4AAC | kAudioFormatAppleIMA4
            ) {
                let mut host_state = State::get(&mut env.framework_state)
                    .converters
                    .remove(&in_audio_converter)
                    .unwrap_or_default();
                let status = fill_compressed_to_lpcm(
                    env,
                    in_audio_converter,
                    &src_fmt,
                    dst,
                    &mut host_state,
                    in_input_data_proc,
                    in_input_data_proc_user_data,
                    io_output_data_packet_size,
                    out_output_data,
                );
                State::get(&mut env.framework_state)
                    .converters
                    .insert(in_audio_converter, host_state);
                return status;
            }
        }
    }

    // Fast path: identical formats -> the game can write straight into the
    // output buffer (previous passthrough behaviour).
    let same_interleaving = (src_fmt.format_flags & kAudioFormatFlagIsNonInterleaved)
        == (dst_fmt.format_flags & kAudioFormatFlagIsNonInterleaved);
    let passthrough = match (&src_shape, &dst_shape) {
        (Some(s), Some(d)) => pcm_shapes_equal(s, d) && same_interleaving
            && src_fmt.format_flags == dst_fmt.format_flags,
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
        let cb_abl: AudioBufferList = env.mem.read(staging_abl_ptr);
        let cb_data = cb_abl.mBuffers[0].mData;
        let cb_byte_size = cb_abl.mBuffers[0].mDataByteSize as usize;
        let src_frames = (packets as usize).min(src_frames_max);
        let src_bytes = if cb_data == staging_data {
            src_frames * src_shape.bytes_per_frame as usize
        } else {
            (src_frames * src_shape.bytes_per_frame as usize).min(cb_byte_size)
        };
        let src = if cb_data.is_null() || src_bytes == 0 {
            Vec::new()
        } else {
            env.mem.bytes_at(cb_data.cast(), src_bytes as u32).to_vec()
        };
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

#[allow(clippy::too_many_arguments)]
fn fill_compressed_to_lpcm(
    env: &mut Environment,
    in_audio_converter: AudioConverterRef,
    source_format: &AudioStreamBasicDescription,
    dst_shape: &PcmShape,
    host_state: &mut ConverterHostState,
    in_input_data_proc: AudioConverterComplexInputDataProc,
    in_input_data_proc_user_data: MutVoidPtr,
    io_output_data_packet_size: MutPtr<u32>,
    out_output_data: MutPtr<AudioBufferList>,
) -> OSStatus {
    const SCRATCH_CAP: u32 = 8192;
    const MAX_CB_ITERS: usize = 512;

    let out_abl: AudioBufferList = env.mem.read(out_output_data);
    let out_cap = out_abl.mBuffers[0].mDataByteSize as usize;
    let dst_bpf = dst_shape.bytes_per_frame.max(1) as usize;
    let req_frames = if io_output_data_packet_size.is_null() {
        out_cap / dst_bpf
    } else {
        (env.mem.read(io_output_data_packet_size) as usize).min(out_cap / dst_bpf)
    };
    let target_bytes = req_frames * dst_bpf;

    let scratch_data: MutVoidPtr = env.mem.alloc(SCRATCH_CAP);
    let cb_abl_ptr: MutPtr<AudioBufferList> =
        env.mem.alloc(guest_size_of::<AudioBufferList>()).cast();
    let packets_ptr: MutPtr<u32> = env.mem.alloc_and_write(1u32);
    let aspd_out_ptr: MutPtr<MutPtr<AudioStreamPacketDescription>> = env
        .mem
        .alloc_and_write(MutPtr::<AudioStreamPacketDescription>::null());

    let mut deferred_err: OSStatus = 0;
    for _ in 0..MAX_CB_ITERS {
        if host_state.pending_dst.len() >= target_bytes {
            break;
        }
        env.mem.write(packets_ptr, 1u32);
        env.mem
            .write(aspd_out_ptr, MutPtr::<AudioStreamPacketDescription>::null());
        env.mem.write(
            cb_abl_ptr,
            AudioBufferList {
                mNumberBuffers: 1,
                mBuffers: [AudioBuffer {
                    mNumberChannels: source_format.channels_per_frame.max(1),
                    mDataByteSize: SCRATCH_CAP,
                    mData: scratch_data,
                }],
            },
        );

        let cb_status: OSStatus = in_input_data_proc.call_from_host(
            env,
            (
                in_audio_converter,
                packets_ptr,
                cb_abl_ptr,
                aspd_out_ptr,
                in_input_data_proc_user_data,
            ),
        );
        if cb_status != 0 {
            deferred_err = cb_status;
            break;
        }
        let got_packets = env.mem.read(packets_ptr);
        let cb_abl: AudioBufferList = env.mem.read(cb_abl_ptr);
        let cb_buf = cb_abl.mBuffers[0];
        if got_packets == 0 || cb_buf.mData.is_null() || cb_buf.mDataByteSize == 0 {
            break;
        }

        let raw = env
            .mem
            .bytes_at(cb_buf.mData.cast(), cb_buf.mDataByteSize)
            .to_vec();
        let aspd_ptr = env.mem.read(aspd_out_ptr);
        let mut descs = Vec::new();
        if !aspd_ptr.is_null() {
            for idx in 0..got_packets {
                let d = env.mem.read(aspd_ptr + idx);
                if d.mStartOffset >= 0 {
                    descs.push((d.mStartOffset as usize, d.mDataByteSize as usize));
                }
            }
        }
        decode_compressed_chunk_to_dst(source_format, dst_shape, host_state, &raw, &descs);
    }

    env.mem.free(aspd_out_ptr.cast());
    env.mem.free(packets_ptr.cast());
    env.mem.free(cb_abl_ptr.cast());
    env.mem.free(scratch_data);

    let avail = (host_state.pending_dst.len().min(target_bytes) / dst_bpf) * dst_bpf;
    if avail == 0 && deferred_err != 0 {
        if !io_output_data_packet_size.is_null() {
            env.mem.write(io_output_data_packet_size, 0u32);
        }
        let mut updated = out_abl;
        updated.mBuffers[0].mDataByteSize = 0;
        env.mem.write(out_output_data, updated);
        return deferred_err;
    }

    if avail > 0 && !out_abl.mBuffers[0].mData.is_null() {
        let out_slice = env
            .mem
            .bytes_at_mut(out_abl.mBuffers[0].mData.cast(), avail as u32);
        out_slice.copy_from_slice(&host_state.pending_dst[..avail]);
        host_state.pending_dst.drain(..avail);
    }
    let produced_frames = avail / dst_bpf;
    if !io_output_data_packet_size.is_null() {
        env.mem
            .write(io_output_data_packet_size, produced_frames as u32);
    }
    let mut updated = out_abl;
    updated.mBuffers[0].mDataByteSize = avail as u32;
    env.mem.write(out_output_data, updated);
    0
}

fn decode_compressed_chunk_to_dst(
    source_format: &AudioStreamBasicDescription,
    dst_shape: &PcmShape,
    host_state: &mut ConverterHostState,
    raw: &[u8],
    descs: &[(usize, usize)],
) {
    let format_id = source_format.format_id;
    if format_id == kAudioFormatAppleIMA4 {
        let ch = source_format.channels_per_frame.clamp(1, 2) as usize;
        let pkt_size = 34 * ch;
        let mut pcm16 = Vec::new();
        for pkt in raw.chunks_exact(pkt_size) {
            if ch == 1 {
                let block: &[u8; 34] = pkt.try_into().unwrap();
                for s in decode_ima4(block) {
                    pcm16.extend_from_slice(&s.to_le_bytes());
                }
            } else {
                let left = decode_ima4(pkt[0..34].try_into().unwrap());
                let right = decode_ima4(pkt[34..68].try_into().unwrap());
                for (l, r) in left.into_iter().zip(right) {
                    pcm16.extend_from_slice(&l.to_le_bytes());
                    pcm16.extend_from_slice(&r.to_le_bytes());
                }
            }
        }
        if !pcm16.is_empty() {
            let src_pcm = PcmShape {
                sample_rate: source_format.sample_rate.max(8000.0),
                channels: ch as u32,
                bits: 16,
                is_float: false,
                is_big_endian: false,
                bytes_per_frame: (ch * 2) as u32,
            };
            let converted = convert_pcm(&pcm16, &src_pcm, dst_shape);
            host_state.pending_dst.extend_from_slice(&converted);
        }
        return;
    }

    if host_state.frame_decoder.is_none() {
        host_state.frame_decoder = if format_id == kAudioFormatMPEGLayer3 {
            FrameDecoder::new_mp3()
        } else {
            FrameDecoder::new_aac(
                source_format.sample_rate.max(8000.0) as u32,
                source_format.channels_per_frame.clamp(1, 2),
            )
        };
    }
    let Some(ref mut decoder) = host_state.frame_decoder else {
        return;
    };

    let mut slices: Vec<&[u8]> = descs
        .iter()
        .filter_map(|&(off, sz)| raw.get(off..off.checked_add(sz)?))
        .collect();
    if slices.is_empty() {
        if format_id == kAudioFormatMPEGLayer3 {
            let mut pos = 0usize;
            while pos + 4 <= raw.len() {
                match parse_mp3_frame_header(&raw[pos..]) {
                    Some(hdr) if pos + hdr.frame_len <= raw.len() => {
                        slices.push(&raw[pos..pos + hdr.frame_len]);
                        pos += hdr.frame_len;
                    }
                    _ => pos += 1,
                }
            }
        }
        if slices.is_empty() {
            slices.push(raw);
        }
    }

    for frame in slices {
        if let Some((pcm, rate, channels)) = decoder.decode_frame(frame) {
            if channels == 0 || pcm.is_empty() {
                continue;
            }
            let src_pcm = PcmShape {
                sample_rate: f64::from(rate),
                channels,
                bits: 16,
                is_float: false,
                is_big_endian: false,
                bytes_per_frame: channels * 2,
            };
            let converted = convert_pcm(pcm, &src_pcm, dst_shape);
            host_state.pending_dst.extend_from_slice(&converted);
        }
    }
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(AudioConverterNew(_, _, _)),
    export_c_func!(AudioConverterDispose(_)),
    export_c_func!(AudioConverterReset(_)),
    export_c_func!(AudioConverterGetPropertyInfo(_, _, _, _)),
    export_c_func!(AudioConverterGetProperty(_, _, _, _)),
    export_c_func!(AudioConverterSetProperty(_, _, _, _)),
    export_c_func!(AudioConverterConvertBuffer(_, _, _, _, _)),
    export_c_func!(AudioConverterConvertComplexBuffer(_, _, _, _)),
    export_c_func!(AudioConverterFillComplexBuffer(_, _, _, _, _, _)),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::core_audio_types::{
        kAudioFormatFlagIsPacked, kAudioFormatFlagIsSignedInteger,
    };

    #[test]
    fn recognizes_pvz_stereo_float_description_without_planar_flag() {
        let asbd = AudioStreamBasicDescription {
            sample_rate: 44100.0, format_id: kAudioFormatLinearPCM,
            format_flags: 0x1d, bytes_per_packet: 4, frames_per_packet: 1,
            bytes_per_frame: 4, channels_per_frame: 2, bits_per_channel: 32, _reserved: 0,
        };
        let layout = PcmLayout::from_asbd(&asbd).unwrap();
        assert!(layout.shape.is_float);
        assert!(layout.inferred_planar);
        assert_eq!(layout.for_buffer_count(2).unwrap().stride, 4);
        assert_eq!(layout.for_buffer_count(1).unwrap().stride, 8);
        assert!(layout.for_buffer_count(3).is_none());
    }

    #[test]
    fn mono_22050_to_planar_stereo_44100() {
        let mono = AudioStreamBasicDescription {
            sample_rate: 22050.0, format_id: kAudioFormatLinearPCM,
            format_flags: kAudioFormatFlagIsPacked | kAudioFormatFlagIsSignedInteger,
            bytes_per_packet: 2, frames_per_packet: 1, bytes_per_frame: 2,
            channels_per_frame: 1, bits_per_channel: 16, _reserved: 0,
        };
        let stereo = AudioStreamBasicDescription {
            sample_rate: 44100.0,
            format_flags: mono.format_flags | kAudioFormatFlagIsNonInterleaved,
            channels_per_frame: 2,
            ..mono
        };
        let src = PcmLayout::from_asbd(&mono).unwrap();
        let dst = PcmLayout::from_asbd(&stereo).unwrap();
        assert_eq!(dst.buffers(), 2);
        assert_eq!(dst.stride, 2);
        assert_eq!(dst.shape.bytes_per_frame, 4);
        let converted = convert_pcm(&[0, 0, 0, 64], &src.shape, &dst.shape);
        assert_eq!(converted.len(), 16);
        assert!(converted.chunks_exact(4).all(|frame| frame[..2] == frame[2..]));
        assert!(converted.iter().any(|&byte| byte != 0));
    }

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

    #[test]
    fn decodes_mp3_frames_to_stereo_lpcm_via_symphonia() {
        let mp3 = include_bytes!("../../../tests/fixtures/sine-440hz-mono.mp3").to_vec();
        let file = crate::audio::AudioFile::read_mp3_packets_from_vec(mp3).unwrap();
        let packets = file.compressed_packets().unwrap();

        let src_asbd = AudioStreamBasicDescription {
            sample_rate: 44100.0,
            format_id: kAudioFormatMPEGLayer3,
            format_flags: 0,
            bytes_per_packet: 0,
            frames_per_packet: 1152,
            bytes_per_frame: 0,
            channels_per_frame: 1,
            bits_per_channel: 0,
            _reserved: 0,
        };
        let dst_shape = PcmShape {
            sample_rate: 44100.0,
            channels: 2,
            bits: 16,
            is_float: false,
            is_big_endian: false,
            bytes_per_frame: 4,
        };
        let _ = (kAudioFormatFlagIsPacked, kAudioFormatFlagIsSignedInteger);

        let mut host_state = ConverterHostState::default();
        for idx in 0..packets.packet_count() {
            let (off, sz) = packets.packet_info(idx).unwrap();
            let descs = [(off as usize, sz as usize)];
            decode_compressed_chunk_to_dst(
                &src_asbd,
                &dst_shape,
                &mut host_state,
                &packets.packet_bytes,
                &descs,
            );
        }
        assert!(host_state.pending_dst.len() > 40_000);
        assert_eq!(host_state.pending_dst.len() % 4, 0);
        assert!(host_state.pending_dst.iter().any(|&b| b != 0));
    }
}
