/*
 * Эта лицензия Source Code Form подпадает под условия Mozilla Public
 * License, v. 2.0.
 * Если копия MPL не распространялась вместе с этим
 * файлом, вы можете получить ее на https://mozilla.org/MPL/2.0/.
 */
//! `AudioUnit.h` (Audio Unit Services)

use std::borrow::Cow;
use std::time::{Duration, Instant};

use crate::audio::openal::al_types::{ALsizei, ALuint, ALvoid};
use crate::audio::openal::{
    AL_BUFFERS_PROCESSED, AL_BUFFERS_QUEUED, AL_GAIN, AL_PITCH, AL_PLAYING, AL_SOURCE_STATE,
};

const AL_POSITION: i32 = 0x1004;
const AL_REFERENCE_DISTANCE: i32 = 0x1020;
const AL_ROLLOFF_FACTOR: i32 = 0x1021;
const AL_MAX_DISTANCE: i32 = 0x1023;

use crate::abi::{CallFromHost, GuestFunction};
use crate::dyld::FunctionExports;
use crate::environment::Environment;
use crate::export_c_func;
use crate::frameworks::audio_toolbox::au_graph;
use crate::frameworks::audio_toolbox::audio_components;
use crate::frameworks::audio_toolbox::audio_queue::{
    decode_buffer, decode_buffer_from_bytes, log_if_broken_audio_format,
};
use crate::frameworks::carbon_core::{paramErr, OSStatus};
use crate::frameworks::core_audio_types::{
    fourcc, kAudioFormatFlagIsBigEndian, kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved,
    kAudioFormatFlagIsPacked, kAudioFormatFlagIsSignedInteger, kAudioFormatLinearPCM,
    AudioStreamBasicDescription, AudioTimeStamp, SMPTETime,
};
use crate::frameworks::core_foundation::cf_run_loop::CFRunLoopGetMain;
use crate::frameworks::foundation::ns_dictionary::dict_from_keys_and_objects;
use crate::frameworks::foundation::ns_run_loop;
use crate::frameworks::foundation::ns_string;
use crate::mem::{guest_size_of, ConstVoidPtr, GuestUSize, Mem, MutPtr, MutVoidPtr, SafeRead};
use crate::objc::{autorelease, id, msg, msg_class};

use super::audio_components::{AURenderCallback, AURenderCallbackStruct, AudioComponentInstance};

pub type AudioUnit = AudioComponentInstance;

fn interleave_planar_pcm(planes: &[&[u8]], bytes_per_sample: usize) -> Option<Vec<u8>> {
    let first = *planes.first()?;
    if bytes_per_sample == 0
        || first.len() % bytes_per_sample != 0
        || planes.iter().any(|plane| plane.len() != first.len())
    {
        return None;
    }

    let capacity = first.len().checked_mul(planes.len())?;
    let mut interleaved = Vec::with_capacity(capacity);
    for offset in (0..first.len()).step_by(bytes_per_sample) {
        for plane in planes {
            interleaved.extend_from_slice(&plane[offset..offset + bytes_per_sample]);
        }
    }
    Some(interleaved)
}

/// What a render callback left in one buffer of its list. It may point a buffer
/// to memory of its own instead of filling ours, for example EA's sound engine
/// in Burnout Crash does that.
/// <https://developer.apple.com/documentation/audiotoolbox/aurendercallback>
fn rendered_bytes(
    mem: &Mem,
    list: MutVoidPtr,
    index: GuestUSize,
    ours: MutVoidPtr,
    size: GuestUSize,
) -> Cow<'_, [u8]> {
    let buffers: MutPtr<AudioBuffer> = (list.cast::<u32>() + 1).cast();
    let AudioBuffer {
        data_byte_size,
        data,
        ..
    } = mem.read(buffers + index);
    if data == ours {
        return Cow::Borrowed(mem.bytes_at(ours.cast(), size));
    }
    if data.is_null() || data_byte_size == 0 {
        return Cow::Owned(vec![0; size as usize]);
    }
    Cow::Borrowed(mem.bytes_at(data.cast(), data_byte_size.min(size)))
}

fn interleaved_format_for_planar_pcm(
    mut format: AudioStreamBasicDescription,
) -> AudioStreamBasicDescription {
    format.format_flags &= !kAudioFormatFlagIsNonInterleaved;
    format.bytes_per_frame *= format.channels_per_frame;
    format.bytes_per_packet *= format.channels_per_frame;
    format
}

fn uses_planar_stereo_buffers(
    format: &AudioStreamBasicDescription,
    has_input_format: bool,
) -> bool {
    let bytes_per_sample = format.bits_per_channel / 8;
    if format.format_id != kAudioFormatLinearPCM
        || format.channels_per_frame != 2
        || !matches!(format.bits_per_channel, 8 | 16 | 32)
        || format.bytes_per_frame != bytes_per_sample
        || format.format_flags & kAudioFormatFlagIsBigEndian != 0
    {
        return false;
    }

    if format.format_flags & kAudioFormatFlagIsNonInterleaved != 0 {
        return true;
    }

    let packed_signed_integer_flags = kAudioFormatFlagIsPacked | kAudioFormatFlagIsSignedInteger;
    let legacy_stereo = !has_input_format
        && format.bits_per_channel == 16
        && format.format_flags & packed_signed_integer_flags == packed_signed_integer_flags
        && format.format_flags & kAudioFormatFlagIsFloat == 0
        && format.bytes_per_packet == bytes_per_sample
        && format.frames_per_packet == 1;
    if legacy_stereo {
        log_once!("AudioUnit: treating under-reported packed stereo PCM as separate output planes");
    }
    legacy_stereo
}

fn audio_unit_render_sample_rate(
    format: &AudioStreamBasicDescription,
    hardware_sample_rate: f64,
) -> f64 {
    if format.sample_rate.is_finite() && format.sample_rate > 0.0 {
        format.sample_rate
    } else if hardware_sample_rate.is_finite() && hardware_sample_rate > 0.0 {
        hardware_sample_rate
    } else {
        44_100.0
    }
}

type AudioUnitPropertyID = u32;
type AudioUnitScope = u32;
type AudioUnitElement = u32;
type AudioUnitParameterID = u32;
type AudioUnitParameterValue = f32;
type AudioUnitPropertyListenerProc = GuestFunction;

// =========================================================================
// MARK: - Структуры
// =========================================================================

#[repr(C, packed)]
pub struct AudioBufferList<const COUNT: usize> {
    pub number_buffers: u32,
    pub buffers: [AudioBuffer; COUNT],
}
unsafe impl SafeRead for AudioBuffer {}
unsafe impl SafeRead for AudioBufferList<1> {}
unsafe impl SafeRead for AudioBufferList<2> {}

#[repr(C, packed)]
pub struct AudioBuffer {
    pub number_channels: u32,
    pub data_byte_size: u32,
    pub data: MutVoidPtr,
}

/// `AudioUnitConnection` — используется для kAudioUnitProperty_MakeConnection.
#[repr(C, packed)]
#[derive(Copy, Clone)]
struct AudioUnitConnection {
    source_audio_unit: AudioUnit,
    source_output_number: u32,
    dest_input_number: u32,
}
unsafe impl SafeRead for AudioUnitConnection {}

// =========================================================================
// MARK: - Константы Scope / element
// =========================================================================

const kAudioUnitScope_Global: AudioUnitScope = 0;
const kAudioUnitScope_Input: AudioUnitScope = 1;
const kAudioUnitScope_Output: AudioUnitScope = 2;
const kAudioUnitScope_Group: AudioUnitScope = 3;
const kAudioUnitScope_Part: AudioUnitScope = 4;
const kAudioUnitScope_Note: AudioUnitScope = 5;

// =========================================================================
// MARK: - Константы Property ID
// =========================================================================

const kAudioUnitProperty_ClassInfo: AudioUnitPropertyID = 0;
const kAudioUnitProperty_MakeConnection: AudioUnitPropertyID = 1;
const kAudioUnitProperty_SampleRate: AudioUnitPropertyID = 2;
const kAudioUnitProperty_ParameterList: AudioUnitPropertyID = 3;
const kAudioUnitProperty_ParameterInfo: AudioUnitPropertyID = 4;
const kAudioUnitProperty_CPULoad: AudioUnitPropertyID = 6;
const kAudioUnitProperty_StreamFormat: AudioUnitPropertyID = 8;
const kAudioUnitProperty_ElementCount: AudioUnitPropertyID = 11;
const kAudioUnitProperty_Latency: AudioUnitPropertyID = 12;
const kAudioUnitProperty_SupportedNumChannels: AudioUnitPropertyID = 13;
const kAudioUnitProperty_MaximumFramesPerSlice: AudioUnitPropertyID = 14;
const kAudioUnitProperty_ParameterValueStrings: AudioUnitPropertyID = 16;
const kAudioUnitProperty_AudioChannelLayout: AudioUnitPropertyID = 19;
const kAudioUnitProperty_TailTime: AudioUnitPropertyID = 20;
const kAudioUnitProperty_BypassEffect: AudioUnitPropertyID = 21;
const kAudioUnitProperty_LastRenderError: AudioUnitPropertyID = 22;
const kAudioUnitProperty_SetRenderCallback: AudioUnitPropertyID = 23;
const kAudioUnitProperty_FactoryPresets: AudioUnitPropertyID = 24;
const kAudioUnitProperty_RenderQuality: AudioUnitPropertyID = 26;
const kAudioUnitProperty_HostCallbacks: AudioUnitPropertyID = 27;
const kAudioUnitProperty_InPlaceProcessing: AudioUnitPropertyID = 29;
const kAudioUnitProperty_ElementName: AudioUnitPropertyID = 30;
const kAudioUnitProperty_SupportedChannelLayoutTags: AudioUnitPropertyID = 32;
const kAudioUnitProperty_PresentPreset: AudioUnitPropertyID = 36;
const kAudioUnitProperty_DependentParameters: AudioUnitPropertyID = 45;
const kAudioUnitProperty_InputSamplesInOutput: AudioUnitPropertyID = 49;
const kAudioUnitProperty_ShouldAllocateBuffer: AudioUnitPropertyID = 51;
const kAudioUnitProperty_FrequencyResponse: AudioUnitPropertyID = 52;
const kAudioUnitProperty_ParameterHistoryInfo: AudioUnitPropertyID = 53;
const kAudioUnitProperty_NickName: AudioUnitPropertyID = 54;
const kAudioUnitProperty_OfflineRender: AudioUnitPropertyID = 37;
const kAudioUnitProperty_ParameterIDName: AudioUnitPropertyID = 34;
const kAudioOutputUnitProperty_EnableIO: AudioUnitPropertyID = 2003;
const kAudioOutputUnitProperty_HasIO: AudioUnitPropertyID = 2006;
const kAudioOutputUnitProperty_StartTime: AudioUnitPropertyID = 2004;
const kAudioOutputUnitProperty_SetInputCallback: AudioUnitPropertyID = 2005;
const kAudioOutputUnitProperty_IsRunning: AudioUnitPropertyID = 2001;
const kAudioMixerProperty_Volume: AudioUnitPropertyID = 7;
const kAudioMixerProperty_Metering: AudioUnitPropertyID = 1003;
const kAudioUnitProperty_MeteringMode: AudioUnitPropertyID = 1003;

// 3D Mixer Property IDs
const kAudioUnitProperty_3DMixerDistanceParams: AudioUnitPropertyID = fourcc(b"3ddp");
const kAudioUnitProperty_MatrixLevels: AudioUnitPropertyID = fourcc(b"mxmv");
const kAudioUnitProperty_SpatializationAlgorithm: AudioUnitPropertyID = fourcc(b"spat");
const kAudioUnitProperty_3DMixerRenderingFlags: AudioUnitPropertyID = fourcc(b"3drf");

// 3D Mixer Parameter IDs
const k3DMixerParam_Azimuth: AudioUnitParameterID = 0;
const k3DMixerParam_Elevation: AudioUnitParameterID = 1;
const k3DMixerParam_Distance: AudioUnitParameterID = 2;
const k3DMixerParam_Gain: AudioUnitParameterID = 3;
const k3DMixerParam_PlaybackRate: AudioUnitParameterID = 4;

// =========================================================================
// MARK: - Инициализация / Деинициализация AudioUnit
// =========================================================================

fn AudioUnitInitialize(env: &mut Environment, in_unit: AudioUnit) -> OSStatus {
    log_dbg!("AudioUnitInitialize({:?})", in_unit);
    if let Some(unit) = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get_mut(&in_unit)
    {
        unit.initialized = true;
    }
    let run_loop = CFRunLoopGetMain(env);
    ns_run_loop::add_audio_unit(env, run_loop, in_unit);
    0
}

fn AudioUnitUninitialize(env: &mut Environment, in_unit: AudioUnit) -> OSStatus {
    if let Some(unit) = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get_mut(&in_unit)
    {
        unit.initialized = false;
    }
    let run_loop = CFRunLoopGetMain(env);
    match ns_run_loop::remove_audio_unit(env, run_loop, in_unit) {
        Ok(_) => 0,
        Err(_) => paramErr,
    }
}

/// Notify listeners registered for one Audio Unit property.
///
/// Take a snapshot before entering guest code. A property listener is allowed
/// to add or remove listeners (or even dispose the unit) re-entrantly, so the
/// host-side state must not remain borrowed while the callback is running.
fn notify_audio_unit_property(
    env: &mut Environment,
    in_unit: AudioUnit,
    in_id: AudioUnitPropertyID,
    in_scope: AudioUnitScope,
    in_element: AudioUnitElement,
) {
    let listeners = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get(&in_unit)
        .map(|host_object| {
            host_object
                .property_listeners
                .iter()
                .filter(|(property_id, _, _)| *property_id == in_id)
                .copied()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    for (_, callback, ref_con) in listeners {
        let _: OSStatus =
            callback.call_from_host(env, (ref_con, in_unit, in_id, in_scope, in_element));
    }
}

/// Notify the standard running-state property used by output units and
/// AUGraph. Kept crate-visible so `au_graph` can report graph-driven stops too.
pub(crate) fn notify_audio_unit_is_running(env: &mut Environment, in_unit: AudioUnit) {
    notify_audio_unit_property(
        env,
        in_unit,
        kAudioOutputUnitProperty_IsRunning,
        kAudioUnitScope_Global,
        0,
    );
}

/// `AudioUnitAddPropertyListener` stores the guest callback instead of
/// installing the generic return-0 stub. This is particularly important for
/// `kAudioOutputUnitProperty_IsRunning`: many RemoteIO clients use this
/// listener to observe a start/stop transition.
fn AudioUnitAddPropertyListener(
    env: &mut Environment,
    in_unit: AudioUnit,
    in_id: AudioUnitPropertyID,
    in_proc: AudioUnitPropertyListenerProc,
    in_proc_ref_con: MutVoidPtr,
) -> OSStatus {
    log_dbg!(
        "AudioUnitAddPropertyListener(unit={:?}, property={}, proc={:?}, ref_con={:?})",
        in_unit,
        in_id,
        in_proc,
        in_proc_ref_con
    );

    if in_unit.is_null() || in_proc.to_ptr().is_null() {
        return paramErr;
    }

    let Some(host_object) = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get_mut(&in_unit)
    else {
        return paramErr;
    };

    host_object
        .property_listeners
        .push((in_id, in_proc, in_proc_ref_con));
    0
}

fn AudioUnitRemovePropertyListener(
    env: &mut Environment,
    in_unit: AudioUnit,
    in_id: AudioUnitPropertyID,
    in_proc: AudioUnitPropertyListenerProc,
) -> OSStatus {
    log_dbg!(
        "AudioUnitRemovePropertyListener(unit={:?}, property={}, proc={:?})",
        in_unit,
        in_id,
        in_proc
    );

    if in_unit.is_null() {
        return paramErr;
    }

    let Some(host_object) = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get_mut(&in_unit)
    else {
        return paramErr;
    };

    // Нативный API (без userData) удаляет первую регистрацию, совпавшую по
    // (property, proc). Удаляется только одно совпадение: один и тот же
    // колбэк может быть зарегистрирован несколько раз.
    if let Some(index) = host_object
        .property_listeners
        .iter()
        .position(|&(property_id, callback, _)| property_id == in_id && callback == in_proc)
    {
        host_object.property_listeners.remove(index);
    }

    0
}

/// `AudioUnitRemovePropertyListenerWithUserData` — как
/// `AudioUnitRemovePropertyListener`, но регистрация считается своей только
/// при полном совпадении (property, proc, userData), как при
/// `AudioUnitAddPropertyListener`.
fn AudioUnitRemovePropertyListenerWithUserData(
    env: &mut Environment,
    in_unit: AudioUnit,
    in_id: AudioUnitPropertyID,
    in_proc: AudioUnitPropertyListenerProc,
    in_proc_ref_con: MutVoidPtr,
) -> OSStatus {
    log_dbg!(
        "AudioUnitRemovePropertyListenerWithUserData(unit={:?}, property={}, proc={:?}, \
         ref_con={:?})",
        in_unit,
        in_id,
        in_proc,
        in_proc_ref_con
    );

    if in_unit.is_null() {
        return paramErr;
    }

    let Some(host_object) = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get_mut(&in_unit)
    else {
        return paramErr;
    };

    // Удаляется только одно полное совпадение (см. AudioUnitAddPropertyListener).
    if let Some(index) = host_object
        .property_listeners
        .iter()
        .position(|&(property_id, callback, ref_con)| {
            property_id == in_id && callback == in_proc && ref_con == in_proc_ref_con
        })
    {
        host_object.property_listeners.remove(index);
    }

    0
}

// =========================================================================
// MARK: - Установка свойств AudioUnit
// =========================================================================

fn AudioUnitSetProperty(
    env: &mut Environment,
    in_unit: AudioUnit,
    in_id: AudioUnitPropertyID,
    in_scope: AudioUnitScope,
    in_element: AudioUnitElement,
    in_data: ConstVoidPtr,
    in_data_size: u32,
) -> OSStatus {
    log_dbg!(
        "AudioUnitSetProperty(unit={:?}, prop={}, scope={}, element={}, \
         data={:?}, size={})",
        in_unit,
        in_id,
        in_scope,
        in_element,
        in_data,
        in_data_size
    );
    let mut update_al_distance = None;
    let mut make_connection = None;
    let mut set_up_running_unit = false;

    // Ограничиваем область видимости заимствования
    {
        let Some(host_object) = audio_components::State::get(&mut env.framework_state)
            .audio_component_instances
            .get_mut(&in_unit)
        else {
            return paramErr;
        };

        match in_id {
            kAudioUnitProperty_3DMixerDistanceParams => {
                let params = env
                    .mem
                    .read::<audio_components::MixerDistanceParams, false>(in_data.cast());
                let bus = host_object.mixer_buses.entry(in_element).or_default();
                bus.distance_params = params;

                // Сохраняем значения для OpenAL, чтобы применить их после
                // завершения borrow
                if let Some(source) = bus.al_source {
                    update_al_distance = Some((source, params));
                }
            }
            kAudioUnitProperty_MatrixLevels => {
                log_once!(
                    "Warning: kAudioUnitProperty_MatrixLevels stubbed on bus {}",
                    in_element
                );
            }
            kAudioUnitProperty_SpatializationAlgorithm
            | kAudioUnitProperty_3DMixerRenderingFlags => {
                log_once!(
                    "Warning: AudioUnitSetProperty spatialization/rendering \
                     flags ignored"
                );
            }
            kAudioUnitProperty_SetRenderCallback => {
                let render_callback = env
                    .mem
                    .read::<AURenderCallbackStruct, false>(in_data.cast());
                // A NULL procedure removes the callback.
                let callback = if render_callback.input_proc.addr_with_thumb_bit() == 0 {
                    None
                } else {
                    Some(render_callback)
                };
                if in_scope == kAudioUnitScope_Input {
                    let bus = host_object.mixer_buses.entry(in_element).or_default();
                    bus.render_callback = callback;
                } else {
                    host_object.render_callback = callback;
                }
                // A unit that is already rendering needs an OpenAL source for
                // the new callback.
                set_up_running_unit = callback.is_some() && host_object.started;
                let proc_copy = render_callback.input_proc;
                let ref_con_copy = render_callback.input_proc_ref_con;
                log_dbg!(
                    "AudioUnitSetProperty(SetRenderCallback) \
                     unit={:?} scope={} element={} proc={:?} ref_con={:?}",
                    in_unit,
                    in_scope,
                    in_element,
                    proc_copy,
                    ref_con_copy
                );
            }
            kAudioOutputUnitProperty_SetInputCallback => {
                let cb = env
                    .mem
                    .read::<AURenderCallbackStruct, false>(in_data.cast());
                // This only announces captured audio, so it must not replace
                // the callback that produces the unit's output.
                // https://developer.apple.com/library/archive/technotes/tn2091/
                host_object.input_callback =
                    (cb.input_proc.addr_with_thumb_bit() != 0).then_some(cb);
                let proc_copy = cb.input_proc;
                let ref_con_copy = cb.input_proc_ref_con;
                log_dbg!(
                    "AudioUnitSetProperty(SetInputCallback) \
                     unit={:?} scope={} element={} proc={:?} ref_con={:?}",
                    in_unit,
                    in_scope,
                    in_element,
                    proc_copy,
                    ref_con_copy
                );
            }
            kAudioUnitProperty_StreamFormat => {
                let stream_format = env
                    .mem
                    .read::<AudioStreamBasicDescription, false>(in_data.cast());
                log_if_broken_audio_format(&stream_format);
                let (sf_id, sf_sr, sf_ch, sf_bc, sf_bpf, sf_flags) = (
                    stream_format.format_id,
                    stream_format.sample_rate,
                    stream_format.channels_per_frame,
                    stream_format.bits_per_channel,
                    stream_format.bytes_per_frame,
                    stream_format.format_flags,
                );
                log_dbg!(
                    "AudioUnitSetProperty(StreamFormat) \
                     unit={:?} scope={} element={} \
                     format_id=0x{:x} sr={} ch={} bits={} bpf={} flags=0x{:x}",
                    in_unit,
                    in_scope,
                    in_element,
                    sf_id,
                    sf_sr,
                    sf_ch,
                    sf_bc,
                    sf_bpf,
                    sf_flags
                );
                match in_scope {
                    kAudioUnitScope_Global => {
                        host_object.global_stream_format = stream_format;
                    }
                    kAudioUnitScope_Output => {
                        host_object.output_stream_format = Some(stream_format);
                        if in_element == 1 {
                            host_object.mic_stream_format = Some(stream_format);
                        }
                    }
                    kAudioUnitScope_Input => {
                        host_object.input_stream_format = Some(stream_format);
                        // Для 3D Mixer: формат шины N задаётся
                        // scope=Input, element=N.
                        let bus = host_object.mixer_buses.entry(in_element).or_default();
                        bus.stream_format = Some(stream_format);
                    }
                    _ => log_dbg!(
                        "AudioUnitSetProperty StreamFormat: \
                         неподдерживаемая область (scope) {}",
                        in_scope
                    ),
                }
            }
            kAudioUnitProperty_SampleRate => {
                let rate: f64 = env.mem.read::<f64, false>(in_data.cast());
                host_object.global_stream_format.sample_rate = rate;
            }
            kAudioUnitProperty_MaximumFramesPerSlice => {
                let frames: u32 = env.mem.read::<u32, false>(in_data.cast());
                host_object.maximum_frames_per_slice = frames;
            }
            kAudioUnitProperty_MakeConnection => {
                let conn = env.mem.read::<AudioUnitConnection, false>(in_data.cast());
                let src_unit = conn.source_audio_unit;
                let src_out = conn.source_output_number;
                let dst_in = conn.dest_input_number;
                log_dbg!(
                    "AudioUnitSetProperty(MakeConnection) \
                     dest_unit={:?} dest_input={} \
                     src_unit={:?} src_output={}",
                    in_unit,
                    dst_in,
                    src_unit,
                    src_out
                );
                make_connection = Some((dst_in, src_unit));
            }
            kAudioOutputUnitProperty_EnableIO => {
                let enabled: u32 = env.mem.read::<u32, false>(in_data.cast());
                log_dbg!(
                    "AudioUnitSetProperty(EnableIO) \
                     unit={:?} scope={} element={} enabled={}",
                    in_unit,
                    in_scope,
                    in_element,
                    enabled
                );
                // Track RemoteIO input enablement (scope=Input, element=1) so
                // AudioUnitRender can fill the guest's buffers with real mic
                // samples from the host.
                if in_scope == kAudioUnitScope_Input && in_element == 1 {
                    let enable = enabled != 0;
                    // The host stream is refcounted, so only a real change
                    // may start or stop it.
                    if host_object.mic_input_enabled != enable {
                        host_object.mic_input_enabled = enable;
                        host_object.last_input_time = None;
                        if enable {
                            crate::audio::mic::start();
                            host_object.mic_cursor = crate::audio::mic::total_samples();
                        } else {
                            crate::audio::mic::stop();
                        }
                    }
                }
            }
            kAudioUnitProperty_ElementCount => {
                // Apple docs: kAudioUnitProperty_ElementCount (11)
                // Sets the number of input or output buses (elements) on a
                // multi-bus audio unit such as the 3D Mixer or Matrix Mixer.
                // scope=1 (Input) sets how many input buses exist;
                // scope=2 (Output) sets output bus count.
                // We pre-allocate the requested number of MixerBusState
                // entries so that subsequent per-bus Set/Get calls find
                // an existing entry rather than creating one on the fly.
                let count: u32 = env.mem.read::<u32, false>(in_data.cast());
                log_dbg!(
                    "AudioUnitSetProperty(ElementCount) \
                     unit={:?} scope={} element={} count={}",
                    in_unit,
                    in_scope,
                    in_element,
                    count
                );
                // Only the Input scope bus-count is meaningful for the
                // 3D Mixer / MultiChannelMixer.  Pre-populate entries so
                // that subsequent per-bus property calls find an existing slot.
                if in_scope == kAudioUnitScope_Input {
                    for bus_idx in 0..count {
                        host_object.mixer_buses.entry(bus_idx).or_default();
                    }
                }
                // Output / Global element counts are accepted silently —
                // there is nothing extra to initialise on our side.
            }
            kAudioUnitProperty_AudioChannelLayout => {
                // Сохраняем сырые байты макета каналов (например,
                // 32-байтовый layout с одним AudioChannelDescription) —
                // возвращаем их затем через AudioUnitGetProperty.
                if !in_data.is_null() && in_data_size > 0 {
                    let bytes = env
                        .mem
                        .bytes_at(in_data.cast(), in_data_size)
                        .to_vec();
                    host_object
                        .audio_channel_layouts
                        .insert((in_scope, in_element), bytes);
                } else {
                    host_object
                        .audio_channel_layouts
                        .remove(&(in_scope, in_element));
                }
            }
            kAudioUnitProperty_ShouldAllocateBuffer => {
                // kAudioUnitProperty_ShouldAllocateBuffer (51): UInt32-флаг
                // на (scope, element) — хост просит/не просит, чтобы юнит
                // сам выделял буферы. Запоминаем, чтобы GET вернул то же.
                if !in_data.is_null() && in_data_size >= guest_size_of::<u32>() {
                    let flag: u32 = env.mem.read::<u32, false>(in_data.cast());
                    host_object
                        .should_allocate_buffers
                        .insert((in_scope, in_element), flag);
                }
            }
            _ => {
                log!(
                    "AudioUnitSetProperty: UNHANDLED property {} \
                     (unit={:?}, scope={}, element={}, size={})",
                    in_id,
                    in_unit,
                    in_scope,
                    in_element,
                    in_data_size
                );
            }
        }
    } // Конец заимствования host_object и env.framework_state

    // Теперь безопасно вызываем OpenAL
    if let Some((source, params)) = update_al_distance {
        let context = env
            .framework_state
            .audio_toolbox
            .make_al_context_current(&mut env.openal_manager);
        unsafe {
            context.Sourcef(source, AL_REFERENCE_DISTANCE, params.reference_distance);
            context.Sourcef(source, AL_MAX_DISTANCE, params.maximum_distance);
            context.Sourcef(source, AL_ROLLOFF_FACTOR, params.rolloff_factor);
        }
    }

    if set_up_running_unit {
        setup_audio_unit_for_render(env, in_unit);
    }
    if let Some((dest_input, source)) = make_connection {
        connect_audio_units(env, in_unit, dest_input, source);
    }

    // Audio Unit Services notifies property listeners synchronously after a
    // successful property write. The listener snapshot is taken by the
    // helper, so callbacks may safely re-enter Audio Unit Services.
    notify_audio_unit_property(env, in_unit, in_id, in_scope, in_element);

    0
}

// =========================================================================
// MARK: - Connections (kAudioUnitProperty_MakeConnection)
// =========================================================================
//
// Every unit with a render callback is played through OpenAL sources of its
// own and OpenAL mixes them, so a connection doesn't carry audio. What it
// decides is whether a unit is pulled at all: on iOS a unit only renders while
// a running output unit pulls on it, directly or through other units (e.g.
// per-voice converters feeding a mixer feeding RemoteIO, as built by hand in
// Plants vs. Zombies HD instead of with an AUGraph).

/// The units connected to the inputs of `unit`.
fn units_feeding(env: &mut Environment, unit: AudioUnit) -> Vec<AudioUnit> {
    audio_components::State::get(&mut env.framework_state)
        .connections
        .iter()
        .filter(|((dest, _), _)| *dest == unit)
        .map(|(_, src)| *src)
        .collect()
}

/// Whether `unit` is, or feeds into, an output unit that has been started.
fn feeds_running_output(env: &mut Environment, unit: AudioUnit) -> bool {
    let state = audio_components::State::get(&mut env.framework_state);
    let mut pending = vec![unit];
    let mut visited = Vec::new();
    while let Some(unit) = pending.pop() {
        if visited.contains(&unit) {
            continue;
        }
        visited.push(unit);
        let is_running_output = state
            .audio_component_instances
            .get(&unit)
            .is_some_and(|obj| {
                obj.started
                    && obj
                        .component_desc
                        .is_some_and(|(component_type, _, _)| component_type == fourcc(b"auou"))
            });
        if is_running_output {
            return true;
        }
        pending.extend(
            state
                .connections
                .iter()
                .filter(|(_, src)| **src == unit)
                .map(|((dest, _), _)| *dest),
        );
    }
    false
}

/// Start or stop rendering every unit feeding `unit`.
fn set_upstream_units_running(env: &mut Environment, unit: AudioUnit, running: bool) {
    let sources = units_feeding(env, unit);
    set_units_running(env, sources, running, 0);
}

/// Start or stop rendering `units` and every unit feeding them.
fn set_units_running(env: &mut Environment, units: Vec<AudioUnit>, running: bool, depth: u32) {
    // Core Audio rejects connection cycles; don't loop forever on one anyway.
    if depth > 16 {
        return;
    }
    for unit in units {
        if running {
            let needs_start = audio_components::State::get(&mut env.framework_state)
                .audio_component_instances
                .get(&unit)
                .is_some_and(|obj| {
                    !obj.started
                        && (obj.render_callback.is_some()
                            || obj.mixer_buses.values().any(|bus| bus.render_callback.is_some()))
                });
            if needs_start {
                setup_audio_unit_for_render(env, unit);
            }
        } else if let Some(obj) = audio_components::State::get(&mut env.framework_state)
            .audio_component_instances
            .get_mut(&unit)
        {
            // Stop pulling on the callbacks. The OpenAL sources are kept so
            // that what is already queued plays out, and are reused when the
            // unit is connected again.
            obj.started = false;
            obj.last_render_time = None;
            for bus in obj.mixer_buses.values_mut() {
                bus.last_render_time = None;
            }
        }
        let sources = units_feeding(env, unit);
        set_units_running(env, sources, running, depth + 1);
    }
}

fn connect_audio_units(env: &mut Environment, dest: AudioUnit, dest_input: u32, source: AudioUnit) {
    let connections = &mut audio_components::State::get(&mut env.framework_state).connections;
    let old_source = if source.is_null() {
        connections.remove(&(dest, dest_input))
    } else {
        connections.insert((dest, dest_input), source)
    };
    if let Some(old_source) = old_source.filter(|&old| old != source) {
        if !feeds_running_output(env, old_source) {
            set_units_running(env, vec![old_source], false, 0);
        }
    }
    if !source.is_null() && feeds_running_output(env, dest) {
        set_units_running(env, vec![source], true, 0);
    }
    if !source.is_null() {
        apply_mixer_bus_gain_and_rate(env, dest, dest_input);
    }
}

/// Apply a mixer input bus's gain and playback rate to the OpenAL sources
/// playing it: the bus's own (if it has a render callback) and those of the
/// unit connected to it. Real mixers apply them while mixing, but here each
/// input is mixed by OpenAL.
fn apply_mixer_bus_gain_and_rate(env: &mut Environment, mixer: AudioUnit, bus_id: u32) {
    let state = audio_components::State::get(&mut env.framework_state);
    let Some(unit) = state.audio_component_instances.get(&mixer) else {
        return;
    };
    let Some(bus) = unit.mixer_buses.get(&bus_id)
    else {
        return;
    };
    let gain = bus.volume * 10f32.powf(unit.mixer_output_gain_db / 20.0);
    let rate = bus.playback_rate;
    let mut sources: Vec<ALuint> = bus.al_source.into_iter().collect();
    if let Some(source_unit) = state
        .connections
        .get(&(mixer, bus_id))
        .and_then(|unit| state.audio_component_instances.get(unit))
    {
        sources.extend(source_unit.al_source);
        sources.extend(
            source_unit
                .mixer_buses
                .values()
                .filter_map(|bus| bus.al_source),
        );
    }
    if sources.is_empty() {
        return;
    }
    let context = env
        .framework_state
        .audio_toolbox
        .make_al_context_current(&mut env.openal_manager);
    for source in sources {
        unsafe {
            context.Sourcef(source, AL_GAIN, gain.max(0.0));
            // OpenAL accepts any positive pitch; Core Audio clamps the rate
            // to 0.5-2.
            context.Sourcef(source, AL_PITCH, rate.clamp(0.5, 2.0));
        }
    }
}

// =========================================================================
// MARK: - Получение свойств AudioUnit
// =========================================================================

/// Вспомогательная функция: безопасная запись значения в гостевую память.
/// Если указатель нулевой — запись пропускается (API допускает NULL).
fn write_if_nonnull<T: crate::mem::SafeWrite>(env: &mut Environment, ptr: MutPtr<T>, value: T) {
    if !ptr.is_null() {
        env.mem.write(ptr, value);
    }
}

/// NSNumber (int32) для построения CFDictionary вроде kAudioUnitProperty_ClassInfo.
/// Возвращает автоназначенный объект: словарь при вставке сделает retain.
fn ns_number_from_i32(env: &mut Environment, value: i32) -> id {
    let num: id = msg_class![env; NSNumber alloc];
    let num = msg![env; num initWithInt:value];
    autorelease(env, num)
}

fn AudioUnitGetProperty(
    env: &mut Environment,
    in_unit: AudioUnit,
    in_id: AudioUnitPropertyID,
    in_scope: AudioUnitScope,
    in_element: AudioUnitElement,
    out_data: MutVoidPtr,
    io_data_size: MutPtr<u32>,
) -> OSStatus {
    log_dbg!(
        "AudioUnitGetProperty(unit={:?}, prop={}, scope={}, element={})",
        in_unit,
        in_id,
        in_scope,
        in_element
    );
    // Описание компонента (type, subtype, manufacturer) инстанса. Нужно для
    // kAudioUnitProperty_ClassInfo; при отсутствии инстанса — как и раньше,
    // сразу возвращаем paramErr.
    let component_desc = {
        let state = audio_components::State::get(&mut env.framework_state);
        match state.audio_component_instances.get(&in_unit) {
            Some(host) => host.component_desc,
            None => return paramErr,
        }
    };
    if in_id == kAudioUnitProperty_ClassInfo {
        // Возвращаем CFDictionaryRef (правило Create — гость сам вызывает
        // CFRelease): словарь-идентификатор юнита, как в AUPreset'е.
        // Обрабатываем до заимствования host_object, т.к. построение
        // NSDictionary требует полного &mut env.
        let (ctype, csub, cman) = component_desc.unwrap_or((0, 0, 0));
        if !out_data.is_null() {
            // Вложенные вызовы с &mut Environment запрещены — сначала
            // создаём объект, затем отдельно отдаём его в autorelease.
            let key_type = ns_string::from_rust_string(env, "type".to_string());
            let key_type = autorelease(env, key_type);
            let key_subtype = ns_string::from_rust_string(env, "subtype".to_string());
            let key_subtype = autorelease(env, key_subtype);
            let key_manufacturer = ns_string::from_rust_string(env, "manufacturer".to_string());
            let key_manufacturer = autorelease(env, key_manufacturer);
            let val_type = ns_number_from_i32(env, ctype as i32);
            let val_subtype = ns_number_from_i32(env, csub as i32);
            let val_manufacturer = ns_number_from_i32(env, cman as i32);
            let dict = dict_from_keys_and_objects(
                env,
                &[
                    (key_type, val_type),
                    (key_subtype, val_subtype),
                    (key_manufacturer, val_manufacturer),
                ],
            );
            write_if_nonnull(env, out_data.cast(), dict);
        }
        write_if_nonnull(env, io_data_size, guest_size_of::<MutVoidPtr>());
        return 0;
    }

    let Some(host_object) = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get_mut(&in_unit)
    else {
        return paramErr;
    };

    match in_id {
        kAudioUnitProperty_MaximumFramesPerSlice => {
            let v = host_object.maximum_frames_per_slice;
            write_if_nonnull(env, out_data.cast(), v);
            write_if_nonnull(env, io_data_size, guest_size_of::<u32>());
        }
        kAudioUnitProperty_StreamFormat => {
            // Для scope=Input сначала смотрим per-bus формат
            // (element=N соответствует шине N у MultiChannelMixer/3DMixer),
            // затем input_stream_format, затем global_stream_format.
            // Для любых других scope — аналогично, но без bus-lookup.
            let fmt = match in_scope {
                kAudioUnitScope_Input => host_object
                    .mixer_buses
                    .get(&in_element)
                    .and_then(|b| b.stream_format)
                    .or(host_object.input_stream_format)
                    .unwrap_or(host_object.global_stream_format),
                kAudioUnitScope_Output => host_object
                    .output_stream_format
                    .unwrap_or(host_object.global_stream_format),
                _ => host_object.global_stream_format,
            };
            // out_data может быть NULL — в таком случае игра просто
            // запрашивает размер (см. документацию AudioUnitGetProperty).
            write_if_nonnull(env, out_data.cast(), fmt);
            write_if_nonnull(
                env,
                io_data_size,
                guest_size_of::<AudioStreamBasicDescription>(),
            );
        }
        kAudioUnitProperty_SampleRate => {
            let rate = host_object.global_stream_format.sample_rate;
            write_if_nonnull(env, out_data.cast(), rate);
            write_if_nonnull(env, io_data_size, guest_size_of::<f64>());
        }
        kAudioUnitProperty_ElementCount => {
            // Возвращаем количество шин микшера или 1 как дефолт.
            let count = if !host_object.mixer_buses.is_empty() {
                host_object.mixer_buses.len() as u32
            } else {
                1u32
            };
            write_if_nonnull(env, out_data.cast(), count);
            write_if_nonnull(env, io_data_size, guest_size_of::<u32>());
        }
        kAudioOutputUnitProperty_IsRunning => {
            let running: u32 = if host_object.started { 1 } else { 0 };
            write_if_nonnull(env, out_data.cast(), running);
            write_if_nonnull(env, io_data_size, guest_size_of::<u32>());
        }
        kAudioUnitProperty_Latency => {
            // Возвращаем нулевую задержку как заглушку.
            write_if_nonnull(env, out_data.cast(), 0.0f64);
            write_if_nonnull(env, io_data_size, guest_size_of::<f64>());
        }
        kAudioUnitProperty_LastRenderError => {
            write_if_nonnull(env, out_data.cast(), 0u32);
            write_if_nonnull(env, io_data_size, guest_size_of::<u32>());
        }
        kAudioUnitProperty_ShouldAllocateBuffer => {
            let flag = host_object
                .should_allocate_buffers
                .get(&(in_scope, in_element))
                .copied()
                .unwrap_or(1);
            write_if_nonnull(env, out_data.cast(), flag);
            write_if_nonnull(env, io_data_size, guest_size_of::<u32>());
        }
        kAudioUnitProperty_InPlaceProcessing
        | kAudioUnitProperty_BypassEffect => {
            // Булевые свойства — возвращаем 1 (да/включено) как заглушку.
            write_if_nonnull(env, out_data.cast(), 1u32);
            write_if_nonnull(env, io_data_size, guest_size_of::<u32>());
        }
        kAudioOutputUnitProperty_HasIO => {
            // IO активен по умолчанию.
            write_if_nonnull(env, out_data.cast(), 1u32);
            write_if_nonnull(env, io_data_size, guest_size_of::<u32>());
        }
        kAudioUnitProperty_AudioChannelLayout => {
            // Ранее записанные через SetProperty сырые байты, либо дефолтный
            // 12-байтовый заголовок (mChannelLayoutTag=0 → UseChannelDescriptions).
            let default_layout = [0u8; 12];
            let bytes: &[u8] = host_object
                .audio_channel_layouts
                .get(&(in_scope, in_element))
                .map(Vec::as_slice)
                .unwrap_or(&default_layout);
            let full_len = bytes.len() as u32;
            if !out_data.is_null() {
                let capacity = if io_data_size.is_null() {
                    full_len
                } else {
                    env.mem.read::<u32, true>(io_data_size)
                };
                let copy_len = std::cmp::min(full_len, capacity) as usize;
                let dst = env.mem.bytes_at_mut(out_data.cast(), copy_len as u32);
                dst.copy_from_slice(&bytes[..copy_len]);
            }
            write_if_nonnull(env, io_data_size, full_len);
        }
        _ => {
            log!(
                "AudioUnitGetProperty: UNHANDLED property {} \
                 (unit={:?}, scope={}, element={})",
                in_id,
                in_unit,
                in_scope,
                in_element
            );
            // Записываем размер 0, чтобы гость не читал мусор.
            write_if_nonnull(env, io_data_size, 0u32);
            return -1;
        }
    }
    0
}

fn AudioUnitGetPropertyInfo(
    env: &mut Environment,
    in_unit: AudioUnit,
    in_id: AudioUnitPropertyID,
    in_scope: AudioUnitScope,
    in_element: AudioUnitElement,
    out_data_size: MutPtr<u32>,
    out_writable: MutPtr<bool>,
) -> OSStatus {
    // Размер ранее записанного макета каналов (или дефолтные 12 байт).
    let channel_layout_size = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get(&in_unit)
        .and_then(|h| h.audio_channel_layouts.get(&(in_scope, in_element)))
        .map(|bytes| bytes.len() as u32)
        .unwrap_or(12);

    let (size, writable) = match in_id {
        kAudioUnitProperty_StreamFormat => (guest_size_of::<AudioStreamBasicDescription>(), true),
        kAudioUnitProperty_SampleRate => (guest_size_of::<f64>(), true),
        kAudioUnitProperty_MaximumFramesPerSlice => (guest_size_of::<u32>(), true),
        kAudioUnitProperty_ElementCount => (guest_size_of::<u32>(), true),
        kAudioOutputUnitProperty_IsRunning => (guest_size_of::<u32>(), false),
        kAudioOutputUnitProperty_HasIO => (guest_size_of::<u32>(), true),
        kAudioUnitProperty_Latency => (guest_size_of::<f64>(), false),
        kAudioUnitProperty_LastRenderError => (guest_size_of::<u32>(), false),
        kAudioUnitProperty_ShouldAllocateBuffer
        | kAudioUnitProperty_InPlaceProcessing
        | kAudioUnitProperty_BypassEffect => (guest_size_of::<u32>(), true),
        kAudioUnitProperty_ClassInfo => (guest_size_of::<MutVoidPtr>(), false),
        kAudioUnitProperty_AudioChannelLayout => (channel_layout_size, true),
        _ => {
            log_once!(
                "Warning: AudioUnitGetPropertyInfo: unknown property {}",
                in_id
            );
            return -1;
        }
    };

    if !out_data_size.is_null() {
        env.mem.write(out_data_size, size);
    }
    if !out_writable.is_null() {
        env.mem.write(out_writable, writable);
    }
    0
}

// =========================================================================
// MARK: - Получение/установка параметров (Parameters)
// =========================================================================

fn AudioUnitSetParameter(
    env: &mut Environment,
    in_unit: AudioUnit,
    in_id: AudioUnitParameterID,
    in_scope: AudioUnitScope,
    in_element: AudioUnitElement,
    in_value: AudioUnitParameterValue,
    _in_offset: u32,
) -> OSStatus {
    log_dbg!(
        "AudioUnitSetParameter(unit={:?}, param={}, scope={}, \
         element={}, value={})",
        in_unit,
        in_id,
        in_scope,
        in_element,
        in_value
    );
    let mut update_al_pos = None;
    let mut changed_buses = Vec::new();

    // Ограничиваем область видимости заимствования
    {
        let Some(host_object) = audio_components::State::get(&mut env.framework_state)
            .audio_component_instances
            .get_mut(&in_unit)
        else {
            return paramErr;
        };

        match in_id {
            k3DMixerParam_Azimuth | k3DMixerParam_Elevation | k3DMixerParam_Distance => {
                let bus = host_object.mixer_buses.entry(in_element).or_default();
                if in_id == k3DMixerParam_Azimuth {
                    let radians = in_value.to_radians();
                    bus.position[0] = radians.sin();
                    bus.position[2] = -radians.cos();
                } else if in_id == k3DMixerParam_Elevation {
                    let radians = in_value.to_radians();
                    bus.position[1] = radians.sin();
                }

                // Сохраняем значения для OpenAL
                if let Some(source) = bus.al_source {
                    update_al_pos = Some((source, bus.position));
                }
            }
            k3DMixerParam_Gain
                if in_scope == kAudioUnitScope_Output
                    && in_element == 0
                    && host_object.component_desc.is_some_and(|(_, sub_type, _)| {
                        sub_type == fourcc(b"3dem")
                    }) =>
            {
                host_object.mixer_output_gain_db = in_value;
                changed_buses.extend(host_object.mixer_buses.keys().copied());
            }
            k3DMixerParam_Gain | k3DMixerParam_PlaybackRate
                if in_scope == kAudioUnitScope_Input
                    && host_object.component_desc.is_some_and(|(_, sub_type, _)| {
                        sub_type == fourcc(b"3dem") || sub_type == fourcc(b"mcmx")
                    }) =>
            {
                let bus = host_object.mixer_buses.entry(in_element).or_default();
                if in_id == k3DMixerParam_Gain {
                    // The gain is in decibels.
                    bus.volume = 10f32.powf(in_value / 20.0);
                } else {
                    bus.playback_rate = in_value;
                }
                changed_buses.push(in_element);
            }
            _ => {
                log_once!(
                    "Warning: AudioUnitSetParameter unsupported param {} \
                     (scope={}, element={})",
                    in_id,
                    in_scope,
                    in_element
                );
            }
        }
    } // Конец заимствования

    for bus in changed_buses {
        apply_mixer_bus_gain_and_rate(env, in_unit, bus);
    }

    // Теперь безопасно вызываем OpenAL
    if let Some((source, pos)) = update_al_pos {
        let context = env
            .framework_state
            .audio_toolbox
            .make_al_context_current(&mut env.openal_manager);
        unsafe {
            context.Source3f(source, AL_POSITION, pos[0], pos[1], pos[2]);
        }
    }

    0
}

fn AudioUnitGetParameter(
    env: &mut Environment,
    in_unit: AudioUnit,
    in_id: AudioUnitParameterID,
    in_scope: AudioUnitScope,
    in_element: AudioUnitElement,
    out_value: MutPtr<AudioUnitParameterValue>,
) -> OSStatus {
    let val = {
        let Some(host_object) = audio_components::State::get(&mut env.framework_state)
            .audio_component_instances
            .get(&in_unit)
        else {
            return paramErr;
        };
        if in_id == k3DMixerParam_Gain
            && in_scope == kAudioUnitScope_Output
            && in_element == 0
            && host_object.component_desc.is_some_and(|(_, ty, _)| ty == fourcc(b"3dem"))
        {
            host_object.mixer_output_gain_db
        } else if let Some(bus) = host_object.mixer_buses.get(&in_element) {
            match in_id {
                k3DMixerParam_Gain => 20.0 * bus.volume.max(1e-8).log10(),
                k3DMixerParam_PlaybackRate => bus.playback_rate,
                k3DMixerParam_Azimuth => bus.position[0].atan2(-bus.position[2]).to_degrees(),
                k3DMixerParam_Elevation => bus.position[1].clamp(-1.0, 1.0).asin().to_degrees(),
                k3DMixerParam_Distance => bus.distance_params.reference_distance,
                _ => {
                    log_once!(
                        "Warning: AudioUnitGetParameter unsupported param {} \
                         (scope={}, element={}); returning 1.0",
                        in_id,
                        in_scope,
                        in_element
                    );
                    1.0
                }
            }
        } else {
            log_once!(
                "Warning: AudioUnitGetParameter param {} (scope={}, \
                 element={}) has no bus state; returning 1.0",
                in_id,
                in_scope,
                in_element
            );
            1.0
        }
    };
    if !out_value.is_null() {
        env.mem.write(out_value, val);
    }
    0
}

fn AudioUnitScheduleParameters(
    _e: &mut Environment,
    _u: AudioUnit,
    _p: ConstVoidPtr,
    _n: u32,
) -> OSStatus {
    log_once!("Warning: AudioUnitScheduleParameters is a no-op stub");
    0
}

fn AudioUnitReset(
    env: &mut Environment,
    in_unit: AudioUnit,
    _s: AudioUnitScope,
    _e: AudioUnitElement,
) -> OSStatus {
    if let Some(obj) = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get_mut(&in_unit)
    {
        obj.last_render_time = None;
    }
    0
}

// =========================================================================
// MARK: - Запуск / Остановка AudioOutputUnit
// =========================================================================

fn AudioOutputUnitStart(env: &mut Environment, ci: AudioUnit) -> OSStatus {
    let has_callback = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get(&ci)
        .map(|o| o.render_callback.is_some() || !o.mixer_buses.is_empty())
        .unwrap_or(false);
    log_once!(
        "AudioOutputUnitStart({:?}) callback_or_buses={}, render_thread_override={:?}",
        ci,
        has_callback,
        env.options.audio_unit_render_thread
    );
    if !au_graph::start_graph_for_output(env, ci) {
        setup_audio_unit_for_render(env, ci);
    }
    set_upstream_units_running(env, ci, true);
    0
}

/// Подготовить AudioUnit к работе в run-loop'e: завести OpenAL-источник для
/// прямого render-callback'а (если он есть) и/или для каждой input-шины
/// 3D-Mixer'а (если callback'и заданы через
/// `AUGraphSetNodeInputCallback`).
/// Используется как из `AudioOutputUnitStart`, так и из `AUGraphStart`.
pub fn setup_audio_unit_for_render(env: &mut Environment, ci: AudioUnit) {
    // Сначала собираем номера шин, у которых есть callback, но ещё нет
    // OpenAL-источника, чтобы обойтись без двойного `&mut`.
    let bus_ids_needing_source: Vec<u32> = {
        let state = audio_components::State::get(&mut env.framework_state);
        let Some(obj) = state.audio_component_instances.get(&ci) else {
            return;
        };
        obj.mixer_buses
            .iter()
            .filter_map(|(id, bus)| {
                if bus.render_callback.is_some() && bus.al_source.is_none() {
                    Some(*id)
                } else {
                    None
                }
            })
            .collect()
    };

    let was_started = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get(&ci)
        .map(|obj| obj.started)
        .unwrap_or(false);

    let need_unit_source = {
        let state = audio_components::State::get(&mut env.framework_state);
        let Some(obj) = state.audio_component_instances.get(&ci) else {
            return;
        };
        obj.al_source.is_none()
    };

    let context = env
        .framework_state
        .audio_toolbox
        .al_context
        .make_al_context_current(&mut env.openal_manager);

    let unit_source: Option<ALuint> = if need_unit_source {
        let mut s: ALuint = 0;
        unsafe {
            context.GenSources(1, &mut s);
            context.SourcePlay(s);
        }
        Some(s)
    } else {
        None
    };

    let mut bus_sources: Vec<(u32, ALuint)> = Vec::with_capacity(bus_ids_needing_source.len());
    for bus_id in &bus_ids_needing_source {
        let mut s: ALuint = 0;
        unsafe {
            context.GenSources(1, &mut s);
            context.SourcePlay(s);
        }
        bus_sources.push((*bus_id, s));
    }
    drop(context);

    let now = Instant::now();
    {
        let state = audio_components::State::get(&mut env.framework_state);
        let Some(obj) = state.audio_component_instances.get_mut(&ci) else {
            return;
        };
        if let Some(s) = unit_source {
            obj.al_source = Some(s);
        }
        for (bus_id, src) in bus_sources {
            if let Some(bus) = obj.mixer_buses.get_mut(&bus_id) {
                bus.al_source = Some(src);
                if bus.last_render_time.is_none() {
                    bus.last_render_time = Some(now);
                }
            }
        }
        if obj.last_render_time.is_none() {
            obj.last_render_time = Some(now);
        }
        obj.started = true;
    }

    // Guests can set gain before OpenAL sources have been allocated.
    let state = audio_components::State::get(&mut env.framework_state);
    let buses: Vec<_> = state.audio_component_instances[&ci]
        .mixer_buses
        .keys()
        .copied()
        .collect();
    for bus in buses {
        apply_mixer_bus_gain_and_rate(env, ci, bus);
    }
    if !was_started {
        notify_audio_unit_is_running(env, ci);
    }
    let Some(unit) = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get(&ci)
    else {
        return;
    };
    // Setting the stream format also creates a bus, even if the callback
    // lives on the unit. RemoteIO can register it on input bus zero too.
    let direct_output = unit.initialized
        && !unit.mic_input_enabled
        && unit
            .component_desc
            .is_some_and(|(_, subtype, _)| subtype == fourcc(b"rioc"))
        && (unit.render_callback.is_some()
            || unit
                .mixer_buses
                .get(&0)
                .is_some_and(|bus| bus.render_callback.is_some()));
    if env.options.audio_unit_render_thread.unwrap_or(direct_output) {
        start_audio_unit_render_thread(env, ci);
    }
}

// A worker owns the callback even when the app spins a nested run loop.
pub fn render_audio_unit_on_run_loop(env: &mut Environment, unit: AudioUnit) {
    if audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get(&unit)
        .is_some_and(|state| state.render_thread.is_none())
    {
        render_audio_unit(env, unit);
    }
}

// Apple's render callbacks run asynchronously on a real-time audio thread:
// https://developer.apple.com/library/archive/documentation/MusicAudio/Conceptual/AudioUnitHostingGuide_iOS/AudioUnitHostingFundamentals/AudioUnitHostingFundamentals.html
// Driving them only from NSRunLoop deadlocks FMOD's blocking bank load before
// UIApplicationMain reaches that loop. Use a cooperative guest thread so the
// callbacks can run while the main thread is asleep or waiting on a semaphore.
fn start_audio_unit_render_thread(env: &mut Environment, unit: AudioUnit) {
    let Some(state) = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get(&unit)
    else {
        return;
    };
    if state.render_thread.is_some() {
        return;
    }
    let routine = env
        .dyld
        .create_proc_address(
            &mut env.mem,
            &mut env.cpu,
            "_touchHLE_audio_unit_render_thread",
        )
        .unwrap();
    let thread = env.new_thread(routine, unit.cast(), 128 * 1024, None);
    audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get_mut(&unit)
        .unwrap()
        .render_thread = Some(thread);
    log!("Audio Unit {:?} rendering on guest thread {}", unit, thread);
}

/// Internal entry point for the guest audio worker, not an iOS API.
fn touchHLE_audio_unit_render_thread(env: &mut Environment, unit: AudioUnit) -> MutVoidPtr {
    let mut previous = Instant::now();
    let mut peak_since = previous;
    // Prime with the full six-buffer reserve until the first observation window ends.
    let mut poll_delay = Duration::MAX;
    loop {
        let Some(state) = audio_components::State::get(&mut env.framework_state)
            .audio_component_instances
            .get(&unit)
        else {
            break;
        };
        // A disposed handle can be reused before this worker next runs.
        if state.render_thread != Some(env.current_thread) {
            break;
        }
        let now = Instant::now();
        if state.initialized && state.started {
            // A single slow presentation should not force three seconds
            // of maximum queue depth. Size the reserve in PCM time for
            // the longest recent delay, including time spent in callbacks.
            let gap = now.duration_since(previous);
            if gap >= poll_delay || now.duration_since(peak_since) >= Duration::from_secs(3) {
                poll_delay = gap;
                peak_since = now;
            }
            let schedule = RenderSchedule::Worker(poll_delay);
            render_output(env, unit, schedule);
        } else {
            peak_since = now;
            poll_delay = Duration::MAX;
        }
        previous = now;
        env.sleep_guest(Duration::from_millis(5));
    }
    MutVoidPtr::null()
}

fn AudioOutputUnitStop(env: &mut Environment, ci: AudioUnit) -> OSStatus {
    au_graph::stop_graph_for_output(env, ci);
    set_upstream_units_running(env, ci, false);
    let was_started = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get(&ci)
        .map(|obj| obj.started)
        .unwrap_or(false);

    let result = {
        let at_state = &mut env.framework_state.audio_toolbox;
        let context = at_state
            .al_context
            .make_al_context_current(&mut env.openal_manager);

        if let Some(audio_unit_state) = at_state
            .audio_components
            .audio_component_instances
            .get_mut(&ci)
        {
            audio_unit_state.started = false;
            audio_unit_state.last_render_time = None;
            audio_unit_state.last_input_time = None;
            if let Some(al_source) = audio_unit_state.al_source.take() {
                unsafe {
                    context.SourceStop(al_source);
                    context.DeleteSources(1, &al_source);
                }
            }
            for bus in audio_unit_state.mixer_buses.values_mut() {
                bus.last_render_time = None;
                if let Some(al_source) = bus.al_source.take() {
                    unsafe {
                        context.SourceStop(al_source);
                        context.DeleteSources(1, &al_source);
                    }
                }
            }
            let _ = unsafe { context.GetError() };
            0
        } else {
            -1
        }
    };

    if result == 0 && was_started {
        notify_audio_unit_is_running(env, ci);
    }
    result
}

// =========================================================================
// MARK: - Рендеринг (Render)
// =========================================================================

pub fn AudioUnitAddRenderNotify(
    env: &mut Environment,
    u: AudioUnit,
    p: AURenderCallback,
    r: ConstVoidPtr,
) -> OSStatus {
    log_dbg!(
        "AudioUnitAddRenderNotify(unit={:?}, proc={:?}, ref_con={:?})",
        u,
        p,
        r
    );
    if p.to_ptr().is_null() {
        return paramErr;
    }
    if let Some(obj) = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get_mut(&u)
    {
        obj.render_notifies.push((p, r));
    }
    0
}
pub fn AudioUnitRemoveRenderNotify(
    env: &mut Environment,
    u: AudioUnit,
    p: AURenderCallback,
    r: ConstVoidPtr,
) -> OSStatus {
    log_dbg!(
        "AudioUnitRemoveRenderNotify(unit={:?}, proc={:?}, ref_con={:?})",
        u,
        p,
        r
    );
    if let Some(obj) = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get_mut(&u)
    {
        obj.render_notifies
            .retain(|(proc, ref_con)| proc.to_ptr() != p.to_ptr() || *ref_con != r);
    }
    0
}

/// Invoke every render notify registered on this unit, mimicking CoreAudio's
/// pre/post-render notification pass. `action_flags_ptr` is written with
/// `flag` before each call so guest code can tell the phases apart; the
/// remaining arguments mirror the AURenderCallback signature.
fn call_render_notifies(
    env: &mut Environment,
    audio_unit: AudioUnit,
    action_flags_ptr: MutPtr<u32>,
    flag: u32,
    timestamp: ConstVoidPtr,
    bus: u32,
    frames: u32,
    io_data: MutVoidPtr,
) {
    let notifies: Vec<(GuestFunction, ConstVoidPtr)> = {
        let obj = audio_components::State::get(&mut env.framework_state)
            .audio_component_instances
            .get(&audio_unit);
        match obj {
            Some(obj) if !obj.render_notifies.is_empty() => obj
                .render_notifies
                .iter()
                .map(|(proc, ref_con)| (*proc, *ref_con))
                .collect(),
            _ => return,
        }
    };
    env.mem.write(action_flags_ptr, flag);
    for (proc, ref_con) in notifies {
        let _: OSStatus = proc.call_from_host(
            env,
            (ref_con, action_flags_ptr, timestamp, bus, frames, io_data),
        );
    }
}

fn AudioUnitRender(
    env: &mut Environment,
    in_unit: AudioUnit,
    io_action_flags: MutPtr<u32>,
    in_time_stamp: ConstVoidPtr,
    in_bus_number: u32,
    in_number_frames: u32,
    io_data: MutVoidPtr,
) -> OSStatus {
    // RemoteIO input: when the guest enabled the input element (scope=Input,
    // element=1) the io_data AudioBufferList is meant to be filled with fresh
    // microphone samples.
    let (mic_enabled, callback) = {
        let at = &mut env.framework_state.audio_toolbox;
        match at.audio_components.audio_component_instances.get(&in_unit) {
            Some(obj) => {
                let bus_cb = obj
                    .mixer_buses
                    .get(&in_bus_number)
                    .and_then(|b| b.render_callback);
                (obj.mic_input_enabled, bus_cb.or(obj.render_callback))
            }
            None => (false, None),
        }
    };
    if mic_enabled && in_bus_number == 1 {
        // Pulling captured audio doesn't render the output element.
        fill_mic_input(env, in_unit, in_bus_number, in_number_frames, io_data);
        return 0;
    }

    if !io_data.is_null() && in_number_frames > 0 {
        if let Some(cb) = callback {
            let tmp_flags = if io_action_flags.is_null() {
                Some(env.mem.alloc_and_write(0u32))
            } else {
                None
            };
            let flags_ptr = tmp_flags.unwrap_or(io_action_flags);
            let tmp_ts = if in_time_stamp.is_null() {
                let sample_time = audio_components::State::get(&mut env.framework_state)
                    .audio_component_instances
                    .get(&in_unit)
                    .map(|o| o.sample_time)
                    .unwrap_or(0.0);
                Some(alloc_render_timestamp(env, sample_time))
            } else {
                None
            };
            let ts_ptr = tmp_ts.map(|p| p.cast_const()).unwrap_or(in_time_stamp);
            let input_proc = cb.input_proc;
            let input_proc_ref_con = cb.input_proc_ref_con;
            let status: OSStatus = input_proc.call_from_host(
                env,
                (
                    input_proc_ref_con,
                    flags_ptr,
                    ts_ptr,
                    in_bus_number,
                    in_number_frames,
                    io_data,
                ),
            );
            if let Some(p) = tmp_flags {
                env.mem.free(p.cast_void());
            }
            if let Some(p) = tmp_ts {
                env.mem.free(p);
            }
            return status;
        }
    }

    render_audio_unit(env, in_unit);
    0
}

/// Fill the caller-provided `AudioBufferList` at `io_data` with microphone
/// PCM, converted to the client format of the input element.
/// `mic_input_enabled` is
/// tracked per instance from kAudioOutputUnitProperty_EnableIO writes.
fn fill_mic_input(
    env: &mut Environment,
    audio_unit: AudioUnit,
    bus_number: u32,
    frames: u32,
    io_data: MutVoidPtr,
) {
    if io_data.is_null() || frames == 0 {
        return;
    }
    let mic_enabled = {
        let at = &mut env.framework_state.audio_toolbox;
        at.audio_components
            .audio_component_instances
            .get(&audio_unit)
            .map(|obj| obj.mic_input_enabled)
            .unwrap_or(false)
    };
    if !mic_enabled || bus_number != 1 {
        return;
    }
    let stream_format = {
        let at = &mut env.framework_state.audio_toolbox;
        at.audio_components
            .audio_component_instances
            .get(&audio_unit)
            .and_then(|obj| obj.mic_stream_format.or(obj.input_stream_format))
            .unwrap_or_else(|| {
                at.audio_components
                    .audio_component_instances
                    .get(&audio_unit)
                    .map(|obj| obj.global_stream_format)
                    .unwrap()
            })
    };

    // Pull a chunk of 16-bit mono host PCM and resample it to the unit's
    // sample rate (naive linear interpolation is plenty for voice).
    let host_rate = crate::android_media::MIC_SAMPLE_RATE as f64;
    let dst_rate = if stream_format.sample_rate > 0.0 {
        stream_format.sample_rate
    } else {
        host_rate
    };
    let want = ((frames as f64) * host_rate / dst_rate).ceil() as usize;
    // Consume from this unit's own cursor into the shared microphone ring
    // (see `crate::audio::mic`), so units can't steal samples from each
    // other. Missing history (unit enabled long after capture started) jumps
    // to the newest
    // samples; unfilled tails are zeroed, like the AudioQueue input path.
    let src: Vec<i16> = {
        let ring_total = crate::audio::mic::total_samples();
        let start = {
            let at = &mut env.framework_state.audio_toolbox;
            let obj = at
                .audio_components
                .audio_component_instances
                .get_mut(&audio_unit)
                .expect("mic-enabled RemoteIO unit must exist");
            let cursor = obj.mic_cursor.min(ring_total);
            // The ring keeps roughly two seconds of history.
            let start = if ring_total - cursor > 2 * (crate::android_media::MIC_SAMPLE_RATE as u64)
            {
                ring_total.saturating_sub(want as u64)
            } else {
                cursor
            };
            // Only what is handed over is consumed; the rest stays queued.
            obj.mic_cursor = (start + want as u64).min(ring_total);
            start
        };
        crate::audio::mic::take_samples(start, want)
    };
    let resampled = resample_mic(&src, host_rate / dst_rate, frames as usize);

    // Read the AudioBufferList header and fill every buffer.
    let number_buffers: u32 = env.mem.read(io_data.cast());
    // buffers[0] follows the u32 count (sizeof(u32) = 4 bytes).
    let buf_ptr: MutPtr<AudioBuffer> = (io_data.cast::<u8>() + 4u32).cast();
    let out = encode_mic_pcm(&resampled, &stream_format);
    for i in 0..number_buffers.min(8) {
        let mut b: AudioBuffer = env.mem.read(buf_ptr + i);
        if b.data.is_null() {
            // The unit provides the memory if the app passes null buffers.
            // https://developer.apple.com/documentation/audiotoolbox/1438430-audiounitrender
            b.data = lend_mic_buffer(env, audio_unit, i as usize, out.len() as u32);
            b.data_byte_size = out.len() as u32;
            env.mem.write(buf_ptr + i, b);
            b = env.mem.read(buf_ptr + i);
        }
        if b.data_byte_size == 0 {
            continue;
        }
        let n = (b.data_byte_size as usize).min(out.len());
        let slice = env.mem.bytes_at_mut(b.data.cast(), b.data_byte_size);
        slice[..n].copy_from_slice(&out[..n]);
        // Zero the remainder rather than leaving stale guest memory.
        slice[n..].fill(0);
    }
}

/// Get at least `size` bytes of guest memory owned by the unit for buffer
/// number `index` of an `AudioUnitRender` call.
fn lend_mic_buffer(
    env: &mut Environment,
    audio_unit: AudioUnit,
    index: usize,
    size: u32,
) -> MutVoidPtr {
    let buffers = &mut audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get_mut(&audio_unit)
        .expect("mic-enabled RemoteIO unit must exist")
        .mic_buffers;
    if buffers.len() <= index {
        buffers.resize(index + 1, (MutVoidPtr::null(), 0));
    }
    if buffers[index].1 < size {
        if !buffers[index].0.is_null() {
            env.mem.free(buffers[index].0);
        }
        buffers[index] = (env.mem.alloc(size), size);
    }
    buffers[index].0
}

/// Linearly interpolate mono host samples to exactly `frames` guest frames.
/// `step` is the number of host samples per guest frame.
fn resample_mic(src: &[i16], step: f64, frames: usize) -> Vec<i16> {
    let Some(last) = src.len().checked_sub(1) else {
        return vec![0; frames];
    };
    (0..frames)
        .map(|frame| {
            let position = frame as f64 * step;
            let index = (position as usize).min(last);
            let next = (index + 1).min(last);
            let fraction = position.fract();
            let (a, b) = (f64::from(src[index]), f64::from(src[next]));
            (a + (b - a) * fraction).round() as i16
        })
        .collect()
}

/// Encode mono samples as one buffer of the guest's linear PCM format. A
/// non-interleaved format has one channel per buffer.
fn encode_mic_pcm(samples: &[i16], format: &AudioStreamBasicDescription) -> Vec<u8> {
    let flags = format.format_flags;
    let is_float = flags & kAudioFormatFlagIsFloat != 0;
    let is_big_endian = flags & kAudioFormatFlagIsBigEndian != 0;
    let channels = if flags & kAudioFormatFlagIsNonInterleaved != 0 {
        1
    } else {
        format.channels_per_frame.clamp(1, 8) as usize
    };
    // kLinearPCMFormatFlagsSampleFractionMask: iOS's canonical Audio Unit
    // sample type is 8.24 fixed point, where full scale is 1 << 24.
    // https://developer.apple.com/documentation/coreaudiotypes/klinearpcmformatflagssamplefractionmask
    let fraction_bits = (flags >> 7) & 0x3f;
    let bits = format.bits_per_channel;
    let mut out = Vec::with_capacity(samples.len() * channels * (bits / 8) as usize);
    for &sample in samples {
        let mut bytes = match (bits, is_float) {
            (32, true) => (f32::from(sample) / 32768.0).to_le_bytes().to_vec(),
            (64, true) => (f64::from(sample) / 32768.0).to_le_bytes().to_vec(),
            (8, _) => {
                let signed = (sample >> 8) as u8;
                vec![if flags & kAudioFormatFlagIsSignedInteger != 0 {
                    signed
                } else {
                    signed.wrapping_add(0x80)
                }]
            }
            (24, _) => (i32::from(sample) << 8).to_le_bytes()[..3].to_vec(),
            (32, _) => {
                let shift = if (15..=31).contains(&fraction_bits) {
                    fraction_bits - 15
                } else {
                    16
                };
                (i32::from(sample) << shift).to_le_bytes().to_vec()
            }
            _ => sample.to_le_bytes().to_vec(),
        };
        if is_big_endian {
            bytes.reverse();
        }
        for _ in 0..channels {
            out.extend_from_slice(&bytes);
        }
    }
    out
}

/// How many `frames`-sized slices are due after `elapsed`, and how much time
/// they cover. A long stall is skipped instead of being caught up in a burst.
fn due_input_slices(elapsed: Duration, frames: u32, sample_rate: f64) -> (u32, Duration) {
    const MAX_SLICES: u32 = 4;
    let slice = Duration::from_secs_f64(f64::from(frames) / sample_rate);
    let due = (elapsed.as_secs_f64() / slice.as_secs_f64()) as u32;
    if due > MAX_SLICES {
        (1, elapsed)
    } else {
        (due, slice * due)
    }
}

/// Call the app's input callback for each slice of captured audio. The app
/// gets no buffers and pulls the audio with `AudioUnitRender` on bus 1.
/// <https://developer.apple.com/library/archive/technotes/tn2091/>
fn pump_input_callback(env: &mut Environment, audio_unit: AudioUnit) {
    let toolbox = &mut env.framework_state.audio_toolbox;
    let hardware_rate = toolbox.audio_session.current_hardware_sample_rate;
    let io_duration = f64::from(toolbox.audio_session.current_hardware_io_buffer_duration);
    let now = Instant::now();
    let Some(unit) = toolbox
        .audio_components
        .audio_component_instances
        .get_mut(&audio_unit)
    else {
        return;
    };
    let Some(callback) = unit.input_callback else {
        return;
    };
    if !unit.mic_input_enabled {
        return;
    }
    let format = unit.mic_stream_format.unwrap_or(unit.global_stream_format);
    let sample_rate = audio_unit_render_sample_rate(&format, hardware_rate);
    let frames = frames_per_slice(io_duration, sample_rate, unit.maximum_frames_per_slice);
    let last = *unit.last_input_time.get_or_insert(now);
    let (slices, covered) = due_input_slices(now.duration_since(last), frames, sample_rate);
    if slices == 0 {
        return;
    }
    let mut sample_time = unit.input_sample_time;
    unit.last_input_time = Some(last + covered);
    unit.input_sample_time += f64::from(slices * frames);

    let AURenderCallbackStruct {
        input_proc,
        input_proc_ref_con,
    } = callback;
    for _ in 0..slices {
        let action_flags = env.mem.alloc_and_write(0u32);
        let timestamp = alloc_render_timestamp(env, sample_time);
        let _: OSStatus = input_proc.call_from_host(
            env,
            (
                input_proc_ref_con,
                action_flags,
                timestamp.cast_const(),
                1u32,
                frames,
                MutVoidPtr::null(),
            ),
        );
        env.mem.free(action_flags.cast_void());
        env.mem.free(timestamp);
        sample_time += f64::from(frames);
    }
}

fn AudioUnitProcess(
    env: &mut Environment,
    in_unit: AudioUnit,
    _f: MutPtr<u32>,
    _t: ConstVoidPtr,
    _n: u32,
    _d: MutVoidPtr,
) -> OSStatus {
    render_audio_unit(env, in_unit);
    0
}

fn AudioUnitProcessMultiple(
    _e: &mut Environment,
    _u: AudioUnit,
    _f: MutPtr<u32>,
    _t: ConstVoidPtr,
    _n: u32,
    _in_b: u32,
    _in_bl: ConstVoidPtr,
    _out_bl: MutVoidPtr,
) -> OSStatus {
    log_once!("Warning: AudioUnitProcessMultiple is an unimplemented stub");
    0
}
fn AudioUnitComplexRender(
    _e: &mut Environment,
    _u: AudioUnit,
    _f: MutPtr<u32>,
    _t: ConstVoidPtr,
    _b: u32,
    _n: u32,
    _p: MutPtr<u32>,
    _pd: MutVoidPtr,
    _d: MutVoidPtr,
) -> OSStatus {
    log_once!("Warning: AudioUnitComplexRender is an unimplemented stub");
    0
}

/// `AudioTimeStampFlags` from `<CoreAudio/CoreAudioTypes.h>`.
const kAudioTimeStampSampleTimeValid: u32 = 1 << 0;
const kAudioTimeStampHostTimeValid: u32 = 1 << 1;
const kAudioTimeStampRateScalarValid: u32 = 1 << 2;

/// Allocates a guest-visible `AudioTimeStamp` describing the current render
/// pass. The caller owns it and must `env.mem.free()` it once the callback has
/// returned.
///
/// `sample_time` is the number of frames rendered so far: it has to advance by
/// `frames` on every pass. `host_time` is expressed in the same units
/// `mach_absolute_time` reports, so a callback can correlate the two clocks.
///
/// Passing `nil` here instead — which this code used to do — is not a harmless
/// omission. `inTimeStamp` is a documented input of `AURenderCallback`, and
/// middleware that mixes *streams* (long music tracks decoded on a worker
/// thread) rather than one-shot samples reads `mSampleTime`/`mHostTime` to work
/// out how much audio the device consumed and therefore how far ahead to mix.
/// FMOD's AudioUnit output — the engine Geometry Dash 2.11 uses for both its
/// music and its sound effects — is such a mixer; with no timestamp at all it
/// has nothing to synchronise its stream buffer against.
pub(crate) fn alloc_render_timestamp(env: &mut Environment, sample_time: f64) -> MutVoidPtr {
    let host_time: u64 = env
        .guest_clock
        .now()
        .duration_since(env.startup_time)
        .as_nanos() as u64;
    let timestamp = env.mem.alloc_and_write(AudioTimeStamp {
        sample_time,
        host_time,
        // We hand the callback exactly as many frames as it asked for, at the
        // format's nominal rate, i.e. no drift.
        rate_scalar: 1.0,
        world_clock_type: 0,
        SMPTE_time: SMPTETime {
            subframes: 0,
            subframe_divisor: 0,
            counter: 0,
            type_: 0,
            flags: 0,
            hours: 0,
            minutes: 0,
            seconds: 0,
            frames: 0,
        },
        flags: kAudioTimeStampSampleTimeValid
            | kAudioTimeStampHostTimeValid
            | kAudioTimeStampRateScalarValid,
        _reserved: 0,
    });
    timestamp.cast_void()
}

/// Per-bus рендеринг для 3D Mixer / любого юнита, в котором через
/// `AUGraphSetNodeInputCallback` (или эквивалент) задан input render
/// callback на отдельные шины. Для каждой такой шины вызывает гостевой
/// callback, получает PCM и складывает его в свой OpenAL-источник.
/// OpenAL Soft сам микширует все источники вместе.
fn render_audio_unit_buses(
    env: &mut Environment,
    audio_unit: AudioUnit,
    schedule: RenderSchedule,
) {
    use crate::frameworks::core_audio_types::{
        kAudioFormatFlagIsPacked, kAudioFormatFlagIsSignedInteger, kAudioFormatLinearPCM,
    };

    // Готовим план: список
    // (bus_id, callback, al_source, fmt, sr, has_in_fmt,
    //  sample_time).
    let plan: Vec<(
        u32,
        AURenderCallbackStruct,
        ALuint,
        AudioStreamBasicDescription,
        f64,
        bool,
        f64,
    )> = {
        let at = &mut env.framework_state.audio_toolbox;
        let hardware_sr = at.audio_session.current_hardware_sample_rate;
        let Some(obj) = at
            .audio_components
            .audio_component_instances
            .get(&audio_unit)
        else {
            return;
        };
        if !obj.started || obj.mixer_buses.is_empty() {
            return;
        }
        let is_remote_io = obj
            .component_desc
            .is_some_and(|(_, sub_type, _)| sub_type == fourcc(b"rioc"));
        // Дефолтный формат шины 3D Mixer, если игра его явно не задавала:
        // 16-bit signed integer LE PCM, моно, текущая частота железа.
        let default_format = AudioStreamBasicDescription {
            sample_rate: if hardware_sr > 0.0 {
                hardware_sr
            } else {
                22050.0
            },
            format_id: kAudioFormatLinearPCM,
            format_flags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
            bytes_per_packet: 2,
            frames_per_packet: 1,
            bytes_per_frame: 2,
            channels_per_frame: 1,
            bits_per_channel: 16,
            _reserved: 0,
        };
        let mut v = Vec::new();
        for (bus_id, bus) in obj.mixer_buses.iter() {
            let (Some(cb), Some(src), Some(_)) =
                (bus.render_callback, bus.al_source, bus.last_render_time)
            else {
                continue;
            };
            let has_in_fmt = bus.stream_format.is_some() || obj.input_stream_format.is_some();
            let fmt = bus
                .stream_format
                .or(obj.input_stream_format)
                .or(obj.output_stream_format)
                .unwrap_or_else(|| {
                    if is_remote_io {
                        obj.global_stream_format
                    } else {
                        default_format
                    }
                });
            let bus_sr = audio_unit_render_sample_rate(&fmt, hardware_sr);
            v.push((*bus_id, cb, src, fmt, bus_sr, has_in_fmt, bus.sample_time));
        }
        v
    };
    let maximum_frames = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get(&audio_unit)
        .map_or(0, |unit| unit.maximum_frames_per_slice);
    if plan.is_empty() {
        return;
    }

    log_once!(
        "render_audio_unit_buses: rendering bus callback(s) \
         on first iteration"
    );

    let now = Instant::now();
    for (
        bus_id,
        callback,
        al_source,
        fmt,
        bus_sr,
        has_in_fmt,
        start_sample_time,
    ) in plan
    {
        // Frames rendered for this bus so far; handed to the callback through
        // the `AudioTimeStamp` below and advanced by every render pass.
        let mut sample_time = start_sample_time;
        // Ограничиваем глубину очереди OpenAL, чтобы буферы не накапливались
        // быстрее, чем воспроизводятся. Если этого не делать, при длительной
        // игре источник набирает всё больше необработанных буферов, звук
        // отстаёт по времени и начинает «скрипеть». Поведение зеркалит
        // `handle_audio_queue` в audio_queue.rs.
        let mut queued = 0;
        let mut processed = 0;
        {
            let context = env
                .framework_state
                .audio_toolbox
                .al_context
                .make_al_context_current(&mut env.openal_manager);
            unsafe {
                context.GetSourcei(al_source, AL_BUFFERS_QUEUED, &mut queued);
                context.GetSourcei(al_source, AL_BUFFERS_PROCESSED, &mut processed);
            }
        }
        let io_duration = env
            .framework_state
            .audio_toolbox
            .audio_session
            .current_hardware_io_buffer_duration;
        let frames = frames_per_slice(io_duration.into(), bus_sr, maximum_frames);
        let remaining = (queued - processed).max(0);
        let render_passes = schedule.refill_count(remaining, frames, bus_sr);
        if render_passes == 0 {
            // Источник ещё не успел проиграть то, что уже в очереди.
            // Сливаем отыгранные буферы и пропускаем рендер на этот тик.
            let mut drained: Vec<ALuint> = Vec::new();
            {
                let context = env
                    .framework_state
                    .audio_toolbox
                    .al_context
                    .make_al_context_current(&mut env.openal_manager);
                unsafe {
                    while processed > 0 {
                        let mut b = 0;
                        context.SourceUnqueueBuffers(al_source, 1, &mut b);
                        drained.push(b);
                        processed -= 1;
                    }
                    if !drained.is_empty() {
                        context.DeleteBuffers(drained.len() as i32, drained.as_ptr());
                    }
                }
            }
            if let Some(obj) = audio_components::State::get(&mut env.framework_state)
                .audio_component_instances
                .get_mut(&audio_unit)
            {
                if let Some(bus) = obj.mixer_buses.get_mut(&bus_id) {
                    bus.last_render_time = Some(now);
                }
            }
            continue;
        }

        let is_planar_stereo = uses_planar_stereo_buffers(&fmt, has_in_fmt);
        let bytes_per_sample = (fmt.bits_per_channel / 8).max(1);
        let bytes_per_frame = if is_planar_stereo {
            bytes_per_sample
        } else {
            fmt.channels_per_frame.max(1) * bytes_per_sample
        };
        let buffer_size = frames * bytes_per_frame;
        if buffer_size == 0 {
            continue;
        }

        // Дренируем уже отыгранные буферы.
        let mut free_buffers: Vec<ALuint> = Vec::new();
        {
            let context = env
                .framework_state
                .audio_toolbox
                .al_context
                .make_al_context_current(&mut env.openal_manager);
            unsafe {
                let mut processed = 0;
                context.GetSourcei(al_source, AL_BUFFERS_PROCESSED, &mut processed);
                while processed > 0 {
                    let mut b = 0;
                    context.SourceUnqueueBuffers(al_source, 1, &mut b);
                    free_buffers.push(b);
                    context.GetSourcei(al_source, AL_BUFFERS_PROCESSED, &mut processed);
                }
            }
        }

        let input_proc = callback.input_proc;
        let input_proc_ref = callback.input_proc_ref_con;

        for audio_pass in 0..render_passes {
            let pause = schedule.pause_before(audio_pass, remaining, frames, bus_sr);
            if let Some(pause) = pause {
                env.sleep_guest(pause);
                // Other threads may have stopped or disposed of the unit.
                let source = audio_components::State::get(&mut env.framework_state)
                    .audio_component_instances
                    .get(&audio_unit)
                    .and_then(|unit| unit.mixer_buses.get(&bus_id)?.al_source);
                if source != Some(al_source) {
                    break;
                }
            }
            let interleaved_size = frames * fmt.channels_per_frame.max(1) * bytes_per_sample;
            let plane_alloc_size = buffer_size.max(interleaved_size);
            const PLANE_SLACK_CANARY: u8 = 0xA5;

            // Prepare one interleaved buffer or two mono planes, depending on
            // the stream format (with RE4 slack canary when planar).
            let action_flags = env.mem.alloc_and_write(0u32);
            let (abl, buffer_data, second_buffer_data) = if is_planar_stereo {
                let left = env.mem.alloc(plane_alloc_size);
                let right = env.mem.alloc(plane_alloc_size);
                env.mem.bytes_at_mut(left.cast(), plane_alloc_size)[buffer_size as usize..]
                    .fill(PLANE_SLACK_CANARY);
                let abl = env.mem.alloc_and_write(AudioBufferList::<2> {
                    number_buffers: 2,
                    buffers: [
                        AudioBuffer {
                            number_channels: 1,
                            data_byte_size: buffer_size,
                            data: left,
                        },
                        AudioBuffer {
                            number_channels: 1,
                            data_byte_size: buffer_size,
                            data: right,
                        },
                    ],
                });
                (abl.cast::<std::ffi::c_void>(), left, Some(right))
            } else {
                let buffer = env.mem.alloc(buffer_size);
                let abl = env.mem.alloc_and_write(AudioBufferList::<1> {
                    number_buffers: 1,
                    buffers: [AudioBuffer {
                        number_channels: fmt.channels_per_frame,
                        data_byte_size: buffer_size,
                        data: buffer,
                    }],
                });
                (abl.cast::<std::ffi::c_void>(), buffer, None)
            };

            let timestamp = alloc_render_timestamp(env, sample_time);
            call_render_notifies(
                env,
                audio_unit,
                action_flags,
                kAudioUnitRenderAction_PreRender,
                timestamp.cast_const(),
                bus_id,
                frames,
                abl.cast::<std::ffi::c_void>(),
            );
            env.mem.write(action_flags, 0u32);
            let _: OSStatus = input_proc.call_from_host(
                env,
                (
                    input_proc_ref,
                    action_flags,
                    timestamp.cast_const(),
                    bus_id,
                    frames,
                    abl,
                ),
            );
            call_render_notifies(
                env,
                audio_unit,
                action_flags,
                kAudioUnitRenderAction_PostRender,
                timestamp.cast_const(),
                bus_id,
                frames,
                abl.cast::<std::ffi::c_void>(),
            );
            sample_time += frames as f64;

            let wrote_interleaved_frames = is_planar_stereo
                && env.mem.bytes_at(buffer_data.cast(), plane_alloc_size)[buffer_size as usize..]
                    .iter()
                    .any(|&byte| byte != PLANE_SLACK_CANARY);
            if wrote_interleaved_frames {
                log_once!(
                    "AudioUnit: bus render callback wrote interleaved frames \
                     into a non-interleaved buffer; playing buffer 0"
                );
            }
            let (al_fmt, decoded_sr, processed) = if wrote_interleaved_frames {
                let interleaved_format = interleaved_format_for_planar_pcm(fmt);
                decode_buffer(
                    &env.mem,
                    &interleaved_format,
                    buffer_data.cast(),
                    interleaved_size,
                    &[],
                )
            } else if let Some(right) = second_buffer_data {
                let left = rendered_bytes(&env.mem, abl, 0, buffer_data, buffer_size);
                let right = rendered_bytes(&env.mem, abl, 1, right, buffer_size);
                let interleaved = interleave_planar_pcm(&[&left, &right], bytes_per_sample as usize)
                    .unwrap_or_default();
                let interleaved_format = interleaved_format_for_planar_pcm(fmt);
                decode_buffer_from_bytes(&interleaved_format, &interleaved, &[])
            } else {
                let bytes = rendered_bytes(&env.mem, abl, 0, buffer_data, buffer_size);
                decode_buffer_from_bytes(&fmt, &bytes, &[])
            };
            if processed.is_empty() {
                log_once!(
                    "Warning: AudioUnit bus {} decoded 0 bytes from {} byte \
                     buffer (format={:#?}); stopping burst",
                    bus_id,
                    buffer_size,
                    fmt
                );
                env.mem.free(action_flags.cast_void());
                env.mem.free(buffer_data.cast_void());
                if let Some(right) = second_buffer_data {
                    env.mem.free(right.cast_void());
                }
                env.mem.free(abl);
                env.mem.free(timestamp);
                break;
            }
            let output_sr = if decoded_sr > 0 {
                decoded_sr
            } else {
                bus_sr as ALsizei
            };

            {
                let context = env
                    .framework_state
                    .audio_toolbox
                    .al_context
                    .make_al_context_current(&mut env.openal_manager);
                unsafe {
                    let _ = context.GetError();
                    let b = free_buffers.pop().unwrap_or_else(|| {
                        let mut x = 0;
                        context.GenBuffers(1, &mut x);
                        x
                    });
                    context.BufferData(
                        b,
                        al_fmt,
                        processed.as_ptr() as *const ALvoid,
                        processed.len() as i32,
                        output_sr,
                    );
                    context.SourceQueueBuffers(al_source, 1, &b);
                    let mut state = 0;
                    context.GetSourcei(al_source, AL_SOURCE_STATE, &mut state);
                    if state != AL_PLAYING {
                        context.SourcePlay(al_source);
                    }
                    let err = context.GetError();
                    if err != 0 {
                        log_once!(
                            "Warning: OpenAL error {:#x} queueing/playing bus \
                             {} buffer (sr={}, bytes={})",
                            err,
                            bus_id,
                            output_sr,
                            processed.len()
                        );
                    }
                }
            }

            env.mem.free(action_flags.cast_void());
            env.mem.free(buffer_data.cast_void());
            if let Some(right) = second_buffer_data {
                env.mem.free(right.cast_void());
            }
            env.mem.free(abl);
            env.mem.free(timestamp);
        }

        // Освобождаем неиспользованные дренированные буферы, чтобы они не утекли.
        if !free_buffers.is_empty() {
            let context = env
                .framework_state
                .audio_toolbox
                .al_context
                .make_al_context_current(&mut env.openal_manager);
            unsafe {
                context.DeleteBuffers(free_buffers.len() as i32, free_buffers.as_ptr());
            }
        }

        // Обновляем last_render_time и sample_time для шины.
        if let Some(obj) = audio_components::State::get(&mut env.framework_state)
            .audio_component_instances
            .get_mut(&audio_unit)
        {
            if let Some(bus) = obj.mixer_buses.get_mut(&bus_id) {
                bus.last_render_time = Some(now);
                bus.sample_time = sample_time;
            }
        }
    }
}

/// How many frames a callback is asked for: one I/O buffer, also if it comes
/// late, and never more than `kAudioUnitProperty_MaximumFramesPerSlice`. Apps
/// size their own buffers from these. Tetris overwrote its memory when it was
/// asked for more.
/// <https://developer.apple.com/library/archive/documentation/MusicAudio/Conceptual/AudioUnitHostingGuide_iOS/ConstructingAudioUnitApps/ConstructingAudioUnitApps.html>
fn frames_per_slice(io_duration: f64, sample_rate: f64, maximum: u32) -> u32 {
    ((io_duration * sample_rate).round() as u32).clamp(64, maximum.max(64))
}

#[derive(Clone, Copy)]
enum RenderSchedule {
    RunLoop,
    Worker(Duration),
}

impl RenderSchedule {
    // Count the playing buffer too. Let excess buffers play out when the
    // target falls, without discarding audio or altering the sample clock.
    fn refill_count(self, remaining: i32, frames: u32, sample_rate: f64) -> usize {
        let target = match self {
            // Preserve the existing run-loop refill policy for other units.
            Self::RunLoop if remaining == 6 => return 1,
            Self::RunLoop => 6,
            Self::Worker(delay) => {
                // The current buffer can be almost empty. Keep another
                // full buffer beyond the observed polling gap and never
                // reduce the original steady-state reserve.
                let buffers_per_second = sample_rate / f64::from(frames);
                let steady = (0.120 * buffers_per_second).ceil();
                let reserve = (delay.as_secs_f64() * buffers_per_second).ceil() + 2.0;
                (steady.max(reserve) as i32).clamp(2, 6)
            }
        };
        (target - remaining).max(0) as usize
    }

    /// iOS calls back once per I/O buffer. An app that mixes in a thread of its
    /// own, like FMOD, has only a few mixed blocks ready and repeats one if it
    /// is called too often in a row. Once two buffers guard against a gap, let
    /// that thread run for a moment before each further callback.
    fn pause_before(
        self,
        pass: usize,
        remaining: i32,
        frames: u32,
        sample_rate: f64,
    ) -> Option<Duration> {
        let has_reserve = pass > 0 && pass as i32 + remaining >= 2;
        (matches!(self, Self::Worker(_)) && has_reserve).then(|| {
            let buffer = Duration::from_secs_f64(f64::from(frames) / sample_rate);
            (buffer / 8).min(Duration::from_millis(2))
        })
    }
}

/// `kAudioUnitRenderAction_PreRender` / `PostRender` flags passed to render
/// notify callbacks (see AUComponent.h).
const kAudioUnitRenderAction_PreRender: u32 = 1 << 2;
const kAudioUnitRenderAction_PostRender: u32 = 1 << 3;

/// Run the render notifies of a unit that has no render callback of its own,
/// such as a RemoteIO unit pulling from a mixer through a connection. Its
/// input is rendered elsewhere (every callback has its own OpenAL source), but
/// apps still expect the render cycle: Plants vs. Zombies HD connects, retunes
/// and disconnects its voices from a post-render notify on RemoteIO.
fn pump_render_notifies(
    env: &mut Environment,
    audio_unit: AudioUnit,
    sample_rate: f64,
    format: &AudioStreamBasicDescription,
    last_render_time: Instant,
    sample_time: f64,
) {
    let maximum_frames = match audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get(&audio_unit)
    {
        Some(unit) if !unit.render_notifies.is_empty() => unit.maximum_frames_per_slice,
        _ => return,
    };
    let io_buffer_duration = env
        .framework_state
        .audio_toolbox
        .audio_session
        .current_hardware_io_buffer_duration as f64;
    let frames = frames_per_slice(io_buffer_duration, sample_rate, maximum_frames);
    let now = Instant::now();
    let slice = Duration::from_secs_f64(f64::from(frames) / sample_rate);
    let elapsed = now.duration_since(last_render_time);
    if elapsed < slice {
        return;
    }
    // Catch up with a short delay, but not with a long pause.
    let covered = if elapsed < slice * 4 { slice } else { elapsed };

    // Hand over silence in the unit's format: one buffer, or one per channel
    // for non-interleaved formats.
    let planar = format.format_flags & kAudioFormatFlagIsNonInterleaved != 0;
    let bytes_per_frame = if format.bytes_per_frame > 0 {
        format.bytes_per_frame
    } else {
        4
    };
    let channels = format.channels_per_frame.clamp(1, 2);
    let buffer_size = frames * bytes_per_frame;
    let first = env.mem.alloc(buffer_size);
    let (abl, second) = if planar && channels == 2 {
        let second = env.mem.alloc(buffer_size);
        let abl = env.mem.alloc_and_write(AudioBufferList::<2> {
            number_buffers: 2,
            buffers: [
                AudioBuffer {
                    number_channels: 1,
                    data_byte_size: buffer_size,
                    data: first,
                },
                AudioBuffer {
                    number_channels: 1,
                    data_byte_size: buffer_size,
                    data: second,
                },
            ],
        });
        (abl.cast::<std::ffi::c_void>(), Some(second))
    } else {
        let abl = env.mem.alloc_and_write(AudioBufferList::<1> {
            number_buffers: 1,
            buffers: [AudioBuffer {
                number_channels: if planar { 1 } else { channels },
                data_byte_size: buffer_size,
                data: first,
            }],
        });
        (abl.cast::<std::ffi::c_void>(), None)
    };
    let action_flags = env.mem.alloc_and_write(0u32);
    let timestamp = alloc_render_timestamp(env, sample_time);
    for flag in [
        kAudioUnitRenderAction_PreRender,
        kAudioUnitRenderAction_PostRender,
    ] {
        call_render_notifies(
            env,
            audio_unit,
            action_flags,
            flag,
            timestamp.cast_const(),
            0,
            frames,
            abl,
        );
    }
    env.mem.free(action_flags.cast_void());
    env.mem.free(timestamp);
    env.mem.free(abl);
    env.mem.free(first);
    if let Some(second) = second {
        env.mem.free(second);
    }

    if let Some(obj) = audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get_mut(&audio_unit)
    {
        obj.last_render_time = Some(last_render_time + covered);
        obj.sample_time = sample_time + f64::from(frames);
    }
}

pub fn render_audio_unit(env: &mut Environment, audio_unit: AudioUnit) {
    render_output(env, audio_unit, RenderSchedule::RunLoop);
}

fn render_output(env: &mut Environment, audio_unit: AudioUnit, schedule: RenderSchedule) {
    if env.bundle.bundle_identifier().starts_with("com.ea.simcity") {
        // Применяем хак специфичный для SimCity: пропускаем рендеринг
        return;
    }

    let (
        sample_rate,
        started,
        is_running,
        stream_format,
        has_input_format,
        al_source,
        last_render_time,
        callback,
        start_sample_time,
        maximum_frames,
    ) = {
        let at = &mut env.framework_state.audio_toolbox;
        let Some(obj) = at
            .audio_components
            .audio_component_instances
            .get_mut(&audio_unit)
        else {
            log_once!("render_audio_unit: instance not found");
            return;
        };
        let stream_format = obj
            .input_stream_format
            .unwrap_or(obj.output_stream_format.unwrap_or(obj.global_stream_format));
        (
            audio_unit_render_sample_rate(
                &stream_format,
                at.audio_session.current_hardware_sample_rate,
            ),
            obj.started,
            obj.is_running_handler,
            stream_format,
            obj.input_stream_format.is_some(),
            obj.al_source,
            obj.last_render_time,
            obj.render_callback,
            obj.sample_time,
            obj.maximum_frames_per_slice,
        )
    };

    if !started {
        log_once!("render_audio_unit: skipped (started=false)");
        return;
    }

    // Прокачиваем все input-шины (3D Mixer / AUGraph / RemoteIO input):
    // каждой шине свой OpenAL-источник.
    render_audio_unit_buses(env, audio_unit, schedule);

    if is_running {
        log_once!("render_audio_unit: skipped (already running handler)");
        return;
    }
    pump_input_callback(env, audio_unit);
    if !audio_components::State::get(&mut env.framework_state)
        .audio_component_instances
        .get(&audio_unit)
        .is_some_and(|unit| unit.started)
    {
        // The callback stopped or disposed the unit.
        return;
    }

    if let Some(obj) = env
        .framework_state
        .audio_toolbox
        .audio_components
        .audio_component_instances
        .get_mut(&audio_unit)
    {
        obj.is_running_handler = true;
    }

    let Some(al_source) = al_source else {
        log_once!("render_audio_unit: skipped (al_source = None)");
        if let Some(obj) = env
            .framework_state
            .audio_toolbox
            .audio_components
            .audio_component_instances
            .get_mut(&audio_unit)
        {
            obj.is_running_handler = false;
        }
        return;
    };
    let Some(last_render_time) = last_render_time else {
        log_once!("render_audio_unit: skipped (last_render_time = None)");
        if let Some(obj) = env
            .framework_state
            .audio_toolbox
            .audio_components
            .audio_component_instances
            .get_mut(&audio_unit)
        {
            obj.is_running_handler = false;
        }
        return;
    };
    let Some(callback) = callback else {
        // Без unit-level callback'а просто молча выходим: бус-рендер уже
        // сделан, а 3D Mixer / RemoteIO без своего собственного callback'а
        // — это нормальный кейс при работе через AUGraph.
        pump_render_notifies(
            env,
            audio_unit,
            sample_rate,
            &stream_format,
            last_render_time,
            start_sample_time,
        );
        if let Some(obj) = env
            .framework_state
            .audio_toolbox
            .audio_components
            .audio_component_instances
            .get_mut(&audio_unit)
        {
            obj.is_running_handler = false;
        }
        return;
    };
    let now = Instant::now();
    let mut queued_buffers = 0;
    let mut processed_buffers = 0;
    {
        let context = env
            .framework_state
            .audio_toolbox
            .al_context
            .make_al_context_current(&mut env.openal_manager);
        unsafe {
            context.GetSourcei(al_source, AL_BUFFERS_QUEUED, &mut queued_buffers);
            context.GetSourcei(al_source, AL_BUFFERS_PROCESSED, &mut processed_buffers);
        }
    }

    let io_duration = env
        .framework_state
        .audio_toolbox
        .audio_session
        .current_hardware_io_buffer_duration;
    let frames = frames_per_slice(io_duration.into(), sample_rate, maximum_frames);
    let remaining_buffers = (queued_buffers - processed_buffers).max(0);
    let render_passes = schedule.refill_count(remaining_buffers, frames, sample_rate);
    if render_passes == 0 {
        let mut drained_buffers = Vec::new();
        {
            let context = env
                .framework_state
                .audio_toolbox
                .al_context
                .make_al_context_current(&mut env.openal_manager);
            unsafe {
                while processed_buffers > 0 {
                    let mut b = 0;
                    context.SourceUnqueueBuffers(al_source, 1, &mut b);
                    drained_buffers.push(b);
                    processed_buffers -= 1;
                }
                if !drained_buffers.is_empty() {
                    context.DeleteBuffers(drained_buffers.len() as i32, drained_buffers.as_ptr());
                }
            }
        }

        if let Some(obj) = env
            .framework_state
            .audio_toolbox
            .audio_components
            .audio_component_instances
            .get_mut(&audio_unit)
        {
            obj.last_render_time = Some(now);
            obj.is_running_handler = false;
        }
        return;
    }

    let mut al_buffers = Vec::new();
    {
        let context = env
            .framework_state
            .audio_toolbox
            .al_context
            .make_al_context_current(&mut env.openal_manager);
        unsafe {
            while processed_buffers > 0 {
                let mut b = 0;
                context.SourceUnqueueBuffers(al_source, 1, &mut b);
                al_buffers.push(b);
                processed_buffers -= 1;
            }
        }
    }

    let planar_stereo_buffers = uses_planar_stereo_buffers(&stream_format, has_input_format);
    let bytes_per_sample = stream_format.bits_per_channel / 8;
    let bytes_per_frame = if planar_stereo_buffers {
        bytes_per_sample
    } else {
        stream_format.channels_per_frame * bytes_per_sample
    };
    let buffer_size = frames * bytes_per_frame;
    // Resident Evil 4 asks for non-interleaved 16-bit stereo, but its render
    // callback ignores that and writes whole interleaved frames (4 bytes each)
    // into every buffer (then copies buffer 0 into the others). With planes of
    // exactly `buffer_size` bytes it overran the heap on every render and
    // corrupted unrelated game objects, freezing the title screen. Back each
    // plane with room for full frames, and fill the extra space with a canary
    // so we can tell afterwards how the data was written.
    let interleaved_size = frames * stream_format.channels_per_frame * bytes_per_sample;
    let plane_alloc_size = buffer_size.max(interleaved_size);
    const PLANE_SLACK_CANARY: u8 = 0xA5;

    let action_flags = env.mem.alloc_and_write(0u32);

    let input_proc = callback.input_proc;
    let input_proc_ref = callback.input_proc_ref_con;
    log_once!("render_audio_unit: entering callback for the first time");

    // Frames rendered by this unit so far, passed to the callback through the
    // `AudioTimeStamp` below and advanced by every render pass.
    let mut sample_time = start_sample_time;

    for pass in 0..render_passes {
        let pause = schedule.pause_before(pass, remaining_buffers, frames, sample_rate);
        if let Some(pause) = pause {
            env.sleep_guest(pause);
            // Other threads may have stopped or disposed of the unit.
            let source = audio_components::State::get(&mut env.framework_state)
                .audio_component_instances
                .get(&audio_unit)
                .and_then(|unit| unit.al_source);
            if source != Some(al_source) {
                break;
            }
        }
        // Восстанавливаем логику из оригинала: Resident Evil 4 ожидает 2 буфера
        let (audio_buffer_list, buffer1_data, buffer2_data): (
            MutVoidPtr,
            MutVoidPtr,
            Option<MutVoidPtr>,
        ) = if planar_stereo_buffers {
            let buf1 = env.mem.alloc(plane_alloc_size);
            let buf2 = env.mem.alloc(plane_alloc_size);
            env.mem.bytes_at_mut(buf1.cast(), plane_alloc_size)[buffer_size as usize..]
                .fill(PLANE_SLACK_CANARY);
            let abl = env.mem.alloc_and_write(AudioBufferList::<2> {
                number_buffers: 2,
                buffers: [
                    AudioBuffer {
                        number_channels: 1,
                        data_byte_size: buffer_size,
                        data: buf1,
                    },
                    AudioBuffer {
                        number_channels: 1,
                        data_byte_size: buffer_size,
                        data: buf2,
                    },
                ],
            });
            (abl.cast(), buf1, Some(buf2))
        } else if has_input_format {
            let buf = env.mem.alloc(buffer_size);
            let abl = env.mem.alloc_and_write(AudioBufferList::<1> {
                number_buffers: 1,
                buffers: [AudioBuffer {
                    number_channels: stream_format.channels_per_frame,
                    data_byte_size: buffer_size,
                    data: buf,
                }],
            });
            (abl.cast(), buf, None)
        } else {
            let buf1 = env.mem.alloc(buffer_size);
            let buf2 = env.mem.alloc(buffer_size);
            let abl = env.mem.alloc_and_write(AudioBufferList::<2> {
                number_buffers: 2,
                buffers: [
                    AudioBuffer {
                        number_channels: stream_format.channels_per_frame,
                        data_byte_size: buffer_size,
                        data: buf1,
                    },
                    AudioBuffer {
                        number_channels: stream_format.channels_per_frame,
                        data_byte_size: buffer_size,
                        data: buf2,
                    },
                ],
            });
            (abl.cast(), buf1, Some(buf2))
        };

        let timestamp = alloc_render_timestamp(env, sample_time);
        call_render_notifies(
            env,
            audio_unit,
            action_flags,
            kAudioUnitRenderAction_PreRender,
            timestamp.cast_const(),
            0u32,
            frames,
            audio_buffer_list,
        );
        env.mem.write(action_flags, 0u32);
        let _: OSStatus = input_proc.call_from_host(
            env,
            (
                input_proc_ref,
                action_flags,
                timestamp.cast_const(),
                0u32,
                frames,
                audio_buffer_list,
            ),
        );
        call_render_notifies(
            env,
            audio_unit,
            action_flags,
            kAudioUnitRenderAction_PostRender,
            timestamp.cast_const(),
            0u32,
            frames,
            audio_buffer_list,
        );
        sample_time += frames as f64;

        let wrote_interleaved_frames = planar_stereo_buffers
            && env.mem.bytes_at(buffer1_data.cast(), plane_alloc_size)[buffer_size as usize..]
                .iter()
                .any(|&byte| byte != PLANE_SLACK_CANARY);
        if wrote_interleaved_frames {
            log_once!(
                "AudioUnit: render callback wrote interleaved frames into a \
                 non-interleaved buffer; playing the first buffer as interleaved"
            );
        }
        let (al_fmt, decoded_sample_rate, processed) = if wrote_interleaved_frames {
            let interleaved_format = interleaved_format_for_planar_pcm(stream_format);
            decode_buffer(
                &env.mem,
                &interleaved_format,
                buffer1_data.cast(),
                interleaved_size,
                &[],
            )
        } else if planar_stereo_buffers {
            match buffer2_data {
                Some(buffer2_data) => {
                    let list = audio_buffer_list;
                    let left = rendered_bytes(&env.mem, list, 0, buffer1_data, buffer_size);
                    let right = rendered_bytes(&env.mem, list, 1, buffer2_data, buffer_size);
                    let interleaved =
                        interleave_planar_pcm(&[&left, &right], bytes_per_sample as usize)
                            .unwrap_or_default();
                    let interleaved_format = interleaved_format_for_planar_pcm(stream_format);
                    decode_buffer_from_bytes(&interleaved_format, &interleaved, &[])
                }
                None => decode_buffer(
                    &env.mem,
                    &stream_format,
                    buffer1_data.cast(),
                    buffer_size,
                    &[],
                ),
            }
        } else {
            let bytes =
                rendered_bytes(&env.mem, audio_buffer_list, 0, buffer1_data, buffer_size);
            decode_buffer_from_bytes(&stream_format, &bytes, &[])
        };
        let output_sample_rate = if decoded_sample_rate > 0 {
            decoded_sample_rate
        } else {
            sample_rate as ALsizei
        };
        {
            let context = env
                .framework_state
                .audio_toolbox
                .al_context
                .make_al_context_current(&mut env.openal_manager);
            unsafe {
                let _ = context.GetError();
                let b = al_buffers.pop().unwrap_or_else(|| {
                    let mut x = 0;
                    context.GenBuffers(1, &mut x);
                    x
                });
                context.BufferData(
                    b,
                    al_fmt,
                    processed.as_ptr() as *const ALvoid,
                    processed.len() as i32,
                    output_sample_rate,
                );
                context.SourceQueueBuffers(al_source, 1, &b);
                let mut state = 0;
                context.GetSourcei(al_source, AL_SOURCE_STATE, &mut state);
                if state != AL_PLAYING {
                    if state == 0x1014 { // AL_STOPPED, not the initial play
                        log_once!(
                            "RemoteIO: stopped source restarted ({} frames at {} Hz, {} buffers remaining before refill)",
                            frames, output_sample_rate, remaining_buffers
                        );
                    }
                    context.SourcePlay(al_source);
                }
                let err = context.GetError();
                if err != 0 {
                    log_once!(
                        "Warning: OpenAL error {:#x} queueing/playing \
                         AudioUnit buffer (sr={}, bytes={})",
                        err,
                        output_sample_rate,
                        processed.len()
                    );
                }
            }
        }

        env.mem.free(audio_buffer_list.cast_void());
        env.mem.free(buffer1_data.cast_void());
        env.mem.free(timestamp);
        if let Some(b2) = buffer2_data {
            env.mem.free(b2.cast_void());
        }
    }

    {
        let context = env
            .framework_state
            .audio_toolbox
            .al_context
            .make_al_context_current(&mut env.openal_manager);
        unsafe {
            if !al_buffers.is_empty() {
                context.DeleteBuffers(al_buffers.len() as i32, al_buffers.as_ptr());
            }
        }
    }

    env.mem.free(action_flags.cast_void());

    if let Some(obj) = env
        .framework_state
        .audio_toolbox
        .audio_components
        .audio_component_instances
        .get_mut(&audio_unit)
    {
        obj.last_render_time = Some(now);
        obj.is_running_handler = false;
        obj.sample_time = sample_time;
    }
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(touchHLE_audio_unit_render_thread(_)),
    export_c_func!(AudioUnitInitialize(_)),
    export_c_func!(AudioUnitUninitialize(_)),
    export_c_func!(AudioUnitAddPropertyListener(_, _, _, _)),
    export_c_func!(AudioUnitRemovePropertyListener(_, _, _)),
    export_c_func!(AudioUnitRemovePropertyListenerWithUserData(_, _, _, _)),
    export_c_func!(AudioUnitSetProperty(_, _, _, _, _, _)),
    export_c_func!(AudioUnitGetProperty(_, _, _, _, _, _)),
    export_c_func!(AudioUnitGetPropertyInfo(_, _, _, _, _, _)),
    export_c_func!(AudioUnitSetParameter(_, _, _, _, _, _)),
    export_c_func!(AudioUnitGetParameter(_, _, _, _, _)),
    export_c_func!(AudioUnitScheduleParameters(_, _, _)),
    export_c_func!(AudioUnitReset(_, _, _)),
    export_c_func!(AudioOutputUnitStart(_)),
    export_c_func!(AudioOutputUnitStop(_)),
    export_c_func!(AudioUnitAddRenderNotify(_, _, _)),
    export_c_func!(AudioUnitRemoveRenderNotify(_, _, _)),
    export_c_func!(AudioUnitRender(_, _, _, _, _, _)),
    export_c_func!(AudioUnitProcess(_, _, _, _, _)),
    export_c_func!(AudioUnitProcessMultiple(_, _, _, _, _, _, _)),
];

#[cfg(test)]
mod tests {
    use super::{
        audio_unit_render_sample_rate, interleave_planar_pcm, interleaved_format_for_planar_pcm,
        rendered_bytes, uses_planar_stereo_buffers, AudioBuffer,
    };
    use crate::audio::openal::AL_FORMAT_STEREO16;
    use crate::frameworks::audio_toolbox::audio_queue::decode_buffer_from_bytes;
    use crate::frameworks::core_audio_types::{
        kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved, kAudioFormatFlagIsPacked,
        kAudioFormatFlagIsSignedInteger, kAudioFormatLinearPCM, AudioStreamBasicDescription,
    };

    #[test]
    fn render_callback_can_replace_the_buffer() {
        let mut mem = crate::mem::Mem::new();
        // The first allocation can be at address zero here.
        mem.alloc(16);
        let ours = mem.alloc(4);
        mem.bytes_at_mut(ours.cast(), 4).fill(1);
        let app = mem.alloc(4);
        mem.bytes_at_mut(app.cast(), 4).fill(2);
        let list = mem.alloc(16);
        mem.write(list.cast(), 1u32);
        let mut left_by_callback = |data, data_byte_size| {
            let buffer = AudioBuffer {
                number_channels: 1,
                data_byte_size,
                data,
            };
            mem.write((list.cast::<u32>() + 1).cast(), buffer);
            rendered_bytes(&mem, list, 0, ours, 4).into_owned()
        };
        assert_eq!(left_by_callback(ours, 4), [1; 4]);
        assert_eq!(left_by_callback(app, 4), [2; 4]);
        assert_eq!(left_by_callback(app, 2), [2; 2]);
        assert_eq!(left_by_callback(crate::mem::Ptr::null(), 4), [0; 4]);
    }

    fn pcm_format(flags: u32, bits: u32, channels: u32) -> AudioStreamBasicDescription {
        AudioStreamBasicDescription {
            sample_rate: 22_050.0,
            format_id: kAudioFormatLinearPCM,
            format_flags: flags,
            bytes_per_packet: channels * bits / 8,
            frames_per_packet: 1,
            bytes_per_frame: channels * bits / 8,
            channels_per_frame: channels,
            bits_per_channel: bits,
            _reserved: 0,
        }
    }

    #[test]
    fn mic_input_is_resampled_to_the_requested_frames() {
        let source: Vec<i16> = (0..8).map(|n| n * 100).collect();
        assert_eq!(super::resample_mic(&source, 2.0, 4), [0, 200, 400, 600]);
        assert_eq!(super::resample_mic(&source, 0.5, 4), [0, 50, 100, 150]);
        assert_eq!(super::resample_mic(&[], 1.0, 2), [0, 0]);
    }

    #[test]
    fn mic_input_uses_the_guest_sample_encoding() {
        let signed = kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked;
        let stereo = super::encode_mic_pcm(&[0x1234], &pcm_format(signed, 16, 2));
        assert_eq!(stereo, [0x34, 0x12, 0x34, 0x12]);
        let float = super::encode_mic_pcm(&[-16384], &pcm_format(kAudioFormatFlagIsFloat, 32, 1));
        assert_eq!(float, (-0.5f32).to_le_bytes());
        // Canonical non-interleaved 8.24: half scale is 1 << 23.
        let flags = signed | kAudioFormatFlagIsNonInterleaved | (24 << 7);
        let fixed = super::encode_mic_pcm(&[16384], &pcm_format(flags, 32, 2));
        assert_eq!(fixed, (1i32 << 23).to_le_bytes());
    }

    #[test]
    fn input_callbacks_follow_the_sample_clock() {
        use std::time::Duration;
        let due = |ms| super::due_input_slices(Duration::from_millis(ms), 441, 44_100.0);
        assert_eq!(due(9).0, 0);
        assert_eq!(due(25), (2, Duration::from_millis(20)));
        // A stall doesn't cause a burst of stale callbacks.
        assert_eq!(due(500), (1, Duration::from_millis(500)));
    }

    #[test]
    fn callbacks_get_one_io_buffer_within_the_limit() {
        // The duration that the audio session reports without a preference.
        let default = f64::from(0.023_220_f32);
        assert_eq!(super::frames_per_slice(default, 44_100.0, 1024), 1024);
        assert_eq!(super::frames_per_slice(default, 22_050.0, 1024), 512);
        assert_eq!(super::frames_per_slice(default, 48_000.0, 1024), 1024);
        assert_eq!(super::frames_per_slice(0.093, 44_100.0, 1024), 1024);
        assert_eq!(super::frames_per_slice(0.093, 44_100.0, 4096), 4096);
        assert_eq!(super::frames_per_slice(0.005, 44_100.0, 4096), 221);
        assert_eq!(super::frames_per_slice(0.0, 44_100.0, 0), 64);
    }

    #[test]
    fn worker_depth_accounts_for_the_playing_buffer_and_sample_rate() {
        use super::RenderSchedule::{RunLoop, Worker};
        use std::time::Duration;
        let priming = Worker(Duration::MAX);
        let steady = Worker(Duration::from_millis(5));
        let delayed = Worker(Duration::from_millis(50));
        assert_eq!(delayed.refill_count(0, 1024, 24_000.0), 4);
        assert_eq!(delayed.refill_count(6, 1024, 24_000.0), 0);
        assert_eq!(Worker(Duration::from_millis(200)).refill_count(0, 1024, 24_000.0), 6);

        assert_eq!(priming.refill_count(0, 1024, 24_000.0), 6);
        assert_eq!(steady.refill_count(0, 1024, 24_000.0), 3);
        assert_eq!(steady.refill_count(2, 1024, 24_000.0), 1);
        assert_eq!(steady.refill_count(3, 1024, 24_000.0), 0);
        assert_eq!(steady.refill_count(6, 1024, 24_000.0), 0);
        assert_eq!(steady.refill_count(0, 1024, 48_000.0), 6);
        assert_eq!(steady.refill_count(0, 64, 48_000.0), 6);
        assert_eq!(RunLoop.refill_count(6, 1024, 24_000.0), 1);

        // A burst of callbacks only fills up the reserve against a gap.
        let pause = |pass, remaining| priming.pause_before(pass, remaining, 1024, 24_000.0);
        assert_eq!(pause(0, 5), None);
        assert_eq!(pause(1, 0), None);
        assert_eq!(pause(1, 1), Some(Duration::from_millis(2)));
        assert_eq!(pause(2, 0), Some(Duration::from_millis(2)));
        assert!(priming.pause_before(2, 0, 64, 48_000.0) < Some(Duration::from_micros(200)));
        assert_eq!(RunLoop.pause_before(3, 3, 1024, 24_000.0), None);
    }

    fn planar_f32_stereo_format() -> AudioStreamBasicDescription {
        AudioStreamBasicDescription {
            sample_rate: 48_000.0,
            format_id: kAudioFormatLinearPCM,
            format_flags: kAudioFormatFlagIsFloat
                | kAudioFormatFlagIsPacked
                | kAudioFormatFlagIsNonInterleaved,
            bytes_per_packet: 4,
            frames_per_packet: 1,
            bytes_per_frame: 4,
            channels_per_frame: 2,
            bits_per_channel: 32,
            _reserved: 0,
        }
    }

    #[test]
    fn re4_stereo_output_uses_both_buffers_at_guest_sample_rate() {
        let format = AudioStreamBasicDescription {
            sample_rate: 11_025.0,
            format_id: kAudioFormatLinearPCM,
            format_flags: kAudioFormatFlagIsPacked | kAudioFormatFlagIsSignedInteger,
            bytes_per_packet: 2,
            frames_per_packet: 1,
            bytes_per_frame: 2,
            channels_per_frame: 2,
            bits_per_channel: 16,
            _reserved: 0,
        };
        assert!(uses_planar_stereo_buffers(&format, false));
        assert!(!uses_planar_stereo_buffers(&format, true));

        let mut ordinary_interleaved = format;
        ordinary_interleaved.bytes_per_packet = 4;
        ordinary_interleaved.bytes_per_frame = 4;
        assert!(!uses_planar_stereo_buffers(&ordinary_interleaved, false));
        assert_eq!(audio_unit_render_sample_rate(&format, 44_100.0), 11_025.0);

        let left = [0x34, 0x12, 0x78, 0x56];
        let right = [0xdc, 0xed, 0xc4, 0xe3];
        let interleaved = interleave_planar_pcm(&[&left, &right], 2).unwrap();
        let interleaved_format = interleaved_format_for_planar_pcm(format);
        let (decoded_format, sample_rate, decoded) =
            decode_buffer_from_bytes(&interleaved_format, &interleaved, &[]);

        assert_eq!(decoded_format, AL_FORMAT_STEREO16);
        assert_eq!(sample_rate, 11_025);
        assert_eq!(decoded, [0x34, 0x12, 0xdc, 0xed, 0x78, 0x56, 0xc4, 0xe3]);
    }

    #[test]
    fn planar_f32_stereo_is_interleaved_and_decoded() {
        assert!(uses_planar_stereo_buffers(
            &planar_f32_stereo_format(),
            false
        ));
        let left = [0.5_f32, -0.25]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        let right = [-0.5_f32, 0.75]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        let interleaved = interleave_planar_pcm(&[&left, &right], 4).unwrap();
        let format = interleaved_format_for_planar_pcm(planar_f32_stereo_format());
        let (decoded_format, sample_rate, decoded) =
            decode_buffer_from_bytes(&format, &interleaved, &[]);
        let decoded_samples = decoded
            .chunks_exact(2)
            .map(|sample| i16::from_le_bytes([sample[0], sample[1]]))
            .collect::<Vec<_>>();

        assert_eq!(decoded_format, AL_FORMAT_STEREO16);
        assert_eq!(sample_rate, 48_000);
        assert_eq!(decoded_samples, [16_383, -16_383, -8_191, 24_575]);
    }

    #[test]
    fn planar_pcm_rejects_mismatched_plane_lengths() {
        assert_eq!(interleave_planar_pcm(&[&[1, 2], &[3]], 1), None);
    }
}
