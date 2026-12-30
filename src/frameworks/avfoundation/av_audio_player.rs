/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//!
//! AVAudioPlayer
//!
//! Implemented using Audio Queue Services based on [the PlayingAudio example](https://developer.apple.com/library/archive/documentation/MusicAudio/Conceptual/AudioQueueProgrammingGuide/AQPlayback/PlayingAudio.html)

use crate::audio::mic;
use crate::dyld::HostFunction;
use crate::frameworks::audio_toolbox::audio_converter::{
    convert_pcm, pcm_shape_from_asbd, PcmShape,
};
use crate::frameworks::audio_toolbox::audio_file::{
    self, kAudioFileCAFType, kAudioFilePropertyDataFormat, kAudioFilePropertyPacketSizeUpperBound,
    kAudioFileReadPermission, kAudioFileWaveType, AudioFileClose, AudioFileCreateWithURL,
    AudioFileGetProperty, AudioFileHostObject, AudioFileID, open_url_for_host, AudioFileReadPackets,
    AudioFileTypeID, AudioFileWriteBytes,
};
use crate::frameworks::audio_toolbox::audio_queue::{
    decode_buffer, kAudioQueueParam_Pan, kAudioQueueParam_Volume, AudioQueueAllocateBuffer,
    AudioQueueBufferRef, AudioQueueDispose, AudioQueueEnqueueBuffer, AudioQueueGetParameter,
    AudioQueueNewOutput, AudioQueueOutputCallback, AudioQueuePause, AudioQueueRef,
    AudioQueueSetParameter, AudioQueueStart, AudioQueueStop,
};
use crate::frameworks::carbon_core::eofErr;
use crate::frameworks::core_audio_types::{
    fourcc, kAudioFormatFlagIsBigEndian, kAudioFormatFlagIsFloat, kAudioFormatFlagIsPacked,
    kAudioFormatFlagIsSignedInteger, kAudioFormatLinearPCM, AudioStreamBasicDescription,
};
use crate::frameworks::core_foundation::cf_run_loop::kCFRunLoopCommonModes;
use crate::frameworks::foundation::ns_error::NSOSStatusErrorDomain;
use crate::frameworks::foundation::ns_url::to_rust_path;
use crate::frameworks::foundation::{ns_string, NSInteger, NSTimeInterval, NSUInteger};
use crate::mem::{guest_size_of, ConstVoidPtr, GuestUSize, MutPtr, MutVoidPtr, Ptr};
use crate::objc::{
    autorelease, id, msg, msg_class, nil, release, retain, Class, ClassExports, HostObject,
    NSZonePtr,
};
use crate::objc_classes;
use crate::Environment;

const kNumberBuffers: usize = 3;

struct AVAudioRecorderHostObject {
    url: id,
    settings: id,
    is_recording: bool,
    metering_enabled: bool,
    /// Weak reference, like in AVFoundation.
    delegate: id,
    requested_format: Option<AudioStreamBasicDescription>,
    /// Open from `prepareToRecord`/`record` until `stop`, also while paused.
    audio_file_id: Option<AudioFileID>,
    write_offset: u64,
    /// `write_offset` at which `recordForDuration:` ends.
    limit: Option<u64>,
    /// Position in the shared host capture stream (see `crate::audio::mic`).
    mic_cursor: u64,
    average_power: f32,
    peak_power: f32,
}
impl Default for AVAudioRecorderHostObject {
    fn default() -> Self {
        AVAudioRecorderHostObject {
            url: nil,
            settings: nil,
            is_recording: false,
            metering_enabled: false,
            delegate: nil,
            requested_format: None,
            audio_file_id: None,
            write_offset: 0,
            limit: None,
            mic_cursor: 0,
            average_power: -160.0,
            peak_power: -160.0,
        }
    }
}
impl HostObject for AVAudioRecorderHostObject {}

/// Weak references; `-[AVAudioRecorder dealloc]` removes them.
#[derive(Default)]
pub struct RecorderState {
    recording: Vec<id>,
    /// Stopped, but the delegate hasn't been told yet.
    finished: Vec<id>,
}
impl RecorderState {
    fn get(env: &mut Environment) -> &mut Self {
        &mut env.framework_state.avfoundation.av_audio_recorder
    }
}

#[derive(Default)]
struct AVAudioPlayerHostObject {
    audio_file_url: id,
    output_callback: AudioQueueOutputCallback,
    audio_file_id: Option<AudioFileID>,
    audio_desc: Option<AudioStreamBasicDescription>,
    audio_queue: Option<AudioQueueRef>,
    audio_queue_buffers: Option<MutPtr<AudioQueueBufferRef>>,
    num_packets_to_read: u32,
    current_packet: i64,
    set_current_time: NSTimeInterval,
    volume: f32,
    /// Stereo pan; matches `AVAudioPlayer.pan` from `AVAudioPlayer.h`.
    /// Range -1.0 (full left) … 1.0 (full right). Default 0.0.
    pan: f32,
    is_playing: bool,
    is_paused: bool,
    did_finish: bool,
    num_of_loops: NSInteger,
    delegate: id,
    metering_enabled: bool,
    average_power: Vec<f32>,
    peak_power: Vec<f32>,
}
impl HostObject for AVAudioPlayerHostObject {}

fn recorder_setting(env: &mut Environment, settings: id, key: &'static str) -> id {
    if settings == nil {
        return nil;
    }
    let key = ns_string::get_static_str(env, key);
    msg![env; settings objectForKey:key]
}

fn recorder_format_from_settings(
    env: &mut Environment,
    settings: id,
) -> Option<AudioStreamBasicDescription> {
    let format_value = recorder_setting(env, settings, "AVFormatIDKey");
    let format_id = if format_value == nil {
        kAudioFormatLinearPCM
    } else {
        msg![env; format_value unsignedIntValue]
    };
    if format_id != kAudioFormatLinearPCM {
        return None;
    }

    let sample_rate_value = recorder_setting(env, settings, "AVSampleRateKey");
    let sample_rate: f64 = if sample_rate_value == nil {
        44100.0
    } else {
        msg![env; sample_rate_value doubleValue]
    };
    let channel_value = recorder_setting(env, settings, "AVNumberOfChannelsKey");
    let channels: u32 = if channel_value == nil {
        1
    } else {
        msg![env; channel_value unsignedIntValue]
    };
    let bit_depth_value = recorder_setting(env, settings, "AVLinearPCMBitDepthKey");
    let bits: u32 = if bit_depth_value == nil {
        16
    } else {
        msg![env; bit_depth_value unsignedIntValue]
    };
    let float_value = recorder_setting(env, settings, "AVLinearPCMIsFloatKey");
    let is_float = float_value != nil && msg![env; float_value boolValue];
    let big_endian_value = recorder_setting(env, settings, "AVLinearPCMIsBigEndianKey");
    let is_big_endian = big_endian_value != nil && msg![env; big_endian_value boolValue];

    if !sample_rate.is_finite()
        || sample_rate <= 0.0
        || channels == 0
        || channels > 8
        || !matches!(bits, 16 | 24 | 32)
        || (is_float && bits != 32)
    {
        return None;
    }
    let bytes_per_frame = channels.checked_mul(bits / 8)?;
    let format_flags = kAudioFormatFlagIsPacked
        | if is_float {
            kAudioFormatFlagIsFloat
        } else {
            kAudioFormatFlagIsSignedInteger
        }
        | if is_big_endian {
            kAudioFormatFlagIsBigEndian
        } else {
            0
        };
    Some(AudioStreamBasicDescription {
        sample_rate,
        format_id: kAudioFormatLinearPCM,
        format_flags,
        bytes_per_packet: bytes_per_frame,
        frames_per_packet: 1,
        bytes_per_frame,
        channels_per_frame: channels,
        bits_per_channel: bits,
        _reserved: 0,
    })
}

fn pcm_meter_levels(
    pcm: &[u8],
    channels: usize,
    bits_per_sample: u32,
) -> Option<(Vec<f32>, Vec<f32>)> {
    if channels == 0 || !matches!(bits_per_sample, 8 | 16) {
        return None;
    }
    let bytes_per_sample = (bits_per_sample / 8) as usize;
    let frame_size = channels.checked_mul(bytes_per_sample)?;
    let frames = pcm.len() / frame_size;
    if frames == 0 {
        return None;
    }
    let mut sums = vec![0.0f64; channels];
    let mut peaks = vec![0.0f64; channels];
    for frame in pcm.chunks_exact(frame_size) {
        for channel in 0..channels {
            let offset = channel * bytes_per_sample;
            let sample = if bits_per_sample == 8 {
                (frame[offset] as i32 - 128) * 256
            } else {
                i16::from_le_bytes([frame[offset], frame[offset + 1]]) as i32
            };
            let magnitude = sample.abs() as f64;
            sums[channel] += magnitude * magnitude;
            peaks[channel] = peaks[channel].max(magnitude);
        }
    }
    let to_db = |magnitude: f64| {
        if magnitude <= 0.0 {
            -160.0
        } else {
            (20.0 * (magnitude / 32768.0).log10()).clamp(-160.0, 0.0) as f32
        }
    };
    let average_power = sums
        .into_iter()
        .map(|sum| to_db((sum / frames as f64).sqrt()))
        .collect();
    let peak_power = peaks.into_iter().map(to_db).collect();
    Some((average_power, peak_power))
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);
@implementation AVAudioPlayer: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let symb = "__touchHLE_AVAudioPlayerOutputBufferHelper";
    let hf: HostFunction = &(_touchHLE_AVAudioPlayerOutputBufferHelper as fn(&mut Environment, _, _, _) -> _);
    let callback = env
        .dyld
        .create_guest_function(&mut env.mem, symb, hf);
    let host_object = Box::new(AVAudioPlayerHostObject {
        audio_file_url: nil,
        output_callback: callback,
        audio_file_id: None,
        audio_desc: None,
        audio_queue: None,
        audio_queue_buffers: None,
        num_packets_to_read: 0,
        current_packet: 0,
        set_current_time: 0.0,
        volume: 1.0,
        pan: 0.0,
        is_playing: false,
        is_paused: false,
        did_finish: false,
        num_of_loops: 0,
        delegate: nil,
        metering_enabled: false,
        average_power: Vec::new(),
        peak_power: Vec::new(),
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithContentsOfURL:(id)url
                      error:(MutPtr<id>)outError {
    let path: id = msg![env; url path];
    let path_str = ns_string::to_rust_string(env, path);
    log!("[(AVAudioPlayer*){:?} initWithContentsOfURL:{:?} {} outError:{:?}]", this, url, path_str, outError);

    retain(env, url);
    env.objc.borrow_mut::<AVAudioPlayerHostObject>(this).audio_file_url = url;
    let tmp_afi_ptr: MutPtr<AudioFileID> = env.mem.alloc(guest_size_of::<AudioFileID>()).cast();
    let status = open_url_for_host(env, url, kAudioFileReadPermission, 0, tmp_afi_ptr) as NSInteger;
    let audio_file_id = if status == 0 {
        Some(env.mem.read(tmp_afi_ptr))
    } else {
        None
    };
    env.mem.free(tmp_afi_ptr.cast());
    if status != 0 {
        log!("Audio: AVAudioPlayer initWithContentsOfURL failed with OSStatus {}", status);
        if !outError.is_null() {
            let domain = ns_string::get_static_str(env, NSOSStatusErrorDomain);
            let error = msg_class![env; NSError alloc];
            let error = msg![env; error initWithDomain:domain code:status userInfo:nil];
            autorelease(env, error);
            env.mem.write(outError, error);
        }
        release(env, this);
        return nil;
    }
    env.objc.borrow_mut::<AVAudioPlayerHostObject>(this).audio_file_id = audio_file_id;

    // On success, explicitly clear *outError. Sloppy callers — e.g. old
    // ObjectAL's `-[OALAudioTrack preloadUrl:seekTime:]`, which declares
    // `NSError* error;` uninitialised and then tests `nil != error` —
    // would otherwise read stack garbage, conclude the load failed and
    // log `[error localizedDescription]` as `(null)` while dropping the
    // perfectly good player. Apple's own implementations tolerate such
    // callers in practice; writing nil keeps them working.
    if !outError.is_null() {
        env.mem.write(outError, nil);
    }
    populate_audio_desc(env, this);

    this
}

- (id)initWithData:(id)data error:(MutPtr<id>)outError {
    log_dbg!("[(AVAudioPlayer*){:?} initWithData:{:?} outError:{:?}]", this, data, outError);

    assert_eq!(env.objc.borrow::<AVAudioPlayerHostObject>(this).audio_file_url, nil);

    let bytes: ConstVoidPtr = msg![env; data bytes];
    let length: NSUInteger = msg![env; data length];
    let data_vec = env.mem.bytes_at(bytes.cast(), length as GuestUSize).to_vec();

    init_with_audio_bytes(env, this, data_vec, outError)
}

- (())setDelegate:(id)delegate {
    log_dbg!("[(AVAudioPlayer*){:?} setDelegate:{:?}]", this, delegate);
    env.objc.borrow_mut::<AVAudioPlayerHostObject>(this).delegate = delegate;
}

- (id)delegate {
    env.objc.borrow::<AVAudioPlayerHostObject>(this).delegate
}

- (())setMeteringEnabled:(bool)enabled {
    let host = env.objc.borrow_mut::<AVAudioPlayerHostObject>(this);
    host.metering_enabled = enabled;
    if !enabled {
        host.average_power.clear();
        host.peak_power.clear();
    }
}

- (bool)isMeteringEnabled {
    env.objc.borrow::<AVAudioPlayerHostObject>(this).metering_enabled
}

- (f32)volume {
    let aq_ref = env.objc.borrow_mut::<AVAudioPlayerHostObject>(this).audio_queue;
    if aq_ref.is_none() {
        return env.objc.borrow_mut::<AVAudioPlayerHostObject>(this).volume;
    }

    let tmp: MutPtr<f32> = env.mem.alloc(guest_size_of::<f32>()).cast();
    let status = AudioQueueGetParameter(env, aq_ref.unwrap(), kAudioQueueParam_Volume, tmp);
    assert_eq!(status, 0);
    let res = env.mem.read(tmp);
    env.mem.free(tmp.cast());
    res
}

- (())setVolume:(f32)volume {
    let host_object = env.objc.borrow_mut::<AVAudioPlayerHostObject>(this);
    host_object.volume = volume;
    if let Some(aq_ref) = host_object.audio_queue {
        let status = AudioQueueSetParameter(env, aq_ref, kAudioQueueParam_Volume, volume);
        assert_eq!(status, 0);
    }
}

// `AVAudioPlayer.pan` (iOS 4.0+) — stereo panning. Apple documents the
// range as -1.0 (full left) to 1.0 (full right) with 0.0 centered.
// <https://developer.apple.com/documentation/avfaudio/avaudioplayer/1387672-pan>
- (f32)pan {
    let host_object = env.objc.borrow::<AVAudioPlayerHostObject>(this);
    let aq_ref = host_object.audio_queue;
    if aq_ref.is_none() {
        return host_object.pan;
    }
    let tmp: MutPtr<f32> = env.mem.alloc(guest_size_of::<f32>()).cast();
    let status = AudioQueueGetParameter(env, aq_ref.unwrap(), kAudioQueueParam_Pan, tmp);
    assert_eq!(status, 0);
    let res = env.mem.read(tmp);
    env.mem.free(tmp.cast());
    res
}

- (())setPan:(f32)pan {
    let pan = pan.clamp(-1.0, 1.0);
    let host_object = env.objc.borrow_mut::<AVAudioPlayerHostObject>(this);
    host_object.pan = pan;
    if let Some(aq_ref) = host_object.audio_queue {
        let status = AudioQueueSetParameter(env, aq_ref, kAudioQueueParam_Pan, pan);
        assert_eq!(status, 0);
    }
}

// Apple declares prepareToPlay as BOOL, not void. A caller may use the
// result to decide whether it should play or fall back to another decoder.
- (bool)prepareToPlay {
    let (audio_queue, audio_file_id) = {
        let host = env.objc.borrow::<AVAudioPlayerHostObject>(this);
        (host.audio_queue, host.audio_file_id)
    };
    if audio_queue.is_some() {
        return true;
    }
    let Some(audio_file_id) = audio_file_id else {
        log!("Audio: AVAudioPlayer {:?} prepareToPlay failed: no audio file", this);
        return false;
    };
    let callback = env.objc.borrow::<AVAudioPlayerHostObject>(this).output_callback;

    let size = guest_size_of::<AudioStreamBasicDescription>();
    let tmp_size_ptr = env.mem.alloc_and_write(size);
    let tmp_data_ptr: MutPtr<AudioStreamBasicDescription> = env.mem.alloc(size).cast();
    let status = AudioFileGetProperty(
        env, audio_file_id, kAudioFilePropertyDataFormat, tmp_size_ptr, tmp_data_ptr.cast()
    );
    if status != 0 || env.mem.read(tmp_size_ptr) != size {
        log!("Audio: AVAudioPlayer prepareToPlay: AudioFileGetProperty format failed ({})", status);
        env.mem.free(tmp_size_ptr.cast());
        env.mem.free(tmp_data_ptr.cast());
        return false;
    }
    let audio_desc = env.mem.read(tmp_data_ptr);
    env.objc.borrow_mut::<AVAudioPlayerHostObject>(this).audio_desc = Some(audio_desc);

    let size = guest_size_of::<u32>();
    env.mem.write(tmp_size_ptr, size);
    let prop_size_ptr: MutPtr<u32> = env.mem.alloc(size).cast();
    let status = AudioFileGetProperty(
        env, audio_file_id, kAudioFilePropertyPacketSizeUpperBound, tmp_size_ptr, prop_size_ptr.cast()
    );
    let prop_size = if status == 0 && env.mem.read(tmp_size_ptr) == size {
        env.mem.read(prop_size_ptr)
    } else {
        log!("Audio: AVAudioPlayer prepareToPlay: packet size query failed ({})", status);
        audio_desc.bytes_per_packet
    };
    env.mem.free(prop_size_ptr.cast());
    env.mem.free(tmp_size_ptr.cast());

    let aq_ref_ptr: MutPtr<AudioQueueRef> = env.mem.alloc(guest_size_of::<AudioQueueRef>()).cast();
    let common_modes = ns_string::get_static_str(env, kCFRunLoopCommonModes);
    let status = AudioQueueNewOutput(
        env, tmp_data_ptr.cast_const(), callback, this.cast(),
        Ptr::null(), common_modes, 0, aq_ref_ptr
    );
    env.mem.free(tmp_data_ptr.cast());
    if status != 0 {
        log!("Audio: AVAudioPlayer prepareToPlay: AudioQueueNewOutput failed ({})", status);
        env.mem.free(aq_ref_ptr.cast());
        return false;
    }
    let aq_ref = env.mem.read(aq_ref_ptr);
    env.mem.free(aq_ref_ptr.cast());
    env.objc.borrow_mut::<AVAudioPlayerHostObject>(this).audio_queue = Some(aq_ref);

    let volume = env.objc.borrow::<AVAudioPlayerHostObject>(this).volume;
    () = msg![env; this setVolume:volume];
    let pan = env.objc.borrow::<AVAudioPlayerHostObject>(this).pan;
    () = msg![env; this setPan:pan];
    let set_current_time = env.objc.borrow::<AVAudioPlayerHostObject>(this).set_current_time;
    () = msg![env; this setCurrentTime:set_current_time];

    let (buffer_byte_size, num_packets_to_read) = derive_buffer_size(audio_desc, prop_size, 0.5);
    env.objc.borrow_mut::<AVAudioPlayerHostObject>(this).num_packets_to_read = num_packets_to_read;
    let buffers: MutPtr<AudioQueueBufferRef> = env.mem.alloc(kNumberBuffers as GuestUSize * guest_size_of::<AudioQueueBufferRef>()).cast();
    env.objc.borrow_mut::<AVAudioPlayerHostObject>(this).audio_queue_buffers = Some(buffers);
    for i in 0..kNumberBuffers {
        let status = AudioQueueAllocateBuffer(env, aq_ref, buffer_byte_size, buffers + i as u32);
        if status != 0 {
            log!("Audio: AVAudioPlayer prepareToPlay: AudioQueueAllocateBuffer failed ({})", status);
            () = msg![env; this stop];
            return false;
        }
    }

    env.objc.borrow_mut::<AVAudioPlayerHostObject>(this).is_playing = true;
    for i in 0..kNumberBuffers {
        _touchHLE_AVAudioPlayerOutputBufferHelper(env, this.cast(), aq_ref, env.mem.read(buffers + i as u32));
    }
    env.objc.borrow_mut::<AVAudioPlayerHostObject>(this).is_playing = false;
    log_dbg!("Audio: AVAudioPlayer {:?} prepared format {:?}, queue {:?}", this, audio_desc, aq_ref);
    true
}

- (bool)isPlaying {
    env.objc.borrow::<AVAudioPlayerHostObject>(this).is_playing
}

- (bool)play {
    log!("[(AVAudioPlayer*){:?} play]", this);
    let needs_reprepare = {
        let host = env.objc.borrow::<AVAudioPlayerHostObject>(this);
        host.did_finish && host.audio_queue.is_some()
    };
    if needs_reprepare {
        () = msg![env; this stop];
    }
    let prepared: bool = msg![env; this prepareToPlay];
    if !prepared {
        return false;
    }
    // If `prepareToPlay` couldn't set up an audio queue (e.g. because the
    // player was already deallocated and the host object is now missing,
    // making every borrow_mut return a phantom AVAudioPlayerHostObject
    // whose audio_queue is None), don't panic — just return NO like the
    // real AVAudioPlayer does when playback can't start.
    let Some(aq_ref) = env.objc.borrow_mut::<AVAudioPlayerHostObject>(this).audio_queue else {
        log!(
            "Warning: [(AVAudioPlayer*){:?} play] could not start: \
             prepareToPlay produced no audio queue (the player has \
             likely been deallocated); returning NO.",
            this
        );
        return false;
    };
    {
        let host = env.objc.borrow_mut::<AVAudioPlayerHostObject>(this);
        host.is_playing = true;
        host.is_paused = false;
        host.did_finish = false;
    }
    let status = AudioQueueStart(env, aq_ref, Ptr::null());
    if status != 0 {
        log!(
            "Warning: AudioQueueStart for {:?} failed with status {}; returning NO.",
            this, status
        );
        env.objc.borrow_mut::<AVAudioPlayerHostObject>(this).is_playing = false;
        return false;
    }
    true
}

- (())pause {
    let host = env.objc.borrow_mut::<AVAudioPlayerHostObject>(this);
    host.is_playing = false;
    host.is_paused = true;
    if let Some(aq_ref) = host.audio_queue {
        AudioQueuePause(env, aq_ref);
    }
}

- (())stop {
    let &mut AVAudioPlayerHostObject {
        audio_queue,
        audio_queue_buffers,
        ..
    } = env.objc.borrow_mut::<AVAudioPlayerHostObject>(this);
    if audio_queue.is_none() {
        return;
    }
    AudioQueueDispose(env, audio_queue.unwrap(), true);
    if let Some(buffers) = audio_queue_buffers {
        env.mem.free(buffers.cast());
    }
    let &AVAudioPlayerHostObject {
        audio_file_url,
        output_callback,
        num_of_loops,
        audio_file_id,
        audio_desc,
        volume,
        pan,
        delegate,
        metering_enabled,
        ..
    } = env.objc.borrow(this);
    *env.objc.borrow_mut::<AVAudioPlayerHostObject>(this) = AVAudioPlayerHostObject {
        audio_file_url,
        output_callback,
        num_of_loops,
        audio_file_id,
        audio_desc,
        audio_queue: None,
        audio_queue_buffers: None,
        num_packets_to_read: 0,
        current_packet: 0,
        set_current_time: 0.0,
        volume,
        pan,
        is_playing: false,
        is_paused: false,
        did_finish: false,
        delegate,
        metering_enabled,
        average_power: Vec::new(),
        peak_power: Vec::new(),
    };
}

- (())setNumberOfLoops:(NSInteger)numberOfLoops {
    log_dbg!("[(AVAudioPlayer *) {:?} setNumberOfLoops:{:?}]", this, numberOfLoops);
    env.objc.borrow_mut::<AVAudioPlayerHostObject>(this).num_of_loops = numberOfLoops;
}

- (())dealloc {
    () = msg![env; this stop];
    let &AVAudioPlayerHostObject {audio_file_url, audio_file_id, ..} = env.objc.borrow(this);
    release(env, audio_file_url);
    if let Some(audio_file_id) = audio_file_id {
        AudioFileClose(env, audio_file_id);
    }
    env.objc.dealloc_object(this, &mut env.mem)
}

- (NSTimeInterval)currentTime {
    let host_object = env.objc.borrow::<AVAudioPlayerHostObject>(this);
    let current_time = if let Some(audio_desc) = host_object.audio_desc {
        let current_frame = (host_object.current_packet as f64) * (audio_desc.frames_per_packet as f64);
        current_frame / audio_desc.sample_rate
    } else {
        0.0
    };
    log_dbg!("[(AVAudioPlayer *) {:?} currentTime] -> {:?}", this, current_time);
    current_time
}

- (NSTimeInterval)deviceCurrentTime {
    env.guest_clock
        .now()
        .duration_since(env.startup_time)
        .as_secs_f64()
}

- (())setCurrentTime:(NSTimeInterval)currentTime {
    let host_object = env.objc.borrow_mut::<AVAudioPlayerHostObject>(this);
    host_object.set_current_time = currentTime;
    if let (Some(audio_desc), Some(audio_file_id)) = (host_object.audio_desc, host_object.audio_file_id) {

        let target_host_obj = audio_file::State::get(&mut env.framework_state)
            .audio_files
            .get(&audio_file_id)
            .unwrap();

        let total_packets = match target_host_obj {
            AudioFileHostObject::Real(af) => af.packet_count(),
            AudioFileHostObject::Dummy { packet_count, .. } => *packet_count,
            AudioFileHostObject::Writable { format, ref data, .. } => {
                let bpp = format.bytes_per_packet;
                if bpp > 0 { data.len() as u64 / bpp as u64 } else { 0 }
            }
        };

        let total_frames = total_packets * audio_desc.frames_per_packet as u64;
        let new_current_frame = audio_desc.sample_rate * currentTime;
        if new_current_frame < 0.0 || new_current_frame > total_frames as f64 {
            host_object.current_packet = 0;
        } else {
            host_object.current_packet = (new_current_frame / (audio_desc.frames_per_packet as f64)) as i64;
        }
    }
    log_dbg!("[(AVAudioPlayer *) {:?} setCurrentTime: {}]", this, currentTime);
}

- (NSTimeInterval)duration {
    let host_object = env.objc.borrow::<AVAudioPlayerHostObject>(this);
    let (audio_desc, audio_file_id) = (
        host_object.audio_desc,
        host_object.audio_file_id,
    );
    if let (Some(audio_desc), Some(audio_file_id)) = (audio_desc, audio_file_id) {
        let target_host_obj = audio_file::State::get(&mut env.framework_state)
            .audio_files
            .get(&audio_file_id)
            .unwrap();
        let total_packets = match target_host_obj {
            AudioFileHostObject::Real(af) => af.packet_count(),
            AudioFileHostObject::Dummy { packet_count, .. } => *packet_count,
            AudioFileHostObject::Writable { format, ref data, .. } => {
                let bpp = format.bytes_per_packet;
                if bpp > 0 { data.len() as u64 / bpp as u64 } else { 0 }
            }
        };
        if audio_desc.sample_rate > 0.0 && audio_desc.frames_per_packet > 0 {
            let total_frames =
                total_packets * audio_desc.frames_per_packet as u64;
            return total_frames as f64 / audio_desc.sample_rate;
        }
    }
    0.0
}

- (NSInteger)numberOfLoops {
    env.objc.borrow::<AVAudioPlayerHostObject>(this).num_of_loops
}

- (id)url {
    env.objc.borrow::<AVAudioPlayerHostObject>(this).audio_file_url
}

- (NSInteger)numberOfChannels {
    let host_object = env.objc.borrow::<AVAudioPlayerHostObject>(this);
    if let Some(audio_desc) = host_object.audio_desc {
        return audio_desc.channels_per_frame as NSInteger;
    }
    // Return a safe default when the queue is not yet prepared.
    1
}

- (bool)playAtTime:(NSTimeInterval)time {
    () = msg![env; this setCurrentTime:time];
    msg![env; this play]
}

- (())updateMeters {
    if !env.objc.borrow::<AVAudioPlayerHostObject>(this).metering_enabled {
        return;
    }
}

- (f32)averagePowerForChannel:(NSInteger)channel_number {
    if channel_number < 0 {
        return -160.0;
    }
    env.objc
        .borrow::<AVAudioPlayerHostObject>(this)
        .average_power
        .get(channel_number as usize)
        .copied()
        .unwrap_or(-160.0)
}

- (f32)peakPowerForChannel:(NSInteger)channel_number {
    if channel_number < 0 {
        return -160.0;
    }
    env.objc
        .borrow::<AVAudioPlayerHostObject>(this)
        .peak_power
        .get(channel_number as usize)
        .copied()
        .unwrap_or(-160.0)
}

@end

@implementation AVAudioRecorder: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<AVAudioRecorderHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithURL:(id)url
         settings:(id)settings
            error:(MutPtr<id>)out_error {
    let format = if url == nil {
        None
    } else {
        recorder_format_from_settings(env, settings)
    };
    let Some(format) = format else {
        if !out_error.is_null() {
            let domain = ns_string::get_static_str(env, NSOSStatusErrorDomain);
            let code = fourcc(b"fmt?") as NSInteger;
            let error: id = msg_class![env; NSError errorWithDomain:domain code:code userInfo:nil];
            env.mem.write(out_error, error);
        }
        release(env, this);
        return nil;
    };
    if !out_error.is_null() {
        env.mem.write(out_error, nil);
    }
    retain(env, url);
    retain(env, settings);
    let host = env.objc.borrow_mut::<AVAudioRecorderHostObject>(this);
    host.url = url;
    host.settings = settings;
    host.requested_format = Some(format);
    this
}

- (bool)prepareToRecord {
    recorder_prepare(env, this)
}

- (bool)record {
    recorder_start(env, this, None)
}

- (bool)recordForDuration:(NSTimeInterval)duration {
    recorder_start(env, this, Some(duration))
}

- (())pause {
    recorder_pause(env, this);
}

- (())stop {
    recorder_stop(env, this);
}

- (bool)isRecording {
    env.objc
        .borrow::<AVAudioRecorderHostObject>(this)
        .is_recording
}

- (bool)deleteRecording {
    // Apple: the recorder must be stopped before calling this method.
    let (url, is_open) = {
        let host = env.objc.borrow::<AVAudioRecorderHostObject>(this);
        (host.url, host.audio_file_id.is_some())
    };
    if is_open {
        recorder_stop(env, this);
    }
    let path = to_rust_path(env, url).into_owned();
    env.fs.remove(&path).is_ok()
}

- (id)url {
    env.objc.borrow::<AVAudioRecorderHostObject>(this).url
}

- (id)settings {
    env.objc.borrow::<AVAudioRecorderHostObject>(this).settings
}

- (NSTimeInterval)currentTime {
    pump_recorder(env, this, false);
    let host = env.objc.borrow::<AVAudioRecorderHostObject>(this);
    host.requested_format.map_or(0.0, |format| {
        let AudioStreamBasicDescription {
            sample_rate,
            bytes_per_frame,
            ..
        } = format;
        (host.write_offset / u64::from(bytes_per_frame)) as f64 / sample_rate
    })
}

- (())setMeteringEnabled:(bool)enabled {
    env.objc
        .borrow_mut::<AVAudioRecorderHostObject>(this)
        .metering_enabled = enabled;
}

- (bool)isMeteringEnabled {
    env.objc
        .borrow::<AVAudioRecorderHostObject>(this)
        .metering_enabled
}

- (())updateMeters {
    let host = env.objc.borrow_mut::<AVAudioRecorderHostObject>(this);
    if host.is_recording {
        (host.average_power, host.peak_power) = mic::levels_db();
    }
}

- (f32)averagePowerForChannel:(NSUInteger)_channel {
    env.objc
        .borrow::<AVAudioRecorderHostObject>(this)
        .average_power
}

- (f32)peakPowerForChannel:(NSUInteger)_channel {
    env.objc
        .borrow::<AVAudioRecorderHostObject>(this)
        .peak_power
}

- (id)delegate {
    env.objc.borrow::<AVAudioRecorderHostObject>(this).delegate
}

- (())setDelegate:(id)delegate {
    env.objc
        .borrow_mut::<AVAudioRecorderHostObject>(this)
        .delegate = delegate;
}

- (())dealloc {
    recorder_stop(env, this);
    let state = RecorderState::get(env);
    state.recording.retain(|&recorder| recorder != this);
    state.finished.retain(|&recorder| recorder != this);
    let (url, settings) = {
        let host = env.objc.borrow::<AVAudioRecorderHostObject>(this);
        (host.url, host.settings)
    };
    release(env, url);
    release(env, settings);
    env.objc.dealloc_object(this, &mut env.mem)
}

@end

};

pub(super) fn init_with_audio_bytes(
    env: &mut Environment,
    this: id,
    data_vec: Vec<u8>,
    out_error: MutPtr<id>,
) -> id {
    let length = data_vec.len();
    match crate::audio::AudioFile::read_from_vec(data_vec) {
        Ok(file) => {
            assert!(env.objc.borrow::<AVAudioPlayerHostObject>(this).audio_file_id.is_none());
            let host_object = AudioFileHostObject::Real(file);
            let guest_audio_file = audio_file::register_audio_file(env, host_object);
            env.objc.borrow_mut::<AVAudioPlayerHostObject>(this).audio_file_id =
                Some(guest_audio_file);
            populate_audio_desc(env, this);
            // Clear *out_error on success; see initWithContentsOfURL: for
            // why uninitialised-error callers need this.
            if !out_error.is_null() {
                env.mem.write(out_error, nil);
            }
            this
        }
        Err(error) => {
            log!("Audio: AVAudioPlayer initWithData failed ({} bytes): {:?}", length, error);
            if !out_error.is_null() {
                let domain = ns_string::get_static_str(env, NSOSStatusErrorDomain);
                let error = msg_class![env; NSError alloc];
                // kAudioFileUnsupportedFileTypeError ('typ?') from
                // AudioToolbox's AudioFile error codes, which is what
                // AVFoundation surfaces for undecodable inputs.
                let code: NSInteger = 0x7479_703F;
                let error = msg![env; error initWithDomain:domain code:code userInfo:nil];
                autorelease(env, error);
                env.mem.write(out_error, error);
            }
            release(env, this);
            nil
        }
    }
}

/// Populate `audio_desc` eagerly from `audio_file_id` so `duration` and
/// `numberOfChannels` return accurate values even before `prepareToPlay`.
fn populate_audio_desc(env: &mut Environment, this: id) {
    let audio_file_id = env
        .objc
        .borrow::<AVAudioPlayerHostObject>(this)
        .audio_file_id;
    let Some(audio_file_id) = audio_file_id else {
        return;
    };
    let size = guest_size_of::<AudioStreamBasicDescription>();
    let tmp_size_ptr: MutPtr<GuestUSize> = env.mem.alloc(guest_size_of::<GuestUSize>()).cast();
    env.mem.write(tmp_size_ptr, size);
    let tmp_data_ptr: MutPtr<AudioStreamBasicDescription> = env.mem.alloc(size).cast();
    let status = AudioFileGetProperty(
        env,
        audio_file_id,
        kAudioFilePropertyDataFormat,
        tmp_size_ptr,
        tmp_data_ptr.cast(),
    );
    if status == 0 && env.mem.read(tmp_size_ptr) == size {
        let desc = env.mem.read(tmp_data_ptr);
        env.objc
            .borrow_mut::<AVAudioPlayerHostObject>(this)
            .audio_desc = Some(desc);
    }
    env.mem.free(tmp_size_ptr.cast());
    env.mem.free(tmp_data_ptr.cast());
}

/// The container for a recording. Like AVFoundation, go by the extension.
fn recorder_file_type(path: &str) -> AudioFileTypeID {
    let extension = path.rsplit_once('.').map_or("", |(_, extension)| extension);
    if extension.eq_ignore_ascii_case("wav") || extension.eq_ignore_ascii_case("wave") {
        kAudioFileWaveType
    } else {
        kAudioFileCAFType
    }
}

/// Create the destination file, unless a recording is already in progress.
fn recorder_prepare(env: &mut Environment, this: id) -> bool {
    let (url, format, is_open) = {
        let host = env.objc.borrow::<AVAudioRecorderHostObject>(this);
        (
            host.url,
            host.requested_format,
            host.audio_file_id.is_some(),
        )
    };
    if is_open {
        return true;
    }
    let Some(format) = format else {
        return false;
    };
    let path = to_rust_path(env, url).into_owned();
    let file_type = recorder_file_type(path.as_str());
    let out_file: MutPtr<AudioFileID> = env.mem.alloc(guest_size_of::<AudioFileID>()).cast();
    let format_ptr = env.mem.alloc_and_write(format);
    let mut status = AudioFileCreateWithURL(
        env,
        url.cast(),
        file_type,
        format_ptr.cast_const(),
        0,
        out_file,
    );
    if status != 0 && file_type != kAudioFileCAFType {
        // WAVE can't hold every PCM layout. CAF can, and readers go by the
        // file's contents.
        status = AudioFileCreateWithURL(
            env,
            url.cast(),
            kAudioFileCAFType,
            format_ptr.cast_const(),
            0,
            out_file,
        );
    }
    env.mem.free(format_ptr.cast());
    let audio_file_id = (status == 0).then(|| env.mem.read(out_file));
    env.mem.free(out_file.cast());
    if audio_file_id.is_none() {
        log!(
            "[(AVAudioRecorder *){:?}] could not create {:?}: {}",
            this,
            path,
            status
        );
        return false;
    }
    let host = env.objc.borrow_mut::<AVAudioRecorderHostObject>(this);
    host.audio_file_id = audio_file_id;
    host.write_offset = 0;
    host.limit = None;
    true
}

/// Start or resume recording, optionally for a limited time.
fn recorder_start(env: &mut Environment, this: id, duration: Option<NSTimeInterval>) -> bool {
    if !recorder_prepare(env, this) {
        return false;
    }
    if !env
        .objc
        .borrow::<AVAudioRecorderHostObject>(this)
        .is_recording
    {
        // This holds the capture stream open even without a microphone, in
        // which case it delivers silence.
        let has_mic = mic::start();
        log!(
            "[(AVAudioRecorder *){:?} record] capturing {}",
            this,
            if has_mic { "microphone" } else { "silence" }
        );
        let host = env.objc.borrow_mut::<AVAudioRecorderHostObject>(this);
        host.mic_cursor = mic::total_samples();
        host.is_recording = true;
        RecorderState::get(env).recording.push(this);
    }
    let host = env.objc.borrow_mut::<AVAudioRecorderHostObject>(this);
    host.limit = duration
        .zip(host.requested_format)
        .map(|(duration, format)| host.write_offset + recorder_byte_count(duration, &format));
    true
}

/// Size of `duration` seconds of PCM in whole frames.
fn recorder_byte_count(duration: NSTimeInterval, format: &AudioStreamBasicDescription) -> u64 {
    let (sample_rate, bytes_per_frame) = (format.sample_rate, format.bytes_per_frame);
    (duration.max(0.0) * sample_rate).round() as u64 * u64::from(bytes_per_frame)
}

/// Stop capturing but keep the file open, so that `record` can resume.
fn recorder_pause(env: &mut Environment, this: id) {
    pump_recorder(env, this, true);
    let host = env.objc.borrow_mut::<AVAudioRecorderHostObject>(this);
    if !host.is_recording {
        return;
    }
    host.is_recording = false;
    RecorderState::get(env)
        .recording
        .retain(|&recorder| recorder != this);
    mic::stop();
}

/// Stop capturing, write the file and arrange for the delegate to be told.
fn recorder_stop(env: &mut Environment, this: id) {
    recorder_pause(env, this);
    let host = env.objc.borrow_mut::<AVAudioRecorderHostObject>(this);
    host.limit = None;
    let Some(file) = host.audio_file_id.take() else {
        return;
    };
    AudioFileClose(env, file);
    RecorderState::get(env).finished.push(this);
}

/// Drain the host capture stream into active recordings and send delegate
/// messages. Called from the main run loop. The capture stream only has a
/// short history, so recorders can't depend on the app polling them.
pub(super) fn handle_recorders(env: &mut Environment) {
    for recorder in RecorderState::get(env).recording.clone() {
        pump_recorder(env, recorder, false);
        let host = env.objc.borrow::<AVAudioRecorderHostObject>(recorder);
        if host.limit.is_some_and(|limit| host.write_offset >= limit) {
            recorder_stop(env, recorder);
        }
    }
    // A delegate may release this or other recorders, so take one at a time.
    // https://developer.apple.com/documentation/avfaudio/avaudiorecorderdelegate/audiorecorderdidfinishrecording(_:successfully:)
    for _ in 0..RecorderState::get(env).finished.len() {
        let finished = &mut RecorderState::get(env).finished;
        if finished.is_empty() {
            break;
        }
        let recorder = finished.remove(0);
        let delegate = env
            .objc
            .borrow::<AVAudioRecorderHostObject>(recorder)
            .delegate;
        if delegate == nil {
            continue;
        }
        let sel = env.objc.lookup_selector_or_register(
            "audioRecorderDidFinishRecording:successfully:",
            &mut env.mem,
        );
        let responds: bool = msg![env; delegate respondsToSelector:sel];
        if responds {
            retain(env, recorder);
            () = msg![env; delegate audioRecorderDidFinishRecording:recorder successfully:true];
            release(env, recorder);
        }
    }
}

/// Host samples per conversion step (40 ms). It corresponds to a whole number
/// of frames at all common sample rates, so rounding can't accumulate.
const RECORDER_STEP_SAMPLES: u64 = 1764;

/// How many of `available` host samples to convert now.
fn recorder_samples_to_take(available: u64, flush: bool) -> u64 {
    if flush {
        available
    } else {
        available - available % RECORDER_STEP_SAMPLES
    }
}

/// Write captured samples to the recorder's file. `flush` also writes an
/// incomplete conversion step, for when capture ends.
fn pump_recorder(env: &mut Environment, this: id, flush: bool) {
    let (file, format, cursor, write_offset, limit) = {
        let host = env.objc.borrow::<AVAudioRecorderHostObject>(this);
        if !host.is_recording {
            return;
        }
        let (Some(file), Some(format)) = (host.audio_file_id, host.requested_format) else {
            return;
        };
        (file, format, host.mic_cursor, host.write_offset, host.limit)
    };
    let available = mic::total_samples().saturating_sub(cursor);
    let count = recorder_samples_to_take(available, flush);
    if count == 0 {
        return;
    }
    let samples = mic::take_samples(cursor, count as usize);
    env.objc
        .borrow_mut::<AVAudioRecorderHostObject>(this)
        .mic_cursor = cursor + count;

    let source_shape = PcmShape {
        sample_rate: mic::MIC_SAMPLE_RATE as f64,
        channels: 1,
        bits: 16,
        is_float: false,
        is_big_endian: false,
        bytes_per_frame: 2,
    };
    let Some(destination_shape) = pcm_shape_from_asbd(&format) else {
        return;
    };
    let source_bytes = samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect::<Vec<_>>();
    let mut bytes = convert_pcm(&source_bytes, &source_shape, &destination_shape);
    if let Some(limit) = limit {
        bytes.truncate(limit.saturating_sub(write_offset) as usize);
    }
    if bytes.is_empty() {
        return;
    }

    let size = bytes.len() as GuestUSize;
    let bytes_ptr = env.mem.alloc(size);
    env.mem
        .bytes_at_mut(bytes_ptr.cast(), size)
        .copy_from_slice(&bytes);
    let io_ptr = env.mem.alloc_and_write(size);
    let status = AudioFileWriteBytes(
        env,
        file,
        false,
        write_offset as i64,
        io_ptr,
        bytes_ptr.cast_const(),
    );
    let written = env.mem.read(io_ptr);
    env.mem.free(io_ptr.cast());
    env.mem.free(bytes_ptr);
    if status == 0 {
        env.objc
            .borrow_mut::<AVAudioRecorderHostObject>(this)
            .write_offset += u64::from(written);
    }
}

fn derive_buffer_size(
    audio_desc: AudioStreamBasicDescription,
    max_packet_size: u32,
    seconds: f64,
) -> (u32, u32) {
    let mut out_buffer_size;
    const max_buffer_size: u32 = 0x50000;
    const min_buffer_size: u32 = 0x4000;

    // ЧЕСТНЫЙ ФИКС: Защита от деления на ноль.
    // Если upper bound размера пакета = 0, пытаемся взять размер из дескриптора
    // формата.
    // Если и там пусто, ставим безопасный дефолт, как это делает настоящий
    // CoreAudio.
    let actual_max_packet_size = if max_packet_size > 0 {
        max_packet_size
    } else if audio_desc.bytes_per_packet > 0 {
        audio_desc.bytes_per_packet
    } else {
        1024
    };

    if audio_desc.frames_per_packet != 0 {
        let num_packets_to_time =
            audio_desc.sample_rate / audio_desc.frames_per_packet as f64 * seconds;
        out_buffer_size = (num_packets_to_time as u32).saturating_mul(actual_max_packet_size);
    } else {
        out_buffer_size = if max_buffer_size > actual_max_packet_size {
            max_buffer_size
        } else {
            actual_max_packet_size
        }
    }

    if out_buffer_size > max_buffer_size && out_buffer_size > actual_max_packet_size {
        out_buffer_size = max_buffer_size
    } else if out_buffer_size < min_buffer_size {
        out_buffer_size = min_buffer_size
    }

    // Деление теперь абсолютно безопасно
    let out_num_packets_to_read = out_buffer_size / actual_max_packet_size;
    (out_buffer_size, out_num_packets_to_read)
}

fn _touchHLE_AVAudioPlayerOutputBufferHelper(
    env: &mut Environment,
    in_user_data: MutVoidPtr,
    in_aq: AudioQueueRef,
    in_buf: AudioQueueBufferRef,
) {
    let av_audio_player: id = in_user_data.cast();

    // The audio queue stores a raw pointer to the AVAudioPlayer instance, so
    // it's possible (some games release the player while a buffer callback is
    // already in flight, or before `-stop` has had a chance to dispose the
    // queue) for this callback to fire on an object that has already been
    // deallocated. In that case the receiver either is `nil`, has a `nil`
    // `isa`, or is not actually an `AVAudioPlayer` subclass anymore.
    //
    // Apple's runtime simply ignores the orphaned callback (the queue gets
    // disposed soon after); we mirror that behaviour by bailing out with a
    // diagnostic instead of panicking. Otherwise a perfectly normal use of
    // AVAudioPlayer would tear the whole emulator down.
    if av_audio_player.is_null() {
        log!(
            "Warning: AVAudioPlayer audio callback fired with a null user \
             data pointer; ignoring (queue is orphaned)."
        );
        return;
    }
    let class: Class = msg![env; av_audio_player class];
    if class == nil {
        log!(
            "Warning: AVAudioPlayer audio callback fired for an object \
             ({:?}) that no longer has a valid class (it was likely \
             deallocated while a buffer was already enqueued); ignoring.",
            av_audio_player
        );
        return;
    }

    let expected_class = env.objc.get_known_class("AVAudioPlayer", &mut env.mem);
    if !env.objc.class_is_subclass_of(class, expected_class) {
        let class_name = env
            .objc
            .try_get_class_name(class)
            .unwrap_or("<unknown>")
            .to_string();
        log!(
            "Warning: AVAudioPlayer audio callback fired on an object of \
             class \"{}\" which is not a subclass of AVAudioPlayer; \
             ignoring (the player was probably deallocated and its \
             memory reused).",
            class_name
        );
        return;
    }

    log_dbg!(
        "_touchHLE_AVAudioPlayerOutputBufferHelper on object of class: {}",
        env.objc.get_class_name(class)
    );
    let &AVAudioPlayerHostObject {
        audio_file_id,
        audio_desc,
        audio_queue,
        metering_enabled,
        num_packets_to_read,
        current_packet,
        is_playing,
        ..
    } = env.objc.borrow(av_audio_player);
    // The host object might be a phantom (the real one was deallocated
    // while a buffer was still in flight) or it might predate a
    // successful `prepareToPlay`. In either case there's nothing valid we
    // can read from it, so bail out instead of unwrapping None.
    let Some(aq) = audio_queue else {
        log!(
            "Warning: AVAudioPlayer audio callback fired for {:?} which \
             has no audio queue; ignoring.",
            av_audio_player
        );
        return;
    };
    let Some(audio_file_id) = audio_file_id else {
        log!(
            "Warning: AVAudioPlayer audio callback fired for {:?} which \
             has no audio file ID; ignoring.",
            av_audio_player
        );
        return;
    };
    if aq != in_aq {
        log!(
            "Warning: AVAudioPlayer audio callback fired with audio queue \
             {:?} that no longer matches the one stored on the player \
             ({:?}); ignoring.",
            in_aq,
            aq
        );
        return;
    }

    if !is_playing {
        return;
    }

    let num_bytes_ptr: MutPtr<u32> = env.mem.alloc(guest_size_of::<u32>()).cast();
    let num_packets_ptr: MutPtr<u32> = env.mem.alloc(guest_size_of::<u32>()).cast();
    env.mem.write(num_packets_ptr, num_packets_to_read);
    let mut audio_queue_buffer = env.mem.read(in_buf);

    let status = AudioFileReadPackets(
        env,
        audio_file_id,
        false,
        num_bytes_ptr,
        Ptr::null(),
        current_packet,
        num_packets_ptr,
        audio_queue_buffer.audio_data,
    );
    let num_packets = env.mem.read(num_packets_ptr);
    let num_bytes = env.mem.read(num_bytes_ptr);
    env.mem.free(num_packets_ptr.cast());
    env.mem.free(num_bytes_ptr.cast());
    if num_packets > 0 {
        if status != 0 && status != eofErr {
            log!(
                "Warning: AVAudioPlayer read error (status {}), ignoring to prevent crash.",
                status
            );
        }
        if metering_enabled {
            if let Some(format) = audio_desc {
                let (_, _, pcm) = decode_buffer(
                    &env.mem,
                    &format,
                    audio_queue_buffer.audio_data.cast(),
                    num_bytes as GuestUSize,
                    &[],
                );
                let channels = if format.channels_per_frame > 2 {
                    1
                } else {
                    format.channels_per_frame as usize
                };
                let bits_per_sample =
                    if format.format_id == kAudioFormatLinearPCM && format.bits_per_channel == 8 {
                        8
                    } else {
                        16
                    };
                if let Some((average_power, peak_power)) =
                    pcm_meter_levels(&pcm, channels, bits_per_sample)
                {
                    let mut host = env
                        .objc
                        .borrow_mut::<AVAudioPlayerHostObject>(av_audio_player);
                    host.average_power = average_power;
                    host.peak_power = peak_power;
                }
            }
        }
        audio_queue_buffer.audio_data_byte_size = num_bytes;
        env.mem.write(in_buf, audio_queue_buffer);
        let enqueue_status = AudioQueueEnqueueBuffer(env, aq, in_buf, 0, Ptr::null());

        if enqueue_status != 0 {
            log!(
                "Warning: AudioQueueEnqueueBuffer failed with status {}",
                enqueue_status
            );
        }

        env.objc
            .borrow_mut::<AVAudioPlayerHostObject>(av_audio_player)
            .current_packet = current_packet + num_packets as i64;
    } else {
        // num_packets == 0: end of audio data.
        // Both eofErr and noErr (0) are valid EOF indicators —
        // some platforms return noErr instead of eofErr at end of
        // stream, so we treat them identically.
        if status != 0 && status != eofErr {
            log!(
                "Warning: AVAudioPlayer unexpected read status {}, \
                 treating as EOF.",
                status
            );
        }
        let number_of_loops = env
            .objc
            .borrow::<AVAudioPlayerHostObject>(av_audio_player)
            .num_of_loops;
        if number_of_loops == 0 {
            let stop_status = AudioQueueStop(env, aq, false);
            if stop_status != 0 {
                log!("Warning: AudioQueueStop failed with status {}", stop_status);
            }
            {
                let host = env
                    .objc
                    .borrow_mut::<AVAudioPlayerHostObject>(av_audio_player);
                host.is_playing = false;
                host.is_paused = false;
                host.did_finish = true;
            }
            let delegate = env
                .objc
                .borrow::<AVAudioPlayerHostObject>(av_audio_player)
                .delegate;
            // `audioPlayerDidFinishPlaying:successfully:` is an optional
            // `AVAudioPlayerDelegate` method: like Apple, only send it
            // when the delegate actually implements it. Many games set a
            // delegate without implementing this method (and then their
            // binary never references the selector at all).
            // https://developer.apple.com/documentation/avfoundation/avaudioplayerdelegate/audioplayerdidfinishplaying(_:successfully:)
            if delegate != nil {
                let sel = env.objc.lookup_selector_or_register(
                    "audioPlayerDidFinishPlaying:successfully:",
                    &mut env.mem,
                );
                let responds: bool = msg![env; delegate respondsToSelector:sel];
                if responds {
                    let successfully: bool = true;
                    () = msg![
                        env;
                        delegate
                        audioPlayerDidFinishPlaying:av_audio_player
                        successfully:successfully
                    ];
                }
            }
        } else {
            if number_of_loops > 0 {
                env.objc
                    .borrow_mut::<AVAudioPlayerHostObject>(av_audio_player)
                    .num_of_loops -= 1;
            }
            env.objc
                .borrow_mut::<AVAudioPlayerHostObject>(av_audio_player)
                .current_packet = 0;
            // Only recurse if we can actually read data from the
            // start; avoids infinite recursion on broken files.
            let num_packets_to_read = env
                .objc
                .borrow::<AVAudioPlayerHostObject>(av_audio_player)
                .num_packets_to_read;
            if num_packets_to_read > 0 {
                _touchHLE_AVAudioPlayerOutputBufferHelper(env, in_user_data, in_aq, in_buf);
            }
        }
    }
}

#[cfg(test)]
mod meter_tests {
    use super::pcm_meter_levels;

    #[test]
    fn meter_normalizes_peak_and_rms_to_dbfs() {
        let (average, peak) = pcm_meter_levels(&i16::MAX.to_le_bytes(), 1, 16).unwrap();
        assert!(average[0].abs() < 0.01);
        assert!(peak[0].abs() < 0.01);
    }

    #[test]
    fn meter_handles_unsigned_eight_bit_stereo() {
        let (average, peak) = pcm_meter_levels(&[255, 128], 2, 8).unwrap();
        assert!(average[0] > -0.2 && average[0] <= 0.0);
        assert_eq!(average[1], -160.0);
        assert_eq!(peak[1], -160.0);
    }
}

#[cfg(test)]
mod recorder_tests {
    use super::*;

    #[test]
    fn container_follows_the_file_extension() {
        assert_eq!(recorder_file_type("/tmp/voice.WAV"), kAudioFileWaveType);
        assert_eq!(recorder_file_type("/tmp/voice.caf"), kAudioFileCAFType);
        assert_eq!(recorder_file_type("/tmp.wav/voice"), kAudioFileCAFType);
    }

    #[test]
    fn conversion_steps_are_whole_frames_at_common_rates() {
        for rate in [8000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000] {
            assert_eq!(
                RECORDER_STEP_SAMPLES * rate % u64::from(mic::MIC_SAMPLE_RATE),
                0
            );
        }
        assert_eq!(recorder_samples_to_take(4000, false), 3528);
        assert_eq!(recorder_samples_to_take(4000, true), 4000);
    }
}
