/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Stub for `VideoToolbox.framework/VideoToolbox`.
//!
//! On iOS, VideoToolbox provides hardware H.264 decoding
//! (`VTDecompressionSessionCreate` and friends) and the `VTFrameSilo`
//! helpers for image sequences. Apps that link it usually use it for video
//! playback or for encoding captured frames; neither works in this emulator,
//! which decodes H.264 in software through the bundled OpenH264 decoder.
//!
//! Registering the dylib with no exports suppresses the
//! `app binary depends on unimplemented or missing dylib` warning at startup.
//! Weakly-linked symbol lookups then return `NULL`, which is what a guest
//! checking for video support expects, and any direct call into the framework
//! is reported once by the unimplemented-function path.

use crate::dyld::{export_c_func, FunctionExports, HostDylib};
use crate::mem::MutVoidPtr;
use crate::Environment;

/// `OSStatus` returned when no decoder is available for the requested format
/// (`VideoToolbox/VTErrors.h`). HyperHLE has no hardware decoder; H.264 is
/// decoded in software, so a `VTDecompressionSession` can never produce
/// frames and the decode entry points must fail cleanly instead of blocking
/// or claiming success.
const kVTDecoderNotAvailableNowErr: i32 = -12906;

/// `OSStatus VTDecompressionSessionDecodeFrame(VTDecompressionSessionRef session,
///     CMSampleBufferRef sampleBuffer, VTDecodeFrameFlags decodeFlags,
///     void *sourceFrameRefCon, VTDecodeInfoFlags *infoFlagsOut)` — submits
/// one compressed frame for decoding. Without a hardware decoder the frame
/// cannot be decoded, so the call reports
/// `kVTVideoDecoderNotAvailableNowErr`; callers fall back to their software
/// path (or to `AVPlayer`, which decodes through OpenH264).
/// <https://developer.apple.com/documentation/videotoolbox/1509625-vtdecompressionsessiondecodefram>
fn VTDecompressionSessionDecodeFrame(
    _env: &mut Environment,
    _session: MutVoidPtr,
    _sample_buffer: MutVoidPtr,
    _decode_flags: u32,
    _source_frame_ref_con: MutVoidPtr,
    _info_flags_out: MutVoidPtr,
) -> i32 {
    log_dbg!("VTDecompressionSessionDecodeFrame: no hardware decoder; reporting failure");
    kVTDecoderNotAvailableNowErr
}

/// `OSStatus VTDecompressionSessionDecodeFrameWithOutputHandler(
///     VTDecompressionSessionRef session, CMSampleBufferRef sampleBuffer,
///     VTDecodeFrameFlags decodeFlags, VTDecodeInfoFlags *infoFlagsOut,
///     VTDecompressionOutputHandler outputHandler)` — the block-based variant
/// of `VTDecompressionSessionDecodeFrame()`; the handler is never invoked
/// because no frame is produced.
/// <https://developer.apple.com/documentation/videotoolbox/1509625-vtdecompressionsessiondecodeframe>
fn VTDecompressionSessionDecodeFrameWithOutputHandler(
    _env: &mut Environment,
    _session: MutVoidPtr,
    _sample_buffer: MutVoidPtr,
    _decode_flags: u32,
    _info_flags_out: MutVoidPtr,
    _output_handler: MutVoidPtr,
) -> i32 {
    log_dbg!(
        "VTDecompressionSessionDecodeFrameWithOutputHandler: no hardware decoder; reporting failure"
    );
    kVTDecoderNotAvailableNowErr
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(VTDecompressionSessionDecodeFrame(_, _, _, _, _, _)),
    export_c_func!(VTDecompressionSessionDecodeFrameWithOutputHandler(
        _, _, _, _, _, _
    )),
];

pub const DYLIB: HostDylib = HostDylib {
    path: "/System/Library/Frameworks/VideoToolbox.framework/VideoToolbox",
    aliases: &[],
    class_exports: &[],
    constant_exports: &[],
    function_exports: &[FUNCTIONS],
};
