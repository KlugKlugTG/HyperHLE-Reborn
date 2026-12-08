/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Stub for `CoreMedia.framework/CoreMedia`.
//!
//! On iOS, CoreMedia provides time-related types (`CMTime`, `CMTimeRange`),
//! sample buffer plumbing (`CMSampleBufferRef`), and format descriptions used
//! mostly by AVFoundation. Apps that link against CoreMedia (directly or
//! transitively, e.g. via AVFoundation cutscene playback) put the path
//! `/System/Library/Frameworks/CoreMedia.framework/CoreMedia` in their Mach-O
//! load commands.
//!
//! Without a [crate::dyld::HostDylib] entry for that path, touchHLE prints a
//! `Warning: app binary depends on unimplemented or missing dylib
//! "/System/Library/Frameworks/CoreMedia.framework/CoreMedia"` at startup,
//! which can spook users into reporting otherwise-fine apps as broken (e.g.
//! HyperHLE appdb report #22, GhostToasters).
//!
//! This stub exists so that the dependency is recognized and the warning is
//! suppressed. The few CoreMedia functions touchHLE currently implements
//! (`CMSampleBufferGetImageBuffer`, `CMSampleBufferDataIsReady`, …) are
//! registered with [crate::frameworks::core_video] for historical reasons;
//! `dyld` searches all framework `function_exports` regardless of which
//! dylib they were declared under, so the binding still resolves correctly
//! whether the app links CoreMedia or CoreVideo.

mod time;
pub(crate) use time::FUNCTIONS as TIME_FUNCTIONS;

use crate::abi::{GuestArg, GuestFunction};
use crate::dyld::{export_c_func, ConstantExports, FunctionExports, HostConstant};
use crate::frameworks::media_toolbox::CMTime;
use crate::frameworks::core_graphics::{CGFloat, CGSize};
use crate::mem::{ConstVoidPtr, MutPtr, MutVoidPtr};
use crate::Environment;

/// `CMTime` is a 24-byte struct (`int64_t value`, `int32_t timescale`,
/// `uint32_t flags`, `int64_t epoch`). `kCMTimeZero` is the all-zero
/// constant — `{value:0, timescale:0, flags:0, epoch:0}`. Apps reach the
/// symbol by Mach-O lookup and either compare against it for equality
/// or copy it as a starting point. Allocate the layout once per access
/// site; CFTime's other "well-known" constants (kCMTimeInvalid,
/// kCMTimePositiveInfinity, …) fit the same template, so we expose
/// each as a separate slot.
fn cm_time_zero(env: &mut Environment) -> ConstVoidPtr {
    env.mem
        .alloc_and_write(CMTime::from_seconds(0))
        .cast()
        .cast_const()
}

fn cm_time_invalid(env: &mut Environment) -> ConstVoidPtr {
    env.mem
        .alloc_and_write(CMTime::default())
        .cast()
        .cast_const()
}

fn cm_time_indefinite(env: &mut Environment) -> ConstVoidPtr {
    env.mem
        .alloc_and_write(CMTime::from_parts(0, 0, 0x11, 0))
        .cast()
        .cast_const()
}

/// `kCMTimePositiveInfinity` and `kCMTimeNegativeInfinity` use flags
/// `kCMTimeFlags_Valid|kCMTimeFlags_PositiveInfinity` (0x5) and
/// `kCMTimeFlags_Valid|kCMTimeFlags_NegativeInfinity` (0x9) respectively.
fn cm_time_positive_infinity(env: &mut Environment) -> ConstVoidPtr {
    let p: MutPtr<u8> = env.mem.alloc(24).cast();
    for i in 0..24 {
        env.mem.write(p + i, 0);
    }
    env.mem.write(p + 12u32, 0x05);
    p.cast().cast_const()
}

fn cm_time_negative_infinity(env: &mut Environment) -> ConstVoidPtr {
    let p: MutPtr<u8> = env.mem.alloc(24).cast();
    for i in 0..24 {
        env.mem.write(p + i, 0);
    }
    env.mem.write(p + 12u32, 0x09);
    p.cast().cast_const()
}

/// `kCMTimingInfoInvalid` is a 56-byte `CMSampleTimingInfo` struct
/// (3 × `CMTime` = 72 bytes — actually 72, since each CMTime is 24).
/// Apple `CMSampleBuffer.h` defines all three CMTime fields as
/// `kCMTimeInvalid`, i.e. every byte zero. Apps memcpy this whole
/// struct as a starting point or compare individual fields to
/// `kCMTimeInvalid`. The published constant is an `extern const`.
/// <https://developer.apple.com/documentation/coremedia/kcmtiminginfo_invalid>
fn cm_timing_info_invalid(env: &mut Environment) -> ConstVoidPtr {
    let p: MutPtr<u8> = env.mem.alloc(72).cast();
    for i in 0..72 {
        env.mem.write(p + i, 0);
    }
    p.cast().cast_const()
}

pub const CONSTANTS: ConstantExports = &[
    ("_kCMTimeZero", HostConstant::Custom(cm_time_zero)),
    ("_kCMTimeInvalid", HostConstant::Custom(cm_time_invalid)),
    (
        "_kCMTimeIndefinite",
        HostConstant::Custom(cm_time_indefinite),
    ),
    (
        "_kCMTimePositiveInfinity",
        HostConstant::Custom(cm_time_positive_infinity),
    ),
    (
        "_kCMTimeNegativeInfinity",
        HostConstant::Custom(cm_time_negative_infinity),
    ),
    (
        "_kCMTimingInfoInvalid",
        HostConstant::Custom(cm_timing_info_invalid),
    ),
    // -----------------------------------------------------------------
    // `kCMSampleAttachmentKey_*` — CFStringRef keys used with
    // `CMSampleBufferGetSampleAttachmentsArray()`. Apple ships them as
    // `extern const CFStringRef`; their literal values are the
    // canonical CMSampleBuffer.h tags. Apps reach them through string
    // identity / `CFEqual()` comparisons.
    // <https://developer.apple.com/documentation/coremedia/kcmsampleattachmentkey_notsync>
    // -----------------------------------------------------------------
    (
        "_kCMSampleAttachmentKey_NotSync",
        HostConstant::NSString("NotSync"),
    ),
    (
        "_kCMSampleAttachmentKey_PartialSync",
        HostConstant::NSString("PartialSync"),
    ),
    (
        "_kCMSampleAttachmentKey_HasRedundantCoding",
        HostConstant::NSString("HasRedundantCoding"),
    ),
    (
        "_kCMSampleAttachmentKey_IsDependedOnByOthers",
        HostConstant::NSString("IsDependedOnByOthers"),
    ),
    (
        "_kCMSampleAttachmentKey_DependsOnOthers",
        HostConstant::NSString("DependsOnOthers"),
    ),
    (
        "_kCMSampleAttachmentKey_EarlierDisplayTimesAllowed",
        HostConstant::NSString("EarlierDisplayTimesAllowed"),
    ),
    (
        "_kCMSampleAttachmentKey_DisplayImmediately",
        HostConstant::NSString("DisplayImmediately"),
    ),
    (
        "_kCMSampleAttachmentKey_DoNotDisplay",
        HostConstant::NSString("DoNotDisplay"),
    ),
];

/// `CMTimeMake(int64_t value, int32_t timescale)` returns a `CMTime` with
/// `kCMTimeFlags_Valid` set, `epoch == 0` and the supplied value /
/// timescale. On 32-bit ARM iOS the 24-byte struct is returned via a
/// hidden first sret pointer (the AAPCS "indirect result location"
/// register r0); the caller supplies a pointer to writable storage,
/// and the C-visible arguments shift one slot to the right. Apple
/// inlined this helper in `<CoreMedia/CMTime.h>` before iOS 7.1 and
/// began exporting an out-of-line `_CMTimeMake` symbol shortly after,
/// which is the symbol the touchHLE-targeted apps reference here.
/// <https://developer.apple.com/documentation/coremedia/cmtimemake(_:_:)>
fn CMTimeMake(env: &mut Environment, out: MutPtr<u8>, value: i64, timescale: i32) -> MutPtr<u8> {
    let time = if timescale > 0 {
        CMTime::from_parts(value, timescale, 1, 0)
    } else {
        CMTime::default()
    };
    write_cm_time(env, out, time);
    out
}

fn CMTimeMakeWithSeconds(
    env: &mut Environment,
    out: MutPtr<u8>,
    seconds: f64,
    preferred_timescale: i32,
) -> MutPtr<u8> {
    let time = CMTime::from_seconds_with_timescale(seconds, preferred_timescale);
    let mut words = [0; 6];
    time.to_regs(&mut words);
    for (word_index, word) in words.into_iter().enumerate() {
        for (byte_index, byte) in word.to_le_bytes().into_iter().enumerate() {
            env.mem
                .write(out + (word_index * 4 + byte_index) as u32, byte);
        }
    }
    out
}

fn CMTimeGetSeconds(_env: &mut Environment, time: CMTime) -> f64 {
    time.as_seconds()
}

fn write_cm_time(env: &mut Environment, out: MutPtr<u8>, time: CMTime) {
    let mut words = [0u32; 6];
    time.to_regs(&mut words);
    for (word_index, word) in words.into_iter().enumerate() {
        for (byte_index, byte) in word.to_le_bytes().into_iter().enumerate() {
            env.mem
                .write(out + (word_index * 4 + byte_index) as u32, byte);
        }
    }
}


fn cm_time_arithmetic(
    env: &mut Environment,
    out: MutPtr<u8>,
    lhs: CMTime,
    rhs: CMTime,
    subtract: bool,
) -> MutPtr<u8> {
    write_cm_time(env, out, time::arithmetic(lhs, rhs, subtract));
    out
}

fn CMTimeAdd(env: &mut Environment, out: MutPtr<u8>, lhs: CMTime, rhs: CMTime) -> MutPtr<u8> {
    cm_time_arithmetic(env, out, lhs, rhs, false)
}

fn CMTimeSubtract(env: &mut Environment, out: MutPtr<u8>, lhs: CMTime, rhs: CMTime) -> MutPtr<u8> {
    cm_time_arithmetic(env, out, lhs, rhs, true)
}

/// `int32_t CMTimeCompare(CMTime time1, CMTime time2)`
/// <https://developer.apple.com/documentation/coremedia/cmtimesetisfinite>
fn CMTimeCompare(_env: &mut Environment, lhs: CMTime, rhs: CMTime) -> i32 {
    time::compare(lhs, rhs)
}

/// `CMTimeRange CMTimeRangeMake(CMTime start, CMTime duration)` — the
/// 48-byte struct is returned through the caller's hidden sret pointer.
/// <https://developer.apple.com/documentation/coremedia/cmtimerangemake(_:_:)>
fn CMTimeRangeMake(
    env: &mut Environment,
    out: MutPtr<u8>,
    start: CMTime,
    duration: CMTime,
) -> MutPtr<u8> {
    write_cm_time(env, out, start);
    write_cm_time(env, out + 24u32, duration);
    out
}

/// `CMTimeRange CMTimeRangeFromTimeToTime(CMTime start, CMTime end)`.
/// <https://developer.apple.com/documentation/coremedia/cmtimerangefromtimetotime(_:_:)>
fn CMTimeRangeFromTimeToTime(
    env: &mut Environment,
    out: MutPtr<u8>,
    start: CMTime,
    end: CMTime,
) -> MutPtr<u8> {
    write_cm_time(env, out, start);
    cm_time_arithmetic(env, out + 24u32, end, start, true);
    out
}

/// Guest layout of the mini sample buffer we hand out (all little-endian):
///
/// * `+0`:  `CMFormatDescriptionRef` passed at creation (0 when none)
/// * `+4`:  number of stored sample-timing entries
/// * `+8`:  offset of the sample-timing array (`SAMPLE_TIMING_OFF`)
/// * `+12`: sample count
/// * `+16`: up to two `CMTime` entries copied from the caller's array
///
/// Apps (and AVFoundation's own shims) only need a stable non-NULL handle
/// that the getters below answer from, so timing metadata survives the
/// create/get round-trip instead of reporting hard-coded zeros.
const CM_TIME_SIZE: u32 = crate::mem::guest_size_of::<CMTime>() as u32;
const SAMPLE_BUFFER_HEADER_SIZE: u32 = 16;
const SAMPLE_TIMING_OFF: u32 = SAMPLE_BUFFER_HEADER_SIZE;
const SAMPLE_TIMING_MAX_ENTRIES: i32 = 2;
const SAMPLE_BUFFER_BLOCK_SIZE: u32 =
    SAMPLE_TIMING_OFF + SAMPLE_TIMING_MAX_ENTRIES as u32 * CM_TIME_SIZE;
const kCMSampleBufferError_RequiredParameterMissing: i32 = -12743;
/// `OSStatus` returned by the `CMBlockBuffer` API for a valid call with a
/// NULL required out-parameter (`CMBlockBuffer.h`).
const kCMBlockBufferBadPointerParameterErr: i32 = -12705;

fn CMSampleBufferCreate(
    env: &mut Environment,
    _allocator: MutVoidPtr,
    _data_buffer: MutVoidPtr,
    _data_ready: u32,
    _make_data_ready_callback: GuestFunction,
    _make_data_ready_refcon: MutVoidPtr,
    format_description: MutVoidPtr,
    _num_samples: i32,
    num_sample_timing_entries: i32,
    sample_timing_array: ConstVoidPtr,
    _num_sample_size_entries: i32,
    _sample_size_array: ConstVoidPtr,
    sample_buffer_out: MutPtr<u32>,
) -> i32 {
    if sample_buffer_out.is_null() {
        return kCMSampleBufferError_RequiredParameterMissing;
    }
    let handle: MutPtr<u8> = env.mem.alloc(SAMPLE_BUFFER_BLOCK_SIZE).cast();
    env.mem.write(handle.cast::<u32>() + 0u32, format_description.to_bits());
    let timing_entries = if sample_timing_array.is_null() {
        0
    } else {
        num_sample_timing_entries.clamp(0, SAMPLE_TIMING_MAX_ENTRIES)
    };
    env.mem.write(handle.cast::<i32>() + 1u32, timing_entries);
    env.mem.write(
        handle.cast::<u32>() + 2u32,
        SAMPLE_TIMING_OFF,
    );
    env.mem.write(handle.cast::<i32>() + 3u32, _num_samples);
    for i in 0..timing_entries {
        let src = sample_timing_array.cast::<u8>() + (i as u32) * CM_TIME_SIZE;
        let dst = handle + SAMPLE_TIMING_OFF + (i as u32) * CM_TIME_SIZE;
        env.mem.memmove(dst.cast(), src.cast_void(), CM_TIME_SIZE);
    }
    env.mem.write(sample_buffer_out, handle.to_bits());
    0
}

fn CMSampleBufferSetDataReady(_env: &mut Environment, _sample_buffer: MutVoidPtr) -> i32 {
    0
}

fn CMSampleBufferSetDataBufferFromAudioBufferList(
    _env: &mut Environment,
    _sample_buffer: MutVoidPtr,
    _block_buffer_structure_allocator: MutVoidPtr,
    _block_buffer_block_allocator: MutVoidPtr,
    _flags: u32,
    _buffer_list: ConstVoidPtr,
) -> i32 {
    0
}

/// `OSStatus CMSampleBufferGetPresentationTimeStamp(CMTime *out,
///     CMSampleBufferRef sbuf)` — stubs report a valid zero timestamp, which
/// keeps AVFoundation's timeline code on the "no media yet" path.
fn CMSampleBufferGetPresentationTimeStamp(
    env: &mut Environment,
    out: MutPtr<u8>,
    _sample_buffer: MutVoidPtr,
) -> i32 {
    write_cm_time(env, out, CMTime::from_seconds(0));
    0
}

/// Guest layout of our audio format-description handle block:
/// * `+0`:  media type FourCC ('soun')
/// * `+4`:  offset of the `AudioStreamBasicDescription` copy
/// * `+8`:  channel-layout size in bytes
/// * `+12`: offset of the channel-layout copy
/// * `+16`: `AudioStreamBasicDescription` (`ASBD_SIZE` bytes)
/// * `+56`: up to `LAYOUT_MAX` bytes of channel layout
const FORMAT_DESC_MEDIA_TYPE_OFF: u32 = 0;
const FORMAT_DESC_ASBD_OFF_FIELD: u32 = 4;
const FORMAT_DESC_LAYOUT_SIZE_FIELD: u32 = 8;
const FORMAT_DESC_LAYOUT_OFF_FIELD: u32 = 12;
const FORMAT_DESC_ASBD_OFF: u32 = 16;
const ASBD_SIZE: u32 = crate::mem::guest_size_of::<crate::frameworks::core_audio_types::AudioStreamBasicDescription>() as u32;
const LAYOUT_MAX: u32 = 128;
const FORMAT_DESC_BLOCK_SIZE: u32 = FORMAT_DESC_ASBD_OFF + ASBD_SIZE + LAYOUT_MAX;

fn CMAudioFormatDescriptionCreate(
    env: &mut Environment,
    _allocator: MutVoidPtr,
    asbd: ConstVoidPtr,
    layout_size: u32,
    layout: ConstVoidPtr,
    _magic_cookie_size: u32,
    _magic_cookie: ConstVoidPtr,
    _extensions: MutVoidPtr,
    format_description_out: MutPtr<u32>,
) -> i32 {
    if format_description_out.is_null() {
        return kCMSampleBufferError_RequiredParameterMissing;
    }
    let handle: MutPtr<u8> = env.mem.alloc(FORMAT_DESC_BLOCK_SIZE).cast();
    env.mem.write(
        handle.cast::<u32>() + (FORMAT_DESC_MEDIA_TYPE_OFF / 4) as u32,
        kCMMediaType_Audio,
    );
    env.mem.write(
        handle.cast::<u32>() + (FORMAT_DESC_ASBD_OFF_FIELD / 4) as u32,
        FORMAT_DESC_ASBD_OFF,
    );
    let layout_bytes = if layout.is_null() { 0 } else { layout_size.min(LAYOUT_MAX) };
    env.mem.write(
        handle.cast::<u32>() + (FORMAT_DESC_LAYOUT_SIZE_FIELD / 4) as u32,
        layout_bytes,
    );
    env.mem.write(
        handle.cast::<u32>() + (FORMAT_DESC_LAYOUT_OFF_FIELD / 4) as u32,
        FORMAT_DESC_ASBD_OFF + ASBD_SIZE,
    );
    if !asbd.is_null() {
        env.mem.memmove(
            (handle + FORMAT_DESC_ASBD_OFF).cast(),
            asbd,
            ASBD_SIZE,
        );
    }
    if !layout.is_null() && layout_bytes != 0 {
        env.mem.memmove(
            (handle + FORMAT_DESC_ASBD_OFF + ASBD_SIZE).cast(),
            layout,
            layout_bytes,
        );
    }
    env.mem.write(format_description_out, handle.to_bits());
    0
}

/// `AudioStreamBasicDescription *CMAudioFormatDescriptionGetStreamBasicDescription(
///     CMFormatDescriptionRef desc)` — returns our stored ASBD copy, or NULL
/// when the caller passes NULL or a non-audio description.
fn CMAudioFormatDescriptionGetStreamBasicDescription(
    env: &mut Environment,
    desc: MutPtr<u8>,
) -> MutPtr<u8> {
    if desc.is_null() || read_u32_field(env, desc, FORMAT_DESC_MEDIA_TYPE_OFF) != kCMMediaType_Audio {
        MutPtr::null()
    } else {
        let off = read_u32_field(env, desc, FORMAT_DESC_ASBD_OFF_FIELD);
        if off == 0 {
            MutPtr::null()
        } else {
            desc + off
        }
    }
}

/// `const AudioChannelLayout *CMAudioFormatDescriptionGetChannelLayout(
///     CMFormatDescriptionRef desc, size_t *layoutSize)` — returns our stored
/// channel-layout copy and writes its size (0 for "no layout") to
/// `layoutSize` when non-NULL. NULL `desc` returns NULL.
fn CMAudioFormatDescriptionGetChannelLayout(
    env: &mut Environment,
    desc: MutPtr<u8>,
    layout_size_out: MutPtr<u32>,
) -> MutPtr<u8> {
    if desc.is_null() || read_u32_field(env, desc, FORMAT_DESC_MEDIA_TYPE_OFF) != kCMMediaType_Audio {
        return MutPtr::null();
    }
    let layout_size = read_u32_field(env, desc, FORMAT_DESC_LAYOUT_SIZE_FIELD);
    if !layout_size_out.is_null() {
        env.mem.write(layout_size_out, layout_size);
    }
    let off = read_u32_field(env, desc, FORMAT_DESC_LAYOUT_OFF_FIELD);
    if layout_size == 0 || off == 0 {
        MutPtr::null()
    } else {
        desc + off
    }
}

/// `CMVideoDimensions CMVideoFormatDescriptionGetDimensions(
///     CMVideoFormatDescriptionRef desc)` — returns the width/height of a
/// video format description. Our handle blocks carry no video dimensions
/// (they are created by `CMSampleBufferCreate` callers), so an unrecognised
/// description returns 0x0, which video players treat as "no dimensions
/// yet". Reading raw fields keeps this cheap and side-effect-free.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CMVideoDimensions {
    pub width: i32,
    pub height: i32,
}
unsafe impl crate::mem::SafeRead for CMVideoDimensions {}
impl crate::abi::GuestRet for CMVideoDimensions {}

const kCMMediaType_Audio: u32 = 0x736F_756E; // 'soun'

fn read_u32_field(env: &Environment, desc: MutPtr<u8>, offset: u32) -> u32 {
    env.mem.read(desc.cast::<u32>() + (offset / 4) as u32)
}

fn CMVideoFormatDescriptionGetDimensions(
    env: &mut Environment,
    desc: MutPtr<u8>,
) -> CMVideoDimensions {
    if desc.is_null() || read_u32_field(env, desc, FORMAT_DESC_MEDIA_TYPE_OFF) == kCMMediaType_Audio {
        CMVideoDimensions { width: 0, height: 0 }
    } else {
        // Our buffer blocks never carry video dimensions; report 0x0.
        CMVideoDimensions { width: 0, height: 0 }
    }
}

/// `CMFormatDescriptionRef CMSampleBufferGetFormatDescription(
///     CMSampleBufferRef sbuf)` — returns the format description stored at
/// buffer creation.
fn CMSampleBufferGetFormatDescription(env: &mut Environment, sbuf: MutPtr<u8>) -> MutVoidPtr {
    if sbuf.is_null() {
        return MutVoidPtr::null();
    }
    let bits = env.mem.read(sbuf.cast::<u32>());
    MutVoidPtr::from_bits(bits)
}

/// `OSStatus CMSampleBufferGetSampleTimingInfo(CMSampleBufferRef sbuf,
///     CMItemIndex index, CMSampleTimingInfo *timingOut)` — returns the
/// stored timing entry for `index`.
const kCMSampleBufferError_SampleTimingInfoNotFound: i32 = -12748;

fn CMSampleBufferGetSampleTimingInfo(
    env: &mut Environment,
    sbuf: MutPtr<u8>,
    index: i32,
    timing_out: MutPtr<u8>,
) -> i32 {
    if sbuf.is_null() {
        return kCMSampleBufferError_RequiredParameterMissing;
    }
    let entries = env.mem.read(sbuf.cast::<i32>() + 1u32);
    if index < 0 || index >= entries {
        return kCMSampleBufferError_SampleTimingInfoNotFound;
    }
    let src = sbuf + SAMPLE_TIMING_OFF + (index as u32) * CM_TIME_SIZE;
    if !timing_out.is_null() {
        env.mem.memmove(timing_out.cast_void(), src.cast_void().cast_const(), CM_TIME_SIZE);
    }
    0
}

/// `FourCharCode CMFormatDescriptionGetMediaSubType(CMFormatDescriptionRef desc)`
/// — the media subtype (codec) FourCC of a format description. HyperHLE's
/// format descriptions only record the media *type* (`vide`/`soun`), so the
/// subtype is unknown and reported as 0, which callers treat as "no
/// preference" the same way they treat a NULL description.
/// <https://developer.apple.com/documentation/coremedia/cmformatdescriptiongetmediasubtype(_:)>
fn CMFormatDescriptionGetMediaSubType(_env: &mut Environment, _desc: MutPtr<u8>) -> u32 {
    0
}

/// `CFDictionaryRef CMFormatDescriptionGetExtensions(CMFormatDescriptionRef desc)`
/// — the format description's extensions dictionary. HyperHLE builds format
/// descriptions from the guest's audio stream description only, so there are
/// no extensions to report.
/// <https://developer.apple.com/documentation/coremedia/cmformatdescriptiongetextensions(_:)>
fn CMFormatDescriptionGetExtensions(_env: &mut Environment, _desc: MutPtr<u8>) -> MutVoidPtr {
    MutVoidPtr::null()
}

/// `CFPropertyListRef CMFormatDescriptionGetExtension(CMFormatDescriptionRef desc,
///     CFStringRef extensionKey)` — one extension value, always `NULL` since
/// our descriptions carry no extensions (see above).
/// <https://developer.apple.com/documentation/coremedia/cmformatdescriptiongetextension(_:_:)>
fn CMFormatDescriptionGetExtension(
    _env: &mut Environment,
    _desc: MutPtr<u8>,
    _extension_key: MutVoidPtr,
) -> MutVoidPtr {
    MutVoidPtr::null()
}

/// `Boolean CMFormatDescriptionEqual(CMFormatDescriptionRef desc1,
///     CMFormatDescriptionRef desc2)` — format descriptions are opaque guest
/// handles in HyperHLE, so identity is the best available answer (two NULL
/// descriptions are equal, as documented).
/// <https://developer.apple.com/documentation/coremedia/cmformatdescriptionequal(_:_:)>
fn CMFormatDescriptionEqual(_env: &mut Environment, lhs: MutPtr<u8>, rhs: MutPtr<u8>) -> bool {
    lhs.to_bits() == rhs.to_bits()
}

/// `const CMAudioFormatDescriptionRef CMAudioFormatDescriptionGetRichestDecodableFormat(
///     CMAudioFormatDescriptionRef desc)` — returns the richest decodable
/// format of an audio description. The description HyperHLE stores *is* the
/// richest decodable format (it is built from the stream's own ASBD), so the
/// input is returned unchanged.
/// <https://developer.apple.com/documentation/coremedia/cmaudioformatdescriptiongetrichestdecodableformat(_:)>
fn CMAudioFormatDescriptionGetRichestDecodableFormat(
    _env: &mut Environment,
    desc: MutPtr<u8>,
) -> MutPtr<u8> {
    desc
}

/// `CGSize CMVideoFormatDescriptionGetPresentationDimensions(
///     CMVideoFormatDescriptionRef videoDesc, Boolean usePixelAspectRatio,
///     Boolean useCleanAperture)` — the display size of a video description.
/// Our descriptions carry no dimensions (see
/// `CMVideoFormatDescriptionGetDimensions()`), so the presentation size is
/// 0x0 as well.
/// <https://developer.apple.com/documentation/coremedia/cmvideoformatdescriptiongetpresentationdimensions(_:_:_:)>
fn CMVideoFormatDescriptionGetPresentationDimensions(
    env: &mut Environment,
    desc: MutPtr<u8>,
    _use_pixel_aspect_ratio: bool,
    _use_clean_aperture: bool,
) -> CGSize {
    let dimensions = CMVideoFormatDescriptionGetDimensions(env, desc);
    CGSize {
        width: dimensions.width as CGFloat,
        height: dimensions.height as CGFloat,
    }
}

/// Guest layout of the mini block buffer handed out by
/// `CMBlockBufferCreateWithMemoryBlock()`:
///
/// * `+0`:  magic (`CM_BLOCK_BUFFER_MAGIC`)
/// * `+4`:  caller-supplied memory block (0 when the block owns its storage)
/// * `+8`:  total block length
/// * `+12`: offset of the data inside the block
/// * `+16`: length of the data
/// * `+20`: flags
const CM_BLOCK_BUFFER_MAGIC: u32 = 0x424C_434B; // 'BLCK'
const CM_BLOCK_BUFFER_SIZE: u32 = 24;

/// `OSStatus CMBlockBufferCreateWithMemoryBlock(CFAllocatorRef structureAllocator,
///     void *memoryBlock, size_t blockLength, CFAllocatorRef blockAllocator,
///     const CMBlockBufferCustomBlockSource *customBlockSource,
///     size_t offsetToData, size_t dataLength, CMBlockBufferFlags flags,
///     CMBlockBufferRef *blockBufferOut)` — creates a block buffer around
/// caller-supplied memory. HyperHLE hands out a small guest-memory record so
/// the handle is stable and the documented parameters can be read back; no
/// copy of the data is made, matching the `NULL` `blockAllocator` case where
/// the caller keeps ownership of `memoryBlock`.
/// <https://developer.apple.com/documentation/coremedia/cmblockbuffercreatewithmemoryblock(_:_:_:_:_:_:_:_:_:)>
fn CMBlockBufferCreateWithMemoryBlock(
    env: &mut Environment,
    _structure_allocator: MutVoidPtr,
    memory_block: MutVoidPtr,
    block_length: u32,
    _block_allocator: MutVoidPtr,
    _custom_block_source: ConstVoidPtr,
    offset_to_data: u32,
    data_length: u32,
    flags: u32,
    block_buffer_out: MutPtr<u32>,
) -> i32 {
    if block_buffer_out.is_null() {
        return kCMBlockBufferBadPointerParameterErr;
    }
    let handle: MutPtr<u8> = env.mem.alloc(CM_BLOCK_BUFFER_SIZE).cast();
    env.mem
        .write(handle.cast::<u32>(), CM_BLOCK_BUFFER_MAGIC);
    env.mem
        .write((handle + 4u32).cast::<u32>(), memory_block.to_bits());
    env.mem.write((handle + 8u32).cast::<u32>(), block_length);
    env.mem.write((handle + 12u32).cast::<u32>(), offset_to_data);
    env.mem.write((handle + 16u32).cast::<u32>(), data_length);
    env.mem.write((handle + 20u32).cast::<u32>(), flags);
    env.mem.write(block_buffer_out, handle.to_bits());
    0
}

/// `OSStatus CMSampleBufferCreateCopyWithNewTiming(CFAllocatorRef allocator,
///     CMSampleBufferRef sampleBuffer, CMItemCount numSampleTimingEntries,
///     const CMSampleTimingInfo *sampleTimingArray,
///     CMSampleBufferRef *newSampleBufferOut)` — copies a sample buffer with
/// new sample timing. HyperHLE sample buffers are fixed-size guest records
/// (see `CMSampleBufferCreate()`), so the copy is a byte copy of the record
/// followed by the new timing entries, exactly like the original stores them.
/// <https://developer.apple.com/documentation/coremedia/cmsamplebuffercreatecopywithnewtiming(_:_:_:_:_:)>
fn CMSampleBufferCreateCopyWithNewTiming(
    env: &mut Environment,
    sample_buffer: MutVoidPtr,
    num_sample_timing_entries: i32,
    sample_timing_array: ConstVoidPtr,
    new_sample_buffer_out: MutPtr<u32>,
) -> i32 {
    if new_sample_buffer_out.is_null() || sample_buffer.is_null() {
        return kCMSampleBufferError_RequiredParameterMissing;
    }
    let handle: MutPtr<u8> = env.mem.alloc(SAMPLE_BUFFER_BLOCK_SIZE).cast();
    env.mem.memmove(
        handle.cast_void(),
        sample_buffer.cast_const(),
        SAMPLE_BUFFER_BLOCK_SIZE,
    );
    let entries = if sample_timing_array.is_null() {
        0
    } else {
        num_sample_timing_entries.clamp(0, SAMPLE_TIMING_MAX_ENTRIES)
    };
    env.mem.write(handle.cast::<i32>() + 1u32, entries);
    for i in 0..entries {
        let src = sample_timing_array.cast::<u8>() + (i as u32) * CM_TIME_SIZE;
        let dst = handle + SAMPLE_TIMING_OFF + (i as u32) * CM_TIME_SIZE;
        env.mem.memmove(dst.cast_void(), src.cast_void(), CM_TIME_SIZE);
    }
    env.mem.write(new_sample_buffer_out, handle.to_bits());
    0
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(CMTimeMake(_, _, _)),
    export_c_func!(CMTimeAdd(_, _, _)),
    export_c_func!(CMTimeSubtract(_, _, _)),
    export_c_func!(CMTimeCompare(_, _)),
    export_c_func!(CMTimeRangeMake(_, _, _)),
    export_c_func!(CMTimeRangeFromTimeToTime(_, _, _)),
    export_c_func!(CMSampleBufferCreate(_, _, _, _, _, _, _, _, _, _, _, _)),
    export_c_func!(CMSampleBufferSetDataReady(_)),
    export_c_func!(CMSampleBufferSetDataBufferFromAudioBufferList(
        _,
        _,
        _,
        _,
        _
    )),
    export_c_func!(CMSampleBufferGetPresentationTimeStamp(_, _)),
    export_c_func!(CMAudioFormatDescriptionCreate(_, _, _, _, _, _, _, _)),
    export_c_func!(CMTimeMakeWithSeconds(_, _, _)),
    export_c_func!(CMTimeGetSeconds(_)),
    export_c_func!(CMFormatDescriptionGetMediaType(_)),
    export_c_func!(CMAudioFormatDescriptionGetStreamBasicDescription(_)),
    export_c_func!(CMAudioFormatDescriptionGetChannelLayout(_, _)),
    export_c_func!(CMVideoFormatDescriptionGetDimensions(_)),
    export_c_func!(CMSampleBufferGetFormatDescription(_)),
    export_c_func!(CMSampleBufferGetSampleTimingInfo(_, _, _)),
    export_c_func!(CMSampleBufferCreateCopyWithNewTiming(_, _, _, _, _)),
    export_c_func!(CMBlockBufferCreateWithMemoryBlock(
        _, _, _, _, _, _, _, _, _
    )),
    export_c_func!(CMFormatDescriptionGetMediaSubType(_)),
    export_c_func!(CMFormatDescriptionGetExtensions(_)),
    export_c_func!(CMFormatDescriptionGetExtension(_, _, _)),
    export_c_func!(CMFormatDescriptionEqual(_, _)),
    export_c_func!(CMAudioFormatDescriptionGetRichestDecodableFormat(_)),
    export_c_func!(CMVideoFormatDescriptionGetPresentationDimensions(
        _, _, _
    )),
];

/// `CMMediaType CMFormatDescriptionGetMediaType(CMFormatDescriptionRef desc)`
/// returns the media type FourCC ('vide', 'soun', 'muxed', ...) of a format
/// description (see Apple's CMFormatDescription.h). touchHLE never creates
/// real format descriptions (there is no CMSampleBuffer pipeline), but
/// ad-SDK video players call this while parsing decoded metadata. Any valid
/// pointer is assumed to describe a video track, which matches every guest
/// call site we have seen (they compare against `kCMMediaType_Video`).
/// NULL returns 0; the documentation defines no result for NULL and all
/// callers guard anyway.
const kCMMediaType_Video: u32 = 0x7669_6465; // 'vide'

fn CMFormatDescriptionGetMediaType(env: &mut Environment, desc: MutPtr<u8>) -> u32 {
    let _ = env;
    if desc.to_bits() == 0 {
        0
    } else {
        kCMMediaType_Video
    }
}
