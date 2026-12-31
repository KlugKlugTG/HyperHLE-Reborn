/*
 * Эта лицензия Source Code Form подпадает под условия Mozilla Public
 * License, v. 2.0.
 * Если копия MPL не распространялась вместе с этим
 * файлом, вы можете получить ее на https://mozilla.org/MPL/2.0/.
 */
//! `AudioFile.h` (Audio File Services)

use super::audio_converter::AudioStreamPacketDescription;
use crate::abi::{CallFromHost, GuestFunction};
use crate::audio; // Избегаем путаницы имен
use crate::audio::AudioDescription;
use crate::dyld::{export_c_func, FunctionExports};
use crate::frameworks::carbon_core::{eofErr, paramErr, OSStatus};
use crate::frameworks::core_audio_types::{
    debug_fourcc, fourcc, kAudioFormatAppleIMA4, kAudioFormatFlagIsAlignedHigh,
    kAudioFormatFlagIsBigEndian, kAudioFormatFlagIsFloat, kAudioFormatFlagIsPacked,
    kAudioFormatFlagIsSignedInteger, kAudioFormatLinearPCM, kAudioFormatMPEG4AAC,
    kAudioFormatMPEGLayer3, AudioFormatID, AudioStreamBasicDescription,
};
use crate::frameworks::core_foundation::cf_url::CFURLRef;
use crate::frameworks::foundation::ns_url::to_rust_path;
use crate::fs::{Fs, GuestPathBuf};
use crate::mem::{guest_size_of, ConstPtr, ConstVoidPtr, GuestUSize, MutPtr, MutVoidPtr, SafeRead};
use crate::Environment;
use std::collections::HashMap;

#[derive(Default)]
pub struct State {
    pub audio_files: HashMap<AudioFileID, AudioFileHostObject>,
}
impl State {
    pub fn get(framework_state: &mut crate::frameworks::State) -> &mut Self {
        &mut framework_state.audio_toolbox.audio_file
    }
}

/// Register an already-parsed [AudioFileHostObject] and return a fresh guest
/// [AudioFileID] handle for it. Shared by the various AudioFile open/create
/// entry points and by AVAudioPlayer's `initWithData:error:`.
pub fn register_audio_file(env: &mut Environment, host_object: AudioFileHostObject) -> AudioFileID {
    let guest_audio_file = env.mem.alloc_and_write(OpaqueAudioFileID { _filler: 0 });
    State::get(&mut env.framework_state)
        .audio_files
        .insert(guest_audio_file, host_object);
    guest_audio_file
}

pub enum AudioFileHostObject {
    Real(audio::AudioFile),
    // 2-секундная заглушка, спасающая эмулятор от OOM (Out Of Memory)
    // если парсер не осилил файл.
    Dummy {
        format: AudioStreamBasicDescription,
        byte_count: u64,
        packet_count: u64,
    },
    /// Virtual writable audio file — created by AudioFileCreateWithURL or
    /// AudioFileInitializeWithCallbacks. Stores PCM data in memory; apps that
    /// record audio (e.g. voice memos in games, audio caching) write into this
    /// buffer. Per Apple Audio File Services Reference, the file behaves like
    /// a normal AudioFile once created — it supports GetProperty, ReadBytes,
    /// WriteBytes, ReadPackets, WritePackets.
    Writable {
        file_type: AudioFileTypeID,
        path: Option<GuestPathBuf>,
        format: AudioStreamBasicDescription,
        data: Vec<u8>,
        /// Optional user-data entries: maps (userDataID, index) -> bytes.
        user_data: Vec<(u32, Vec<u8>)>,
    },
}

#[repr(C, packed)]
pub struct OpaqueAudioFileID {
    _filler: u8,
}
unsafe impl SafeRead for OpaqueAudioFileID {}

pub type AudioFileID = MutPtr<OpaqueAudioFileID>;

#[repr(C, packed)]
struct AudioFilePacketTableInfo {
    number_valid_frames: i64,
    priming_frames: i32,
    remainder_frames: i32,
}
unsafe impl SafeRead for AudioFilePacketTableInfo {}

/// `AudioFramePacketTranslation`, the in/out value of
/// `kAudioFilePropertyFrameToPacket`. 20 bytes on iOS ARM, where `SInt64`
/// only needs 4-byte alignment.
#[derive(Copy, Clone)]
#[repr(C, packed)]
struct AudioFramePacketTranslation {
    frame: i64,
    packet: i64,
    frame_offset_in_packet: u32,
}
unsafe impl SafeRead for AudioFramePacketTranslation {}

/// Answers `kAudioFilePropertyFrameToPacket`: the caller fills in `frame`,
/// we fill in the packet containing it and the frame's offset in that packet.
/// FMOD's AudioQueue codec asks for this when it seeks, including to the
/// start before first playing a stream, and gives up on the file if it fails:
/// Where's My Water had no music or comic voice-overs.
fn write_frame_to_packet(
    env: &mut Environment,
    io_data: MutPtr<AudioFramePacketTranslation>,
    frames_per_packet: u32,
) {
    let mut translation = env.mem.read(io_data);
    let frame = translation.frame.max(0);
    let frames_per_packet = i64::from(frames_per_packet.max(1));
    translation.packet = frame / frames_per_packet;
    translation.frame_offset_in_packet = (frame % frames_per_packet) as u32;
    env.mem.write(io_data, translation);
}

// --- Официальные коды ошибок Audio File Services ---
const kAudioFileSuccess: OSStatus = 0;
const kAudioFileUnspecifiedError: OSStatus = fourcc(b"wht?") as _;
const kAudioFileUnsupportedFileTypeError: OSStatus = fourcc(b"typ?") as _;
const kAudioFileUnsupportedDataFormatError: OSStatus = fourcc(b"fmt?") as _;
// pub: используется в audio_queue.rs и других модулях
pub const kAudioFileUnsupportedPropertyError: OSStatus = fourcc(b"pty?") as _;
pub const kAudioFileBadPropertySizeError: OSStatus = fourcc(b"!siz") as _;
const kAudioFilePermissionsError: OSStatus = fourcc(b"prm?") as _;
const kAudioFileNotOptimizedError: OSStatus = fourcc(b"optm") as _;
const kAudioFileInvalidChunkError: OSStatus = fourcc(b"chk?") as _;
const kAudioFileDoesNotAllow64BitDataSizeError: OSStatus = fourcc(b"off?") as _;
const kAudioFileInvalidPacketOffsetError: OSStatus = fourcc(b"pck?") as _;
const kAudioFileInvalidFileError: OSStatus = fourcc(b"dta?") as _;
const kAudioFileOperationNotSupportedError: OSStatus = fourcc(b"op??") as _;
const kAudioFileNotOpenError: OSStatus = -38;
const kAudioFileEndOfFileError: OSStatus = eofErr;
const kAudioFilePositionError: OSStatus = -40;
#[allow(dead_code)]
const kAudioFileFileNotFoundError: OSStatus = -43;

fn audiofile_soft_eof_enabled() -> bool {
    std::env::var_os("TOUCHHLE_AUDIOFILE_SOFT_EOF").is_some()
}

/// When set, restores the legacy behaviour of substituting a two-second
/// silent dummy `AudioFile` when the data handed to us cannot be decoded,
/// instead of reporting a genuine error to the guest.
fn audiofile_dummy_on_error_enabled() -> bool {
    std::env::var_os("TOUCHHLE_AUDIOFILE_DUMMY_ON_ERROR").is_some()
}

type AudioFilePermissions = i8;
pub const kAudioFileReadPermission: AudioFilePermissions = 1;
pub const kAudioFileWritePermission: AudioFilePermissions = 2;
pub const kAudioFileReadWritePermission: AudioFilePermissions = 3;

pub type AudioFileTypeID = u32;
pub const kAudioFileCAFType: AudioFileTypeID = fourcc(b"caff");
pub const kAudioFileWaveType: AudioFileTypeID = fourcc(b"WAVE");
const kAUdioFileAIFFType: AudioFileTypeID = fourcc(b"AIFF");

type AudioFilePropertyID = u32;
pub const kAudioFilePropertyDataFormat: AudioFilePropertyID = fourcc(b"dfmt");
const kAudioFilePropertyAudioDataByteCount: AudioFilePropertyID = fourcc(b"bcnt");
const kAudioFilePropertyAudioDataPacketCount: AudioFilePropertyID = fourcc(b"pcnt");
pub const kAudioFilePropertyPacketSizeUpperBound: AudioFilePropertyID = fourcc(b"pkub");
pub const kAudioFilePropertyMaximumPacketSize: AudioFilePropertyID = fourcc(b"psze");
const kAudioFilePropertyMagicCookieData: AudioFilePropertyID = fourcc(b"mgic");
const kAudioFilePropertyChannelLayout: AudioFilePropertyID = fourcc(b"cmap");
const kAudioFilePropertyEstimatedDuration: AudioFilePropertyID = fourcc(b"edur");
const kAudioFilePropertyPacketTableInfo: AudioFilePropertyID = fourcc(b"pnfo");
const kAudioFilePropertyPacketToFrame: AudioFilePropertyID = fourcc(b"pkfr");
const kAudioFilePropertyFrameToPacket: AudioFilePropertyID = fourcc(b"frpk");
const kAudioFilePropertyFormatList: AudioFilePropertyID = fourcc(b"flst");

/// `AudioFormatListItem`, the element type of `kAudioFilePropertyFormatList`.
/// 44 bytes on iOS ARM, where `double` only needs 4-byte alignment.
#[derive(Copy, Clone)]
#[repr(C, packed)]
struct AudioFormatListItem {
    asbd: AudioStreamBasicDescription,
    channel_layout_tag: u32,
}
unsafe impl SafeRead for AudioFormatListItem {}

/// The `AudioChannelLayoutTag` for a plain layout of `channels` channels.
fn channel_layout_tag(channels: u32) -> u32 {
    const kAudioChannelLayoutTag_Mono: u32 = (100 << 16) | 1;
    const kAudioChannelLayoutTag_Stereo: u32 = (101 << 16) | 2;
    const kAudioChannelLayoutTag_Unknown: u32 = 0xFFFF0000;
    match channels {
        1 => kAudioChannelLayoutTag_Mono,
        2 => kAudioChannelLayoutTag_Stereo,
        n => kAudioChannelLayoutTag_Unknown | n,
    }
}
pub const kAudioFilePropertyFileFormat: AudioFilePropertyID = fourcc(b"ffmt");

const MAX_PACKET_SIZE_UPPER_BOUND: u32 = 65536;

fn create_dummy_audio_file() -> AudioFileHostObject {
    AudioFileHostObject::Dummy {
        format: AudioStreamBasicDescription {
            sample_rate: 44100.0,
            format_id: kAudioFormatLinearPCM,
            format_flags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
            bytes_per_packet: 4,
            frames_per_packet: 1,
            bytes_per_frame: 4,
            channels_per_frame: 2,
            bits_per_channel: 16,
            _reserved: 0,
        },
        byte_count: 352800, // 2 секунды
        packet_count: 88200,
    }
}

fn output_pcm_fields(
    format: &AudioStreamBasicDescription,
) -> Result<(f64, u16, u16, u16, bool), OSStatus> {
    let AudioStreamBasicDescription {
        sample_rate,
        format_id,
        format_flags,
        bytes_per_packet,
        frames_per_packet,
        bytes_per_frame,
        channels_per_frame,
        bits_per_channel,
        ..
    } = *format;
    if format_id != kAudioFormatLinearPCM
        || !sample_rate.is_finite()
        || sample_rate <= 0.0
        || sample_rate > u32::MAX as f64
        || !(1..=8).contains(&channels_per_frame)
        || !matches!(bits_per_channel, 8 | 16 | 24 | 32)
        || frames_per_packet != 1
        || bytes_per_frame != channels_per_frame * (bits_per_channel / 8)
        || bytes_per_packet != bytes_per_frame
        || (format_flags & (1 << 5)) != 0
    {
        return Err(kAudioFileUnsupportedDataFormatError);
    }
    let is_float = format_flags & kAudioFormatFlagIsFloat != 0;
    if is_float && bits_per_channel != 32 {
        return Err(kAudioFileUnsupportedDataFormatError);
    }
    Ok((
        sample_rate,
        channels_per_frame as u16,
        bits_per_channel as u16,
        bytes_per_frame as u16,
        is_float,
    ))
}

fn encode_caf(format: &AudioStreamBasicDescription, data: &[u8]) -> Result<Vec<u8>, OSStatus> {
    let (sample_rate, channels, bits, _, is_float) = output_pcm_fields(format)?;
    let chunk_size = u64::try_from(data.len())
        .ok()
        .and_then(|n| n.checked_add(4))
        .ok_or(kAudioFileDoesNotAllow64BitDataSizeError)?;
    let format_flags = format.format_flags;
    let caf_flags: u32 = (if is_float { 1 } else { 0 })
        | (if format_flags & kAudioFormatFlagIsBigEndian == 0 {
            1 << 1
        } else {
            0
        })
        | (if format_flags & kAudioFormatFlagIsSignedInteger != 0 {
            1 << 2
        } else {
            0
        })
        | (if format_flags & kAudioFormatFlagIsPacked != 0 {
            1 << 3
        } else {
            0
        })
        | (if format_flags & kAudioFormatFlagIsAlignedHigh != 0 {
            1 << 4
        } else {
            0
        });
    let mut output = Vec::with_capacity(68 + data.len());
    output.extend_from_slice(b"caff");
    output.extend_from_slice(&1u16.to_be_bytes());
    output.extend_from_slice(&0u16.to_be_bytes());
    output.extend_from_slice(b"desc");
    output.extend_from_slice(&32u64.to_be_bytes());
    output.extend_from_slice(&sample_rate.to_be_bytes());
    output.extend_from_slice(&kAudioFormatLinearPCM.to_be_bytes());
    output.extend_from_slice(&caf_flags.to_be_bytes());
    output.extend_from_slice(&format.bytes_per_packet.to_be_bytes());
    output.extend_from_slice(&format.frames_per_packet.to_be_bytes());
    output.extend_from_slice(&(channels as u32).to_be_bytes());
    output.extend_from_slice(&(bits as u32).to_be_bytes());
    output.extend_from_slice(b"data");
    output.extend_from_slice(&chunk_size.to_be_bytes());
    output.extend_from_slice(&0u32.to_be_bytes());
    output.extend_from_slice(data);
    Ok(output)
}

fn encode_wave(format: &AudioStreamBasicDescription, data: &[u8]) -> Result<Vec<u8>, OSStatus> {
    let (sample_rate, channels, bits, block_align, is_float) = output_pcm_fields(format)?;
    let data_len =
        u32::try_from(data.len()).map_err(|_| kAudioFileDoesNotAllow64BitDataSizeError)?;
    let riff_size = data_len
        .checked_add(36)
        .ok_or(kAudioFileDoesNotAllow64BitDataSizeError)?;
    let sample_rate = sample_rate.round() as u32;
    let byte_rate = sample_rate
        .checked_mul(block_align as u32)
        .ok_or(kAudioFileUnsupportedDataFormatError)?;
    let mut output = Vec::with_capacity(44 + data.len());
    output.extend_from_slice(b"RIFF");
    output.extend_from_slice(&riff_size.to_le_bytes());
    output.extend_from_slice(b"WAVEfmt ");
    output.extend_from_slice(&16u32.to_le_bytes());
    output.extend_from_slice(&(if is_float { 3u16 } else { 1u16 }).to_le_bytes());
    output.extend_from_slice(&channels.to_le_bytes());
    output.extend_from_slice(&sample_rate.to_le_bytes());
    output.extend_from_slice(&byte_rate.to_le_bytes());
    output.extend_from_slice(&block_align.to_le_bytes());
    output.extend_from_slice(&bits.to_le_bytes());
    output.extend_from_slice(b"data");
    output.extend_from_slice(&data_len.to_le_bytes());
    output.extend_from_slice(data);
    Ok(output)
}

fn encode_audio_file(
    file_type: AudioFileTypeID,
    format: &AudioStreamBasicDescription,
    data: &[u8],
) -> Result<Vec<u8>, OSStatus> {
    match file_type {
        kAudioFileCAFType => encode_caf(format, data),
        kAudioFileWaveType => encode_wave(format, data),
        _ => Err(kAudioFileUnsupportedFileTypeError),
    }
}

pub(crate) fn create_output_path(
    env: &mut Environment,
    url: CFURLRef,
    file_type: AudioFileTypeID,
    format: &AudioStreamBasicDescription,
) -> Result<GuestPathBuf, OSStatus> {
    if url.is_null() {
        return Err(paramErr);
    }
    let encoded = encode_audio_file(file_type, format, &[])?;
    let path = to_rust_path(env, url).into_owned();
    env.fs
        .write(&path, &encoded)
        .map_err(|_| kAudioFilePermissionsError)?;
    Ok(path)
}

pub(crate) fn persist_writable_audio_file(
    env: &mut Environment,
    audio_file: &AudioFileHostObject,
) -> OSStatus {
    let AudioFileHostObject::Writable {
        file_type,
        path: Some(path),
        format,
        data,
        ..
    } = audio_file
    else {
        return kAudioFileSuccess;
    };
    let encoded = match encode_audio_file(*file_type, format, data) {
        Ok(encoded) => encoded,
        Err(status) => return status,
    };
    if env.fs.write(path, &encoded).is_ok() {
        kAudioFileSuccess
    } else {
        kAudioFilePermissionsError
    }
}

// =========================================================================
// MARK: - Creating and Initializing Audio Files
// =========================================================================

pub fn AudioFileCreateWithURL(
    env: &mut Environment,
    in_file_ref: CFURLRef,
    in_file_type: AudioFileTypeID,
    in_format: ConstPtr<AudioStreamBasicDescription>,
    _in_flags: u32,
    out_audio_file: MutPtr<AudioFileID>,
) -> OSStatus {
    if in_file_ref.is_null() || in_format.is_null() || out_audio_file.is_null() {
        return paramErr;
    }

    let format: AudioStreamBasicDescription = env.mem.read(in_format);
    let path = match create_output_path(env, in_file_ref, in_file_type, &format) {
        Ok(path) => path,
        Err(status) => return status,
    };
    let host_object = AudioFileHostObject::Writable {
        file_type: in_file_type,
        path: Some(path),
        format,
        data: Vec::new(),
        user_data: Vec::new(),
    };

    let guest_audio_file = env.mem.alloc_and_write(OpaqueAudioFileID { _filler: 0 });
    State::get(&mut env.framework_state)
        .audio_files
        .insert(guest_audio_file, host_object);

    env.mem.write(out_audio_file, guest_audio_file);
    kAudioFileSuccess
}

pub fn AudioFileInitializeWithCallbacks(
    env: &mut Environment,
    _in_client_data: MutVoidPtr,
    _in_read_func: GuestFunction,
    _in_write_func: GuestFunction,
    _in_get_size_func: GuestFunction,
    _in_set_size_func: GuestFunction,
    in_file_type: AudioFileTypeID,
    in_format: ConstPtr<AudioStreamBasicDescription>,
    _in_flags: u32,
    out_audio_file: MutPtr<AudioFileID>,
) -> OSStatus {
    // Per Apple Audio File Services Reference:
    // AudioFileInitializeWithCallbacks creates a new audio file using
    // caller-supplied I/O callbacks instead of a URL. The callbacks let the
    // caller control where data is stored (memory buffer, network stream,
    // etc.). After initialization the AudioFile handle is ready for writing.
    //
    // In HyperHLE we create the same virtual writable file as
    // AudioFileCreateWithURL. The write callback is not invoked — all data
    // stays in our in-memory buffer. This is sufficient for games that use
    // callback-based audio file creation (e.g. for streaming to a memory
    // buffer that is later played back).

    if in_format.is_null() || out_audio_file.is_null() {
        return paramErr;
    }

    let format: AudioStreamBasicDescription = env.mem.read(in_format);

    let sr = format.sample_rate;
    let ch = format.channels_per_frame;
    let bpp = format.bytes_per_packet;
    log_dbg!(
        "AudioFileInitializeWithCallbacks: creating virtual writable file (rate={}, ch={}, bpp={})",
        sr,
        ch,
        bpp
    );

    let host_object = AudioFileHostObject::Writable {
        file_type: in_file_type,
        path: None,
        format,
        data: Vec::new(),
        user_data: Vec::new(),
    };

    let guest_audio_file = env.mem.alloc_and_write(OpaqueAudioFileID { _filler: 0 });
    State::get(&mut env.framework_state)
        .audio_files
        .insert(guest_audio_file, host_object);

    env.mem.write(out_audio_file, guest_audio_file);
    kAudioFileSuccess
}

// =========================================================================
// MARK: - Opening and Closing Audio Files
// =========================================================================

fn AudioFileOpenURL(
    env: &mut Environment,
    in_file_ref: CFURLRef,
    in_permissions: AudioFilePermissions,
    in_file_type_hint: AudioFileTypeID,
    out_audio_file: MutPtr<AudioFileID>,
) -> OSStatus {
    open_url(
        env,
        in_file_ref,
        in_permissions,
        in_file_type_hint,
        out_audio_file,
        audio::AudioFile::open_for_guest,
    )
}

/// `AudioFileOpenURL` for our own frameworks, which read PCM.
pub fn open_url_for_host(
    env: &mut Environment,
    in_file_ref: CFURLRef,
    in_permissions: AudioFilePermissions,
    in_file_type_hint: AudioFileTypeID,
    out_audio_file: MutPtr<AudioFileID>,
) -> OSStatus {
    open_url(
        env,
        in_file_ref,
        in_permissions,
        in_file_type_hint,
        out_audio_file,
        audio::AudioFile::open_for_reading,
    )
}

fn open_url(
    env: &mut Environment,
    in_file_ref: CFURLRef,
    in_permissions: AudioFilePermissions,
    in_file_type_hint: AudioFileTypeID,
    out_audio_file: MutPtr<AudioFileID>,
    open: fn(GuestPathBuf, &Fs) -> Result<audio::AudioFile, audio::AudioFileOpenError>,
) -> OSStatus {
    return_if_null!(in_file_ref);

    if in_permissions != kAudioFileReadPermission {
        log!(
            "Внимание: AudioFileOpenURL() вызван с правами, отличными от чтения ({})",
            in_permissions
        );
    }

    match in_file_type_hint {
        0 => {}
        kAudioFileCAFType => {
            log!("Ignoring 'caff' file type hint for AudioFileOpenURL()");
        }
        kAudioFileWaveType => {
            log!("Ignoring 'WAVE' file type hint for AudioFileOpenURL()");
        }
        kAUdioFileAIFFType => {
            log!("Ignoring 'AIFF' file type hint for AudioFileOpenURL()");
        }
        _ => {
            log!(
                "Игнорируем неизвестный тип файла {} для AudioFileOpenURL()",
                debug_fourcc(in_file_type_hint)
            );
        }
    }

    let path = to_rust_path(env, in_file_ref);
    let host_object = match open(path.clone().into_owned(), &env.fs) {
        Ok(audio_file) => AudioFileHostObject::Real(audio_file),
        Err(error) => {
            let status = match &error {
                audio::AudioFileOpenError::FileReadError => kAudioFileFileNotFoundError,
                audio::AudioFileOpenError::FileDecodeError => kAudioFileUnsupportedFileTypeError,
            };
            log!("Audio: AudioFileOpenURL({:?}) failed: {:?}, status={} ({})",
                path, error, status, debug_fourcc(status as u32));
            if !audiofile_dummy_on_error_enabled() {
                if !out_audio_file.is_null() {
                    env.mem.write(out_audio_file, MutPtr::null());
                }
                return status;
            }
            log!("Audio: TOUCHHLE_AUDIOFILE_DUMMY_ON_ERROR enabled; returning silent dummy file");
            create_dummy_audio_file()
        }
    };

    let guest_audio_file = env.mem.alloc_and_write(OpaqueAudioFileID { _filler: 0 });
    State::get(&mut env.framework_state)
        .audio_files
        .insert(guest_audio_file, host_object);

    if !out_audio_file.is_null() {
        env.mem.write(out_audio_file, guest_audio_file);
    }

    kAudioFileSuccess
}

pub fn AudioFileOpenWithCallbacks(
    env: &mut Environment,
    client_data: MutVoidPtr,
    read_callback: GuestFunction,
    _write_callback: GuestFunction,
    getsize_callback: GuestFunction,
    _setsize_callback: GuestFunction,
    _in_file_type_hint: AudioFileTypeID,
    out_audio_file: MutPtr<AudioFileID>,
) -> OSStatus {
    if !_write_callback.to_ptr().is_null() || !_setsize_callback.to_ptr().is_null() {
        log_dbg!(
            "AudioFileOpenWithCallbacks() вызван с write/set_size \
             коллбэками (не поддерживается)"
        );
    }

    let size: i64 = getsize_callback.call_from_host(env, (client_data,));
    let size: u32 = size.try_into().unwrap_or(0);

    if size == 0 {
        log!("Audio: AudioFileOpenWithCallbacks reported an empty or invalid file size");
        if !out_audio_file.is_null() {
            env.mem.write(out_audio_file, MutPtr::null());
        }
        return kAudioFileUnspecifiedError;
    }

    // Цикл полного чтения файла
    let mut data_vec = Vec::with_capacity(size as usize);
    let chunk_size: u32 = 65536; // 64 КБ на один запрос
    let data_ptr: MutPtr<u8> = env.mem.alloc(chunk_size).cast();
    let bytes_read_ptr: MutPtr<u32> = env.mem.alloc(guest_size_of::<u32>()).cast();

    let mut current_offset: i64 = 0;
    let mut remaining = size;
    let mut final_status = 0;

    while remaining > 0 {
        let to_read = std::cmp::min(remaining, chunk_size);
        env.mem.write(bytes_read_ptr, 0);

        let status: OSStatus = read_callback.call_from_host(
            env,
            (
                client_data,
                current_offset,
                to_read,
                data_ptr,
                bytes_read_ptr,
            ),
        );

        if status != 0 {
            final_status = status;
            break;
        }

        let actual_read = env.mem.read(bytes_read_ptr);
        if actual_read > to_read {
            log!("Audio: AudioFileOpenWithCallbacks read callback returned {} bytes, requested {}",
                actual_read, to_read);
            final_status = paramErr;
            break;
        }
        if actual_read == 0 {
            break; // Конец файла
        }

        let chunk = env.mem.bytes_at(data_ptr, actual_read);
        data_vec.extend_from_slice(chunk);

        current_offset += actual_read as i64;
        remaining -= actual_read;
    }

    env.mem.free(data_ptr.cast());
    env.mem.free(bytes_read_ptr.cast());

    if final_status != 0 {
        log!("Audio: AudioFileOpenWithCallbacks read failed at offset {} with status {}",
            current_offset, final_status);
    }
    if final_status != 0 && data_vec.is_empty() {
        if !out_audio_file.is_null() {
            env.mem.write(out_audio_file, MutPtr::null());
        }
        return final_status;
    }

    // MP3s are served as their compressed frames, like on a real device.
    // Callers of this function bring their own data and usually their own
    // decoding pipeline too: FMOD feeds the packets to an AudioQueue in
    // offline-render mode, which can't work with PCM "packets" of one frame.
    // See `AudioFile::read_mp3_packets_from_vec` for why this isn't done for
    // every AudioFile.
    let opened = match audio::AudioFile::read_mp3_packets_from_vec(data_vec.clone()) {
        Some(file) => Ok(file),
        None => audio::AudioFile::read_for_guest(data_vec),
    };
    let host_object = match opened {
        Ok(file) => AudioFileHostObject::Real(file),
        Err(e) => {
            log!(
                "Warning: AudioFileOpenWithCallbacks() could not decode the \
                 data delivered by the guest's callbacks: {:?}",
                e
            );
            if !audiofile_dummy_on_error_enabled() {
                // The real Audio File Services returns an error in this
                // situation, not "success". Substituting a stub that reports
                // two seconds of 44.1 kHz stereo and serves zeros makes the
                // guest (FMOD in particular) consider the stream valid and
                // silently "play" silence instead of falling back to its own
                // decoder for the format. That is exactly how the completely
                // mute music in Geometry Dash 2.11 looked: the ID3v2-tagged
                // MP3 failed to open, and the success code hid the failure
                // from both the game and the user.
                if !out_audio_file.is_null() {
                    env.mem.write(out_audio_file, MutPtr::null());
                }
                return kAudioFileUnsupportedFileTypeError;
            }
            log!(
                "TOUCHHLE_AUDIOFILE_DUMMY_ON_ERROR: substituting a dummy \
                 AudioFile (2 seconds of silence) instead of an error."
            );
            create_dummy_audio_file()
        }
    };

    let guest_audio_file = env.mem.alloc_and_write(OpaqueAudioFileID { _filler: 0 });
    State::get(&mut env.framework_state)
        .audio_files
        .insert(guest_audio_file, host_object);
    if !out_audio_file.is_null() {
        env.mem.write(out_audio_file, guest_audio_file);
    }

    kAudioFileSuccess
}

pub fn AudioFileClose(env: &mut Environment, in_audio_file: AudioFileID) -> OSStatus {
    return_if_null!(in_audio_file);

    let Some(host_object) = State::get(&mut env.framework_state)
        .audio_files
        .remove(&in_audio_file)
    else {
        log!(
            "Внимание: AudioFileClose для {:?} (повторное закрытие), игнорируем.",
            in_audio_file
        );
        return kAudioFileSuccess;
    };
    let status = persist_writable_audio_file(env, &host_object);
    env.mem.free(in_audio_file.cast());
    status
}

// =========================================================================
// MARK: - Reading and Writing Audio Files
// =========================================================================

pub fn AudioFileReadBytes(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    _in_use_cache: bool,
    in_starting_byte: i64,
    io_num_bytes: MutPtr<u32>,
    out_buffer: MutVoidPtr,
) -> OSStatus {
    return_if_null!(in_audio_file);
    if io_num_bytes.is_null() {
        return paramErr;
    }

    if in_starting_byte < 0 {
        env.mem.write(io_num_bytes, 0);
        return eofErr;
    }

    let host_object = match State::get(&mut env.framework_state)
        .audio_files
        .get_mut(&in_audio_file)
    {
        Some(obj) => obj,
        None => return kAudioFileNotOpenError,
    };

    let bytes_to_read = env.mem.read(io_num_bytes);
    if bytes_to_read == 0 || out_buffer.is_null() {
        return kAudioFileSuccess;
    }

    let buffer_slice = env.mem.bytes_at_mut(out_buffer.cast(), bytes_to_read);

    let bytes_read = match host_object {
        AudioFileHostObject::Real(ref mut audio_file) => audio_file
            .read_bytes(in_starting_byte.try_into().unwrap_or(0), buffer_slice)
            .unwrap_or(0),
        AudioFileHostObject::Dummy { byte_count, .. } => {
            for b in buffer_slice.iter_mut() {
                *b = 0;
            }
            let max_read = byte_count.saturating_sub(in_starting_byte as u64);
            std::cmp::min(bytes_to_read as u64, max_read) as usize
        }
        AudioFileHostObject::Writable { ref data, .. } => {
            let start = in_starting_byte as usize;
            if start >= data.len() {
                0
            } else {
                let available = data.len() - start;
                let to_copy = std::cmp::min(bytes_to_read as usize, available);
                buffer_slice[..to_copy].copy_from_slice(&data[start..start + to_copy]);
                to_copy
            }
        }
    };

    env.mem
        .write(io_num_bytes, bytes_read.try_into().unwrap_or(0));
    if bytes_read < bytes_to_read as usize {
        eofErr
    } else {
        kAudioFileSuccess
    }
}

pub fn AudioFileWriteBytes(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    _in_use_cache: bool,
    in_starting_byte: i64,
    io_num_bytes: MutPtr<u32>,
    in_buffer: ConstVoidPtr,
) -> OSStatus {
    if in_audio_file.is_null() || io_num_bytes.is_null() {
        return paramErr;
    }
    if in_starting_byte < 0 {
        return kAudioFilePositionError;
    }
    let num_bytes = env.mem.read(io_num_bytes);
    if num_bytes == 0 {
        return kAudioFileSuccess;
    }
    if in_buffer.is_null() {
        return paramErr;
    }
    let start = match usize::try_from(in_starting_byte) {
        Ok(start) => start,
        Err(_) => return kAudioFilePositionError,
    };
    let end = match start.checked_add(num_bytes as usize) {
        Some(end) => end,
        None => return kAudioFileBadPropertySizeError,
    };
    let src = env.mem.bytes_at(in_buffer.cast(), num_bytes).to_vec();
    let Some(host_object) = State::get(&mut env.framework_state)
        .audio_files
        .get_mut(&in_audio_file)
    else {
        return kAudioFileNotOpenError;
    };
    match host_object {
        AudioFileHostObject::Writable { data, .. } => {
            if end > data.len() {
                data.resize(end, 0);
            }
            data[start..end].copy_from_slice(&src);
            kAudioFileSuccess
        }
        AudioFileHostObject::Real(_) | AudioFileHostObject::Dummy { .. } => {
            kAudioFilePermissionsError
        }
    }
}

fn AudioFileReadPacketData(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    in_use_cache: bool,
    out_num_bytes: MutPtr<u32>,
    out_packet_descriptions: MutVoidPtr,
    in_starting_packet: i64,
    io_num_packets: MutPtr<u32>,
    out_buffer: MutVoidPtr,
) -> OSStatus {
    // Unlike AudioFileReadPackets, ioNumBytes is also an input here: the size
    // of outBuffer.
    let byte_capacity = (!out_num_bytes.is_null()).then(|| env.mem.read(out_num_bytes));
    read_packets(
        env,
        in_audio_file,
        in_use_cache,
        out_num_bytes,
        out_packet_descriptions,
        in_starting_packet,
        io_num_packets,
        out_buffer,
        byte_capacity,
    )
}

pub fn AudioFileReadPackets(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    in_use_cache: bool,
    out_num_bytes: MutPtr<u32>,
    out_packet_descriptions: MutVoidPtr,
    in_starting_packet: i64,
    io_num_packets: MutPtr<u32>,
    out_buffer: MutVoidPtr,
) -> OSStatus {
    read_packets(
        env,
        in_audio_file,
        in_use_cache,
        out_num_bytes,
        out_packet_descriptions,
        in_starting_packet,
        io_num_packets,
        out_buffer,
        None,
    )
}

// AudioFileReadPacketData clients read until the returned packet count
// reaches zero. Keep the older AudioFileReadPackets EOF convention separate.
// https://developer.apple.com/documentation/audiotoolbox/encoding-and-decoding-audio
fn packet_read_status(byte_capacity: Option<u32>, short_read: bool) -> OSStatus {
    if short_read && byte_capacity.is_none() {
        eofErr
    } else {
        kAudioFileSuccess
    }
}

fn fixed_packet_bytes(count: u32, size: u32, capacity: Option<u32>) -> Option<u32> {
    let count = capacity.map_or(count, |bytes| count.min(bytes / size));
    count.checked_mul(size)
}

/// Shared implementation of AudioFileReadPackets and AudioFileReadPacketData.
/// `byte_capacity` is the size of `out_buffer` when the caller told us it.
#[allow(clippy::too_many_arguments)]
fn read_packets(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    _in_use_cache: bool,
    out_num_bytes: MutPtr<u32>,
    out_packet_descriptions: MutVoidPtr,
    in_starting_packet: i64,
    io_num_packets: MutPtr<u32>,
    out_buffer: MutVoidPtr,
    byte_capacity: Option<u32>,
) -> OSStatus {
    return_if_null!(in_audio_file);
    if io_num_packets.is_null() {
        return paramErr;
    }

    let host_object = match State::get(&mut env.framework_state)
        .audio_files
        .get_mut(&in_audio_file)
    {
        Some(obj) => obj,
        None => return kAudioFileNotOpenError,
    };

    let packet_size = match host_object {
        AudioFileHostObject::Real(audio_file) => audio_file.packet_size_fixed(),
        AudioFileHostObject::Dummy { format, .. } => format.bytes_per_packet,
        AudioFileHostObject::Writable { format, .. } => format.bytes_per_packet,
    };

    let packets_to_read = env.mem.read(io_num_packets);
    if packets_to_read == 0 {
        env.mem.write(io_num_packets, 0);
        if !out_num_bytes.is_null() {
            env.mem.write(out_num_bytes, 0);
        }
        return kAudioFileSuccess;
    }

    if in_starting_packet < 0 {
        env.mem.write(io_num_packets, 0);
        if !out_num_bytes.is_null() {
            env.mem.write(out_num_bytes, 0);
        }
        return eofErr;
    }

    if packet_size == 0 {
        // Variable packet size (VBR), e.g. AAC: serve whole packets, packed
        // contiguously into the output buffer, and fill in the
        // AudioStreamPacketDescription array if the caller asked for it
        // (per Apple's Audio File Services documentation, descriptions are
        // required to make sense of VBR data).
        let aac_packet_infos = match host_object {
            AudioFileHostObject::Real(ref audio_file) => {
                audio_file.compressed_packets().map(|packets| {
                    (0..packets_to_read)
                        .map_while(|i| {
                            packets.packet_info(in_starting_packet as u64 + u64::from(i))
                        })
                        .collect::<Vec<(u64, u32)>>()
                })
            }
            _ => None,
        };
        let Some(mut packet_infos) = aac_packet_infos else {
            // VBR format we don't have packet data for.
            env.mem.write(io_num_packets, 0);
            if !out_num_bytes.is_null() {
                env.mem.write(out_num_bytes, 0);
            }
            return kAudioFileSuccess;
        };

        // Only whole packets that fit in the caller's buffer.
        if let Some(capacity) = byte_capacity {
            let mut fitting_bytes: u32 = 0;
            let fitting = packet_infos
                .iter()
                .take_while(|&&(_, size)| {
                    fitting_bytes = fitting_bytes.saturating_add(size);
                    fitting_bytes <= capacity
                })
                .count();
            packet_infos.truncate(fitting);
        }
        let total_bytes: u32 = packet_infos.iter().map(|&(_, size)| size).sum();
        let mut written: usize = 0;
        let mut packets_read: u32 = 0;

        if !out_buffer.is_null() && total_bytes > 0 {
            let AudioFileHostObject::Real(ref mut audio_file) = host_object else {
                unreachable!();
            };
            let buffer_slice = env.mem.bytes_at_mut(out_buffer.cast(), total_bytes);
            for &(offset, size) in &packet_infos {
                let dest = &mut buffer_slice[written..written + size as usize];
                let n = audio_file.read_bytes(offset, dest).unwrap_or(0);
                if n < size as usize {
                    break;
                }
                written += n;
                packets_read += 1;
            }
        }

        if !out_packet_descriptions.is_null() {
            let descriptions: MutPtr<AudioStreamPacketDescription> = out_packet_descriptions.cast();
            let mut start_offset: i64 = 0;
            for (i, &(_, size)) in packet_infos[..packets_read as usize].iter().enumerate() {
                env.mem.write(
                    descriptions + i as GuestUSize,
                    AudioStreamPacketDescription {
                        mStartOffset: start_offset,
                        mVariableFramesInPacket: 0,
                        mDataByteSize: size,
                    },
                );
                start_offset += i64::from(size);
            }
        }

        env.mem.write(io_num_packets, packets_read);
        if !out_num_bytes.is_null() {
            env.mem
                .write(out_num_bytes, written.try_into().unwrap_or(0));
        }
        // The packet count tells the app that the file has ended, also when
        // there is nothing left: "ioNumPackets less than requested indicates
        // end of file." An error here would make the input callbacks from
        // Apple's older ConvertFile sample fail the whole conversion.
        // https://github.com/phracker/MacOSX-SDKs/blob/master/MacOSX10.6.sdk/System/Library/Frameworks/AudioToolbox.framework/Versions/A/Headers/AudioFile.h
        return kAudioFileSuccess;
    }

    // Leave `outPacketDescriptions` alone: "Packet descriptions are ignored for
    // CBR data." Apps pass uninitialized pointers here.
    // <https://github.com/phracker/MacOSX-SDKs/blob/master/MacOSX10.9.sdk/System/Library/Frameworks/AudioToolbox.framework/Versions/A/Headers/AudioFile.h>
    let starting_byte = match i64::from(packet_size).checked_mul(in_starting_packet) {
        Some(v) => v,
        None => return kAudioFileBadPropertySizeError,
    };

    let bytes_to_read = match fixed_packet_bytes(packets_to_read, packet_size, byte_capacity) {
        Some(v) => v,
        None => return kAudioFileBadPropertySizeError,
    };

    if bytes_to_read == 0 || out_buffer.is_null() {
        env.mem.write(io_num_packets, 0);
        if !out_num_bytes.is_null() {
            env.mem.write(out_num_bytes, 0);
        }
        return kAudioFileSuccess;
    }

    let buffer_slice = env.mem.bytes_at_mut(out_buffer.cast(), bytes_to_read);

    let bytes_read = match host_object {
        AudioFileHostObject::Real(ref mut audio_file) => audio_file
            .read_bytes(starting_byte.try_into().unwrap_or(0), buffer_slice)
            .unwrap_or(0),
        AudioFileHostObject::Dummy { byte_count, .. } => {
            for b in buffer_slice.iter_mut() {
                *b = 0;
            }
            let max_read = byte_count.saturating_sub(starting_byte as u64);
            std::cmp::min(bytes_to_read as u64, max_read) as usize
        }
        AudioFileHostObject::Writable { ref data, .. } => {
            let start = starting_byte as usize;
            if start >= data.len() {
                0
            } else {
                let available = data.len() - start;
                let to_copy = std::cmp::min(bytes_to_read as usize, available);
                buffer_slice[..to_copy].copy_from_slice(&data[start..start + to_copy]);
                to_copy
            }
        }
    };

    let short_read = (bytes_read as u32) < bytes_to_read;
    let packets_read = (bytes_read as u32) / packet_size;

    if short_read && byte_capacity.is_none() && audiofile_soft_eof_enabled() {
        // Do NOT pretend EOF produced a full buffer. That can make games loop
        // forever because they think audio data still exists.
        //
        // Compatibility mode: report the actual amount read and return success.
        // At true EOF this means 0 bytes / 0 packets / noErr, which lets many
        // CoreAudio clients stop cleanly without printing eofErr forever.
        if !out_num_bytes.is_null() {
            env.mem
                .write(out_num_bytes, bytes_read.try_into().unwrap_or(0));
        }
        env.mem.write(io_num_packets, packets_read);

        log!(
            "AudioFileReadPackets: TOUCHHLE_AUDIOFILE_SOFT_EOF=1,              softened EOF short read ({} < {} bytes), reporting {} packet(s) without eofErr",
            bytes_read,
            bytes_to_read,
            packets_read
        );

        return kAudioFileSuccess;
    }

    if !out_num_bytes.is_null() {
        env.mem
            .write(out_num_bytes, bytes_read.try_into().unwrap_or(0));
    }

    env.mem.write(io_num_packets, packets_read);

    packet_read_status(byte_capacity, short_read)
}

pub fn AudioFileWritePackets(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    _in_use_cache: bool,
    in_num_bytes: u32,
    _in_packet_descriptions: ConstVoidPtr,
    in_starting_packet: i64,
    io_num_packets: MutPtr<u32>,
    in_buffer: ConstVoidPtr,
) -> OSStatus {
    if in_audio_file.is_null() || io_num_packets.is_null() {
        return paramErr;
    }
    if in_starting_packet < 0 {
        return kAudioFileInvalidPacketOffsetError;
    }
    let packets = env.mem.read(io_num_packets);
    if packets == 0 || in_num_bytes == 0 {
        return kAudioFileSuccess;
    }
    if in_buffer.is_null() {
        return paramErr;
    }
    let src = env.mem.bytes_at(in_buffer.cast(), in_num_bytes).to_vec();
    let Some(host_object) = State::get(&mut env.framework_state)
        .audio_files
        .get_mut(&in_audio_file)
    else {
        return kAudioFileNotOpenError;
    };
    match host_object {
        AudioFileHostObject::Writable { format, data, .. } => {
            let start = if format.bytes_per_packet > 0 {
                let Some(start) = (in_starting_packet as u64)
                    .checked_mul(format.bytes_per_packet as u64)
                    .and_then(|offset| usize::try_from(offset).ok())
                else {
                    return kAudioFileBadPropertySizeError;
                };
                start
            } else {
                data.len()
            };
            let Some(end) = start.checked_add(in_num_bytes as usize) else {
                return kAudioFileBadPropertySizeError;
            };
            if end > data.len() {
                data.resize(end, 0);
            }
            data[start..end].copy_from_slice(&src);
            kAudioFileSuccess
        }
        AudioFileHostObject::Real(_) | AudioFileHostObject::Dummy { .. } => {
            kAudioFilePermissionsError
        }
    }
}

// =========================================================================
// MARK: - Getting and Setting Audio File Properties
// =========================================================================

pub(super) fn property_size(property_id: AudioFilePropertyID) -> GuestUSize {
    match property_id {
        kAudioFilePropertyDataFormat => guest_size_of::<AudioStreamBasicDescription>(),
        kAudioFilePropertyAudioDataByteCount => guest_size_of::<u64>(),
        kAudioFilePropertyAudioDataPacketCount => guest_size_of::<u64>(),
        kAudioFilePropertyPacketSizeUpperBound => guest_size_of::<u32>(),
        kAudioFilePropertyMaximumPacketSize => guest_size_of::<u32>(),
        kAudioFilePropertyEstimatedDuration => guest_size_of::<f64>(),
        kAudioFilePropertyPacketTableInfo => guest_size_of::<AudioFilePacketTableInfo>(),
        kAudioFilePropertyPacketToFrame => guest_size_of::<f64>(),
        kAudioFilePropertyFrameToPacket => guest_size_of::<AudioFramePacketTranslation>(),
        // A single entry: the files we open have one data format.
        kAudioFilePropertyFormatList => guest_size_of::<AudioFormatListItem>(),
        kAudioFilePropertyFileFormat => guest_size_of::<AudioFileTypeID>(),
        _ => 0,
    }
}

fn AudioFileGetPropertyInfo(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    in_property_id: AudioFilePropertyID,
    out_data_size: MutPtr<u32>,
    is_writable: MutPtr<u32>,
) -> OSStatus {
    return_if_null!(in_audio_file);

    if in_property_id == kAudioFilePropertyMagicCookieData
        || in_property_id == kAudioFilePropertyChannelLayout
    {
        if !out_data_size.is_null() {
            env.mem.write(out_data_size, 0);
        }
        if !is_writable.is_null() {
            env.mem.write(is_writable, 0);
        }
        return kAudioFileUnsupportedPropertyError;
    }

    let req_size = property_size(in_property_id);

    if req_size == 0 {
        super::report_unimplemented_property("AudioFileGetPropertyInfo", in_property_id);
        if !out_data_size.is_null() {
            env.mem.write(out_data_size, 0);
        }
        if !is_writable.is_null() {
            env.mem.write(is_writable, 0);
        }
        return kAudioFileUnsupportedPropertyError;
    }

    if !out_data_size.is_null() {
        env.mem.write(out_data_size, req_size);
    }
    if !is_writable.is_null() {
        env.mem.write(is_writable, 0);
    }

    kAudioFileSuccess
}

pub fn AudioFileGetProperty(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    in_property_id: AudioFilePropertyID,
    io_data_size: MutPtr<u32>,
    out_property_data: MutVoidPtr,
) -> OSStatus {
    return_if_null!(in_audio_file);
    if io_data_size.is_null() {
        return paramErr;
    }

    let required_size = property_size(in_property_id);
    if required_size == 0 {
        super::report_unimplemented_property("AudioFileGetProperty", in_property_id);
        return kAudioFileUnsupportedPropertyError;
    }

    let provided_size = env.mem.read(io_data_size);
    if provided_size < required_size {
        return kAudioFileBadPropertySizeError;
    }

    env.mem.write(io_data_size, required_size);
    if out_property_data.is_null() {
        return kAudioFileSuccess;
    }

    if in_property_id == kAudioFilePropertyFormatList {
        // The list of formats the file can be read as (several for HE-AAC);
        // for our files that's just the data format. Games' audio loaders
        // check it before reading anything: Real Racing 3 rejected every
        // music file while this answered with 8 bytes, i.e. no formats, and
        // kept reopening them.
        let asbd_ptr: MutPtr<AudioStreamBasicDescription> = out_property_data.cast();
        let size_ptr = env
            .mem
            .alloc_and_write(property_size(kAudioFilePropertyDataFormat));
        let status = AudioFileGetProperty(
            env,
            in_audio_file,
            kAudioFilePropertyDataFormat,
            size_ptr,
            asbd_ptr.cast(),
        );
        env.mem.free(size_ptr.cast());
        if status != kAudioFileSuccess {
            return status;
        }
        let asbd = env.mem.read(asbd_ptr);
        let item = AudioFormatListItem {
            asbd,
            channel_layout_tag: channel_layout_tag(asbd.channels_per_frame),
        };
        env.mem.write(out_property_data.cast(), item);
        return kAudioFileSuccess;
    }

    let host_object = match State::get(&mut env.framework_state)
        .audio_files
        .get_mut(&in_audio_file)
    {
        Some(obj) => obj,
        None => return kAudioFileNotOpenError,
    };

    match host_object {
        AudioFileHostObject::Real(audio_file) => {
            match in_property_id {
                kAudioFilePropertyDataFormat => {
                    let AudioDescription {
                        sample_rate,
                        format,
                        bytes_per_packet,
                        frames_per_packet,
                        channels_per_frame,
                        bits_per_channel,
                    } = audio_file.audio_description();

                    let desc: AudioStreamBasicDescription = match format {
                        audio::AudioFormat::LinearPcm {
                            is_float,
                            is_little_endian,
                        } => {
                            let is_packed =
                                (bits_per_channel * channels_per_frame * frames_per_packet)
                                    == (bytes_per_packet * 8);

                            let format_flags = (u32::from(is_float) * kAudioFormatFlagIsFloat)
                                | (u32::from((!is_float) && matches!(bits_per_channel, 16 | 24))
                                    * kAudioFormatFlagIsSignedInteger)
                                | (u32::from(is_packed) * kAudioFormatFlagIsPacked)
                                | (u32::from(!is_little_endian) * kAudioFormatFlagIsBigEndian);
                            AudioStreamBasicDescription {
                                sample_rate,
                                format_id: kAudioFormatLinearPCM,
                                format_flags,
                                bytes_per_packet,
                                frames_per_packet,
                                bytes_per_frame: bytes_per_packet / frames_per_packet,
                                channels_per_frame,
                                bits_per_channel,
                                _reserved: 0,
                            }
                        }
                        audio::AudioFormat::Mpeg4Aac => AudioStreamBasicDescription {
                            sample_rate,
                            format_id: fourcc(b"aac "),
                            format_flags: 0,
                            bytes_per_packet,
                            frames_per_packet,
                            bytes_per_frame: 0,
                            channels_per_frame,
                            bits_per_channel,
                            _reserved: 0,
                        },
                        audio::AudioFormat::MpegLayer3 => AudioStreamBasicDescription {
                            sample_rate,
                            format_id: fourcc(b".mp3"),
                            format_flags: 0,
                            bytes_per_packet,
                            frames_per_packet,
                            bytes_per_frame: 0,
                            channels_per_frame,
                            bits_per_channel,
                            _reserved: 0,
                        },
                        audio::AudioFormat::AppleIma4 => AudioStreamBasicDescription {
                            sample_rate,
                            format_id: kAudioFormatAppleIMA4,
                            format_flags: 0,
                            bytes_per_packet,
                            frames_per_packet,
                            bytes_per_frame: 0,
                            channels_per_frame,
                            bits_per_channel,
                            _reserved: 0,
                        },
                    };

                    env.mem.write(out_property_data.cast(), desc);
                }
                kAudioFilePropertyAudioDataByteCount => env
                    .mem
                    .write(out_property_data.cast(), audio_file.byte_count()),
                kAudioFilePropertyAudioDataPacketCount => env
                    .mem
                    .write(out_property_data.cast(), audio_file.packet_count()),
                kAudioFilePropertyPacketSizeUpperBound | kAudioFilePropertyMaximumPacketSize => {
                    let raw = audio_file.packet_size_upper_bound();
                    let capped = std::cmp::min(raw, MAX_PACKET_SIZE_UPPER_BOUND);
                    env.mem.write(out_property_data.cast(), capped)
                }
                kAudioFilePropertyEstimatedDuration => {
                    let AudioDescription {
                        sample_rate,
                        bytes_per_packet,
                        frames_per_packet,
                        ..
                    } = audio_file.audio_description();
                    let estimated_duration: f64 = if bytes_per_packet == 0 || sample_rate == 0.0 {
                        let pc = audio_file.packet_count() as f64;
                        let fpp = frames_per_packet as f64;
                        if sample_rate > 0.0 {
                            pc * fpp / sample_rate
                        } else {
                            0.0
                        }
                    } else {
                        audio_file.byte_count() as f64 * frames_per_packet as f64
                            / (bytes_per_packet as f64 * sample_rate)
                    };
                    env.mem.write(out_property_data.cast(), estimated_duration);
                }
                // kAudioFilePropertyPacketTableInfo
                // Возвращает AudioFilePacketTableInfo:
                //   mNumberValidFrames = packet_count * frames_per_packet
                //   mPrimingFrames     = 0  (нет данных об encoder delay)
                //   mRemainderFrames   = 0  (нет данных о хвостовом паддинге)
                // Сумма трёх полей == total frames, что соответствует
                // требованию Apple: sum == total frames in all packets.
                kAudioFilePropertyPacketTableInfo => {
                    let AudioDescription {
                        frames_per_packet, ..
                    } = audio_file.audio_description();
                    let valid_frames =
                        (audio_file.packet_count() as i64).saturating_mul(frames_per_packet as i64);
                    let info = AudioFilePacketTableInfo {
                        number_valid_frames: valid_frames,
                        priming_frames: 0,
                        remainder_frames: 0,
                    };
                    env.mem.write(out_property_data.cast(), info);
                }
                kAudioFilePropertyPacketToFrame => {
                    let AudioDescription {
                        frames_per_packet, ..
                    } = audio_file.audio_description();
                    env.mem
                        .write(out_property_data.cast(), frames_per_packet as f64);
                }
                kAudioFilePropertyFrameToPacket => {
                    let AudioDescription {
                        frames_per_packet, ..
                    } = audio_file.audio_description();
                    write_frame_to_packet(env, out_property_data.cast(), frames_per_packet);
                }
                kAudioFilePropertyFileFormat => {
                    let bundle_id = env.bundle.bundle_identifier();
                    if bundle_id.starts_with("com.ea.mirrorsedge.bv")
                        || bundle_id.starts_with("com.ea.mirrorsedge.inc")
                    {
                        log!("Applying game-specific hack for Mirror's Edge: returning WAVE for kAudioFilePropertyFileFormat in AudioFileGetProperty()");
                        env.mem.write(out_property_data.cast(), fourcc(b"WAVE"));
                    } else {
                        env.mem.write(out_property_data.cast(), kAudioFileCAFType);
                    }
                }
                _ => return kAudioFileUnsupportedPropertyError,
            }
        }
        AudioFileHostObject::Dummy {
            format,
            byte_count,
            packet_count,
        } => {
            match in_property_id {
                kAudioFilePropertyDataFormat => env.mem.write(out_property_data.cast(), *format),
                kAudioFilePropertyAudioDataByteCount => {
                    env.mem.write(out_property_data.cast(), *byte_count)
                }
                kAudioFilePropertyAudioDataPacketCount => {
                    env.mem.write(out_property_data.cast(), *packet_count)
                }
                kAudioFilePropertyPacketSizeUpperBound | kAudioFilePropertyMaximumPacketSize => env
                    .mem
                    .write(out_property_data.cast(), format.bytes_per_packet),
                kAudioFilePropertyEstimatedDuration => {
                    let duration = (*packet_count as f64) * (format.frames_per_packet as f64)
                        / format.sample_rate;
                    env.mem.write(out_property_data.cast(), duration);
                }
                // Для Dummy: все фреймы считаются валидными, padding = 0.
                kAudioFilePropertyPacketTableInfo => {
                    let valid_frames =
                        (*packet_count as i64).saturating_mul(format.frames_per_packet as i64);
                    let info = AudioFilePacketTableInfo {
                        number_valid_frames: valid_frames,
                        priming_frames: 0,
                        remainder_frames: 0,
                    };
                    env.mem.write(out_property_data.cast(), info);
                }
                kAudioFilePropertyPacketToFrame => env
                    .mem
                    .write(out_property_data.cast(), format.frames_per_packet as f64),
                kAudioFilePropertyFrameToPacket => {
                    let frames_per_packet = format.frames_per_packet;
                    write_frame_to_packet(env, out_property_data.cast(), frames_per_packet);
                }
                kAudioFilePropertyFileFormat => {
                    env.mem.write(out_property_data.cast(), kAudioFileCAFType)
                }
                _ => return kAudioFileUnsupportedPropertyError,
            }
        }
        AudioFileHostObject::Writable {
            file_type,
            format,
            ref data,
            ..
        } => {
            let byte_count = data.len() as u64;
            let packet_count = if format.bytes_per_packet > 0 {
                byte_count / format.bytes_per_packet as u64
            } else {
                0
            };
            match in_property_id {
                kAudioFilePropertyDataFormat => env.mem.write(out_property_data.cast(), *format),
                kAudioFilePropertyAudioDataByteCount => {
                    env.mem.write(out_property_data.cast(), byte_count)
                }
                kAudioFilePropertyAudioDataPacketCount => {
                    env.mem.write(out_property_data.cast(), packet_count)
                }
                kAudioFilePropertyPacketSizeUpperBound | kAudioFilePropertyMaximumPacketSize => env
                    .mem
                    .write(out_property_data.cast(), format.bytes_per_packet),
                kAudioFilePropertyEstimatedDuration => {
                    let duration = if format.sample_rate > 0.0 && format.bytes_per_packet > 0 {
                        byte_count as f64 * format.frames_per_packet as f64
                            / (format.bytes_per_packet as f64 * format.sample_rate)
                    } else {
                        0.0
                    };
                    env.mem.write(out_property_data.cast(), duration);
                }
                kAudioFilePropertyPacketTableInfo => {
                    let valid_frames =
                        (packet_count as i64).saturating_mul(format.frames_per_packet as i64);
                    let info = AudioFilePacketTableInfo {
                        number_valid_frames: valid_frames,
                        priming_frames: 0,
                        remainder_frames: 0,
                    };
                    env.mem.write(out_property_data.cast(), info);
                }
                kAudioFilePropertyPacketToFrame => env
                    .mem
                    .write(out_property_data.cast(), format.frames_per_packet as f64),
                kAudioFilePropertyFrameToPacket => {
                    let frames_per_packet = format.frames_per_packet;
                    write_frame_to_packet(env, out_property_data.cast(), frames_per_packet);
                }
                kAudioFilePropertyFileFormat => env.mem.write(out_property_data.cast(), *file_type),
                _ => return kAudioFileUnsupportedPropertyError,
            }
        }
    }

    kAudioFileSuccess
}

pub fn AudioFileSetProperty(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    in_property_id: AudioFilePropertyID,
    in_data_size: u32,
    in_property_data: ConstVoidPtr,
) -> OSStatus {
    if in_audio_file.is_null() {
        return paramErr;
    }
    if in_property_id != kAudioFilePropertyDataFormat {
        return kAudioFileUnsupportedPropertyError;
    }
    if in_property_data.is_null() {
        return paramErr;
    }
    let required_size = guest_size_of::<AudioStreamBasicDescription>();
    if in_data_size < required_size {
        return kAudioFileBadPropertySizeError;
    }
    let format: AudioStreamBasicDescription = env.mem.read(in_property_data.cast());
    let (file_type, path) = match State::get(&mut env.framework_state)
        .audio_files
        .get(&in_audio_file)
    {
        Some(AudioFileHostObject::Writable {
            file_type,
            path,
            data,
            ..
        }) if data.is_empty() => (*file_type, path.clone()),
        Some(AudioFileHostObject::Writable { .. }) => {
            return kAudioFileOperationNotSupportedError;
        }
        Some(_) => return kAudioFilePermissionsError,
        None => return kAudioFileNotOpenError,
    };
    let encoded = match encode_audio_file(file_type, &format, &[]) {
        Ok(encoded) => encoded,
        Err(status) => return status,
    };
    if let Some(path) = path {
        if env.fs.write(&path, &encoded).is_err() {
            return kAudioFilePermissionsError;
        }
    }
    match State::get(&mut env.framework_state)
        .audio_files
        .get_mut(&in_audio_file)
    {
        Some(AudioFileHostObject::Writable {
            format: current, ..
        }) => *current = format,
        _ => return kAudioFileNotOpenError,
    }
    kAudioFileSuccess
}

// =========================================================================
// MARK: - Working with User Data
// =========================================================================

pub fn AudioFileCountUserData(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    in_user_data_id: u32,
    out_number_items: MutPtr<u32>,
) -> OSStatus {
    if in_audio_file.is_null() || out_number_items.is_null() {
        return paramErr;
    }

    let host_object = match State::get(&mut env.framework_state)
        .audio_files
        .get(&in_audio_file)
    {
        Some(obj) => obj,
        None => return kAudioFileNotOpenError,
    };

    // Per Apple docs: AudioFileCountUserData returns the number of user data
    // items with the given ID. For Writable files we track user data in memory;
    // for read-only files, most iOS game audio (WAV/CAF PCM) has no user data
    // chunks, so we return 0.
    let count = match host_object {
        AudioFileHostObject::Writable { ref user_data, .. } => user_data
            .iter()
            .filter(|(id, _)| *id == in_user_data_id)
            .count() as u32,
        _ => 0, // Real/Dummy files: no user data parsing implemented
    };

    env.mem.write(out_number_items, count);
    kAudioFileSuccess
}

pub fn AudioFileGetUserDataSize(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    in_user_data_id: u32,
    in_index: u32,
    out_user_data_size: MutPtr<u32>,
) -> OSStatus {
    if in_audio_file.is_null() || out_user_data_size.is_null() {
        return paramErr;
    }

    let host_object = match State::get(&mut env.framework_state)
        .audio_files
        .get(&in_audio_file)
    {
        Some(obj) => obj,
        None => return kAudioFileNotOpenError,
    };

    match host_object {
        AudioFileHostObject::Writable { ref user_data, .. } => {
            let matching: Vec<&(u32, Vec<u8>)> = user_data
                .iter()
                .filter(|(id, _)| *id == in_user_data_id)
                .collect();
            if (in_index as usize) < matching.len() {
                env.mem.write(
                    out_user_data_size,
                    matching[in_index as usize].1.len() as u32,
                );
                kAudioFileSuccess
            } else {
                env.mem.write(out_user_data_size, 0);
                kAudioFileUnsupportedPropertyError
            }
        }
        _ => {
            env.mem.write(out_user_data_size, 0);
            kAudioFileUnsupportedPropertyError
        }
    }
}

pub fn AudioFileGetUserDataSize64(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    in_user_data_id: u32,
    in_index: u32,
    out_user_data_size: MutPtr<u64>,
) -> OSStatus {
    if in_audio_file.is_null() || out_user_data_size.is_null() {
        return paramErr;
    }

    let host_object = match State::get(&mut env.framework_state)
        .audio_files
        .get(&in_audio_file)
    {
        Some(obj) => obj,
        None => return kAudioFileNotOpenError,
    };

    match host_object {
        AudioFileHostObject::Writable { ref user_data, .. } => {
            let matching: Vec<&(u32, Vec<u8>)> = user_data
                .iter()
                .filter(|(id, _)| *id == in_user_data_id)
                .collect();
            if (in_index as usize) < matching.len() {
                env.mem.write(
                    out_user_data_size,
                    matching[in_index as usize].1.len() as u64,
                );
                kAudioFileSuccess
            } else {
                env.mem.write(out_user_data_size, 0);
                kAudioFileUnsupportedPropertyError
            }
        }
        _ => {
            env.mem.write(out_user_data_size, 0);
            kAudioFileUnsupportedPropertyError
        }
    }
}

pub fn AudioFileGetUserData(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    in_user_data_id: u32,
    in_index: u32,
    io_user_data_size: MutPtr<u32>,
    out_user_data: MutVoidPtr,
) -> OSStatus {
    if in_audio_file.is_null() || io_user_data_size.is_null() || out_user_data.is_null() {
        return paramErr;
    }

    let host_object = match State::get(&mut env.framework_state)
        .audio_files
        .get(&in_audio_file)
    {
        Some(obj) => obj,
        None => return kAudioFileNotOpenError,
    };

    match host_object {
        AudioFileHostObject::Writable { ref user_data, .. } => {
            let matching: Vec<&(u32, Vec<u8>)> = user_data
                .iter()
                .filter(|(id, _)| *id == in_user_data_id)
                .collect();
            if (in_index as usize) >= matching.len() {
                return kAudioFileUnsupportedPropertyError;
            }
            let data = &matching[in_index as usize].1;
            let buf_size = env.mem.read(io_user_data_size) as usize;
            let to_copy = std::cmp::min(buf_size, data.len());
            env.mem.write(io_user_data_size, to_copy as u32);
            let dest = env.mem.bytes_at_mut(out_user_data.cast(), to_copy as u32);
            dest.copy_from_slice(&data[..to_copy]);
            kAudioFileSuccess
        }
        _ => kAudioFileUnsupportedPropertyError,
    }
}

pub fn AudioFileGetUserDataAtOffset(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    in_user_data_id: u32,
    in_index: u32,
    in_offset: i64,
    io_user_data_size: MutPtr<u32>,
    out_user_data: MutVoidPtr,
) -> OSStatus {
    if in_audio_file.is_null() || io_user_data_size.is_null() || out_user_data.is_null() {
        return paramErr;
    }

    let host_object = match State::get(&mut env.framework_state)
        .audio_files
        .get(&in_audio_file)
    {
        Some(obj) => obj,
        None => return kAudioFileNotOpenError,
    };

    match host_object {
        AudioFileHostObject::Writable { ref user_data, .. } => {
            let matching: Vec<&(u32, Vec<u8>)> = user_data
                .iter()
                .filter(|(id, _)| *id == in_user_data_id)
                .collect();
            if (in_index as usize) >= matching.len() {
                return kAudioFileUnsupportedPropertyError;
            }
            let data = &matching[in_index as usize].1;
            let offset = in_offset.max(0) as usize;
            if offset >= data.len() {
                env.mem.write(io_user_data_size, 0);
                return eofErr;
            }
            let buf_size = env.mem.read(io_user_data_size) as usize;
            let available = data.len() - offset;
            let to_copy = std::cmp::min(buf_size, available);
            env.mem.write(io_user_data_size, to_copy as u32);
            let dest = env.mem.bytes_at_mut(out_user_data.cast(), to_copy as u32);
            dest.copy_from_slice(&data[offset..offset + to_copy]);
            kAudioFileSuccess
        }
        _ => kAudioFileUnsupportedPropertyError,
    }
}

pub fn AudioFileSetUserData(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    in_user_data_id: u32,
    in_index: u32,
    in_user_data_size: u32,
    in_user_data: ConstVoidPtr,
) -> OSStatus {
    if in_audio_file.is_null() {
        return paramErr;
    }

    let host_object = match State::get(&mut env.framework_state)
        .audio_files
        .get_mut(&in_audio_file)
    {
        Some(obj) => obj,
        None => return kAudioFileNotOpenError,
    };

    match host_object {
        AudioFileHostObject::Writable {
            ref mut user_data, ..
        } => {
            let data_bytes = if in_user_data.is_null() || in_user_data_size == 0 {
                Vec::new()
            } else {
                env.mem
                    .bytes_at(in_user_data.cast(), in_user_data_size)
                    .to_vec()
            };

            // Find and replace existing entry at index, or append
            let matching_indices: Vec<usize> = user_data
                .iter()
                .enumerate()
                .filter(|(_, (id, _))| *id == in_user_data_id)
                .map(|(i, _)| i)
                .collect();

            if (in_index as usize) < matching_indices.len() {
                let real_idx = matching_indices[in_index as usize];
                user_data[real_idx].1 = data_bytes;
            } else {
                user_data.push((in_user_data_id, data_bytes));
            }
            kAudioFileSuccess
        }
        _ => {
            // Read-only files cannot have user data set
            log_dbg!("AudioFileSetUserData: ignored on read-only file");
            kAudioFileSuccess
        }
    }
}

pub fn AudioFileRemoveUserData(
    env: &mut Environment,
    in_audio_file: AudioFileID,
    in_user_data_id: u32,
    in_index: u32,
) -> OSStatus {
    if in_audio_file.is_null() {
        return paramErr;
    }

    let host_object = match State::get(&mut env.framework_state)
        .audio_files
        .get_mut(&in_audio_file)
    {
        Some(obj) => obj,
        None => return kAudioFileNotOpenError,
    };

    match host_object {
        AudioFileHostObject::Writable {
            ref mut user_data, ..
        } => {
            let matching_indices: Vec<usize> = user_data
                .iter()
                .enumerate()
                .filter(|(_, (id, _))| *id == in_user_data_id)
                .map(|(i, _)| i)
                .collect();

            if (in_index as usize) < matching_indices.len() {
                let real_idx = matching_indices[in_index as usize];
                user_data.remove(real_idx);
                kAudioFileSuccess
            } else {
                kAudioFileUnsupportedPropertyError
            }
        }
        _ => {
            log_dbg!("AudioFileRemoveUserData: ignored on read-only file");
            kAudioFileSuccess
        }
    }
}

// =========================================================================
// MARK: - Working with Global Information
// =========================================================================

// --- Audio File Global Info Properties (AudioFile.h) ---
// https://developer.apple.com/documentation/audiotoolbox/audio_file_global_info_properties
const kAudioFileGlobalInfo_ReadableTypes: AudioFilePropertyID = fourcc(b"afrf");
const kAudioFileGlobalInfo_WritableTypes: AudioFilePropertyID = fourcc(b"afwf");
const kAudioFileGlobalInfo_AvailableFormatIDs: AudioFilePropertyID = fourcc(b"fmid");

const READABLE_FILE_TYPES: [AudioFileTypeID; 3] =
    [kAudioFileWaveType, kAUdioFileAIFFType, kAudioFileCAFType];
const WRITABLE_FILE_TYPES: [AudioFileTypeID; 2] = [kAudioFileWaveType, kAudioFileCAFType];

/// Format IDs that can be read from files of the given type. Per Apple's
/// `AudioFile.h`, the specifier for `kAudioFileGlobalInfo_AvailableFormatIDs`
/// is a pointer to an `AudioFileTypeID`.
fn available_format_ids(file_type: AudioFileTypeID) -> &'static [AudioFormatID] {
    match file_type {
        kAudioFileCAFType => &[
            kAudioFormatLinearPCM,
            kAudioFormatAppleIMA4,
            kAudioFormatMPEG4AAC,
        ],
        _ => &[kAudioFormatLinearPCM],
    }
}

/// Returns the size in bytes of the data for a supported global info
/// property, or `None` if the property is not implemented.
fn global_info_size(
    env: &mut Environment,
    in_property_id: AudioFilePropertyID,
    in_specifier: MutVoidPtr,
) -> Option<u32> {
    match in_property_id {
        kAudioFileGlobalInfo_ReadableTypes => {
            Some((READABLE_FILE_TYPES.len() as u32) * guest_size_of::<AudioFileTypeID>())
        }
        kAudioFileGlobalInfo_WritableTypes => {
            Some((WRITABLE_FILE_TYPES.len() as u32) * guest_size_of::<AudioFileTypeID>())
        }
        kAudioFileGlobalInfo_AvailableFormatIDs => {
            if in_specifier.is_null() {
                return None;
            }
            let file_type = env.mem.read(in_specifier.cast::<AudioFileTypeID>());
            Some((available_format_ids(file_type).len() as u32) * guest_size_of::<AudioFormatID>())
        }
        _ => None,
    }
}

pub fn AudioFileGetGlobalInfoSize(
    env: &mut Environment,
    in_property_id: AudioFilePropertyID,
    _in_specifier_size: u32,
    in_specifier: MutVoidPtr,
    out_data_size: MutPtr<u32>,
) -> OSStatus {
    if out_data_size.is_null() {
        return paramErr;
    }
    match global_info_size(env, in_property_id, in_specifier) {
        Some(size) => {
            env.mem.write(out_data_size, size);
            kAudioFileSuccess
        }
        None => {
            log_once!(
                "Warning: AudioFileGetGlobalInfoSize: unimplemented global info \
                 property {}",
                debug_fourcc(in_property_id)
            );
            kAudioFileUnsupportedPropertyError
        }
    }
}

pub fn AudioFileGetGlobalInfo(
    env: &mut Environment,
    in_property_id: AudioFilePropertyID,
    _in_specifier_size: u32,
    in_specifier: MutVoidPtr,
    io_data_size: MutPtr<u32>,
    out_property_data: MutVoidPtr,
) -> OSStatus {
    if io_data_size.is_null() {
        return paramErr;
    }
    let Some(required_size) = global_info_size(env, in_property_id, in_specifier) else {
        log_once!(
            "Warning: AudioFileGetGlobalInfo: unimplemented global info \
             property {}",
            debug_fourcc(in_property_id)
        );
        return kAudioFileUnsupportedPropertyError;
    };
    let provided_size = env.mem.read(io_data_size);
    if provided_size < required_size {
        return kAudioFileBadPropertySizeError;
    }
    env.mem.write(io_data_size, required_size);
    if out_property_data.is_null() {
        return kAudioFileSuccess;
    }

    let out = out_property_data.cast::<AudioFileTypeID>();
    match in_property_id {
        kAudioFileGlobalInfo_ReadableTypes => {
            for (i, file_type) in READABLE_FILE_TYPES.iter().enumerate() {
                env.mem.write(out + i as GuestUSize, *file_type);
            }
        }
        kAudioFileGlobalInfo_WritableTypes => {
            for (i, file_type) in WRITABLE_FILE_TYPES.iter().enumerate() {
                env.mem.write(out + i as GuestUSize, *file_type);
            }
        }
        kAudioFileGlobalInfo_AvailableFormatIDs => {
            let file_type = env.mem.read(in_specifier.cast::<AudioFileTypeID>());
            let out = out.cast::<AudioFormatID>();
            for (i, format_id) in available_format_ids(file_type).iter().enumerate() {
                env.mem.write(out + i as GuestUSize, *format_id);
            }
        }
        _ => unreachable!("global_info_size() only accepts known properties"),
    }

    kAudioFileSuccess
}

// =========================================================================
// MARK: - Optimizing Audio Files
// =========================================================================

pub fn AudioFileOptimize(env: &mut Environment, in_audio_file: AudioFileID) -> OSStatus {
    // Per Apple's Audio File Services reference, AudioFileOptimize is a hint
    // that the file's data should be laid out for efficient random access.
    // The call never fails for a valid file: our in-memory (Real/Dummy/
    // Writable) storage is already byte-addressable, so there is nothing to
    // do beyond validating the handle. An invalid handle gets
    // kAudioFileNotOpenError, matching AudioFileGetProperty's behavior.
    return_if_null!(in_audio_file);

    if State::get(&mut env.framework_state)
        .audio_files
        .get(&in_audio_file)
        .is_none()
    {
        log!(
            "Warning: AudioFileOptimize for {:?} (not open), returning kAudioFileNotOpenError.",
            in_audio_file
        );
        return kAudioFileNotOpenError;
    }

    kAudioFileSuccess
}

// =========================================================================
// MARK: - AudioFormat Properties (AudioFormat.h)
// =========================================================================

const kAudioFormatProperty_FormatInfo: AudioFilePropertyID = fourcc(b"fmti");
const kAudioFormatProperty_FormatIsVBR: AudioFilePropertyID = fourcc(b"fvbr");
const kAudioFormatProperty_FormatIsExternallyFramed: AudioFilePropertyID = fourcc(b"fexf");
const kAudioFormatProperty_Decoders: AudioFilePropertyID = fourcc(b"adec");
const kAudioFormatProperty_DecodeFormatIDs: AudioFilePropertyID = fourcc(b"deco");

const DECODE_FORMAT_IDS: [AudioFormatID; 4] = [
    kAudioFormatLinearPCM,
    kAudioFormatAppleIMA4,
    kAudioFormatMPEGLayer3,
    kAudioFormatMPEG4AAC,
];

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct AudioClassDescription {
    mType: u32,
    mSubType: u32,
    mManufacturer: u32,
}
unsafe impl SafeRead for AudioClassDescription {}

fn fill_format_info(mut asbd: AudioStreamBasicDescription) -> AudioStreamBasicDescription {
    if asbd.sample_rate <= 0.0 {
        asbd.sample_rate = 44100.0;
    }
    if asbd.channels_per_frame == 0 {
        asbd.channels_per_frame = 2;
    }
    match asbd.format_id {
        kAudioFormatLinearPCM => {
            if asbd.bits_per_channel == 0 {
                asbd.bits_per_channel = 16;
            }
            asbd.frames_per_packet = 1;
            if asbd.bytes_per_frame == 0 {
                let is_non_interleaved = (asbd.format_flags & (1 << 5)) != 0;
                let ch = if is_non_interleaved {
                    1
                } else {
                    asbd.channels_per_frame
                };
                asbd.bytes_per_frame = (asbd.bits_per_channel / 8) * ch;
            }
            asbd.bytes_per_packet = asbd.bytes_per_frame;
        }
        kAudioFormatAppleIMA4 => {
            asbd.frames_per_packet = 64;
            asbd.bytes_per_packet = 34 * asbd.channels_per_frame;
            asbd.bytes_per_frame = 0;
            asbd.bits_per_channel = 0;
        }
        kAudioFormatMPEGLayer3 => {
            asbd.frames_per_packet = 1152;
        }
        kAudioFormatMPEG4AAC => {
            asbd.frames_per_packet = 1024;
        }
        _ => {}
    }
    asbd
}

fn decoders_for_specifier(
    env: &Environment,
    specifier_size: u32,
    specifier: crate::mem::ConstPtr<u8>,
) -> Vec<AudioClassDescription> {
    let ids: &[AudioFormatID] = if !specifier.is_null() && specifier_size >= 4 {
        let wanted = env.mem.read(specifier.cast::<AudioFormatID>());
        if DECODE_FORMAT_IDS.contains(&wanted) {
            return vec![AudioClassDescription {
                mType: kAudioFormatProperty_Decoders,
                mSubType: wanted,
                mManufacturer: fourcc(b"appl"),
            }];
        }
        &[]
    } else {
        &DECODE_FORMAT_IDS
    };
    ids.iter()
        .map(|&id| AudioClassDescription {
            mType: kAudioFormatProperty_Decoders,
            mSubType: id,
            mManufacturer: fourcc(b"appl"),
        })
        .collect()
}

pub fn AudioFormatGetPropertyInfo(
    env: &mut Environment,
    property_id: AudioFilePropertyID,
    specifier_size: u32,
    specifier: crate::mem::ConstPtr<u8>,
    out_property_data_size: MutPtr<u32>,
) -> OSStatus {
    let size = match property_id {
        kAudioFormatProperty_FormatInfo => guest_size_of::<AudioStreamBasicDescription>(),
        kAudioFormatProperty_FormatIsVBR | kAudioFormatProperty_FormatIsExternallyFramed => 4,
        kAudioFormatProperty_DecodeFormatIDs => {
            (DECODE_FORMAT_IDS.len() as u32) * guest_size_of::<AudioFormatID>()
        }
        kAudioFormatProperty_Decoders => {
            (decoders_for_specifier(env, specifier_size, specifier).len() as u32)
                * guest_size_of::<AudioClassDescription>()
        }
        _ => {
            let prop_name = debug_fourcc(property_id);
            log_once!(
                "Warning: AudioFormatGetPropertyInfo(property='{}') unimplemented; \
                 returning size=0",
                prop_name
            );
            0
        }
    };

    if !out_property_data_size.is_null() {
        env.mem.write(out_property_data_size, size);
    }
    kAudioFileSuccess
}

/// `AudioFormatGetProperty` — retrieve audio format property data.
pub fn AudioFormatGetProperty(
    env: &mut Environment,
    property_id: AudioFilePropertyID,
    specifier_size: u32,
    specifier: crate::mem::ConstPtr<u8>,
    io_property_data_size: MutPtr<u32>,
    out_property_data: MutVoidPtr,
) -> OSStatus {
    if io_property_data_size.is_null() {
        return paramErr;
    }
    let available = env.mem.read(io_property_data_size);
    match property_id {
        kAudioFormatProperty_FormatInfo => {
            let needed = guest_size_of::<AudioStreamBasicDescription>();
            if available < needed || out_property_data.is_null() {
                return kAudioFileBadPropertySizeError;
            }
            let asbd = env
                .mem
                .read(out_property_data.cast::<AudioStreamBasicDescription>());
            env.mem
                .write(out_property_data.cast(), fill_format_info(asbd));
            env.mem.write(io_property_data_size, needed);
            kAudioFileSuccess
        }
        kAudioFormatProperty_FormatIsVBR => {
            if available < 4 || out_property_data.is_null() {
                return kAudioFileBadPropertySizeError;
            }
            let is_vbr = if !specifier.is_null()
                && specifier_size >= guest_size_of::<AudioStreamBasicDescription>()
            {
                let asbd = env
                    .mem
                    .read(specifier.cast::<AudioStreamBasicDescription>());
                u32::from(asbd.bytes_per_packet == 0 || asbd.frames_per_packet == 0)
            } else {
                0
            };
            env.mem.write(out_property_data.cast(), is_vbr);
            env.mem.write(io_property_data_size, 4u32);
            kAudioFileSuccess
        }
        kAudioFormatProperty_FormatIsExternallyFramed => {
            if available < 4 || out_property_data.is_null() {
                return kAudioFileBadPropertySizeError;
            }
            let ext = if !specifier.is_null()
                && specifier_size >= guest_size_of::<AudioStreamBasicDescription>()
            {
                let asbd = env
                    .mem
                    .read(specifier.cast::<AudioStreamBasicDescription>());
                u32::from(asbd.format_id != kAudioFormatLinearPCM)
            } else {
                0
            };
            env.mem.write(out_property_data.cast(), ext);
            env.mem.write(io_property_data_size, 4u32);
            kAudioFileSuccess
        }
        kAudioFormatProperty_DecodeFormatIDs => {
            let needed = (DECODE_FORMAT_IDS.len() as u32) * guest_size_of::<AudioFormatID>();
            if available < needed || out_property_data.is_null() {
                return kAudioFileBadPropertySizeError;
            }
            let out = out_property_data.cast::<AudioFormatID>();
            for (i, &id) in DECODE_FORMAT_IDS.iter().enumerate() {
                env.mem.write(out + i as GuestUSize, id);
            }
            env.mem.write(io_property_data_size, needed);
            kAudioFileSuccess
        }
        kAudioFormatProperty_Decoders => {
            let decoders = decoders_for_specifier(env, specifier_size, specifier);
            let needed = (decoders.len() as u32) * guest_size_of::<AudioClassDescription>();
            if available < needed || out_property_data.is_null() {
                return kAudioFileBadPropertySizeError;
            }
            let out = out_property_data.cast::<AudioClassDescription>();
            for (i, &desc) in decoders.iter().enumerate() {
                env.mem.write(out + i as GuestUSize, desc);
            }
            env.mem.write(io_property_data_size, needed);
            kAudioFileSuccess
        }
        _ => {
            let prop_name = debug_fourcc(property_id);
            log_once!(
                "Warning: AudioFormatGetProperty(property='{}') unimplemented; \
                 returning empty",
                prop_name
            );
            env.mem.write(io_property_data_size, 0u32);
            kAudioFileSuccess
        }
    }
}

// =========================================================================
// MARK: - Exports
// =========================================================================

// Число _ = число параметров функции минус 1 (env не считается)
pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(AudioFileCreateWithURL(_, _, _, _, _)),
    export_c_func!(AudioFileInitializeWithCallbacks(_, _, _, _, _, _, _, _, _)),
    export_c_func!(AudioFileOpenURL(_, _, _, _)),
    export_c_func!(AudioFileOpenWithCallbacks(_, _, _, _, _, _, _)),
    export_c_func!(AudioFileClose(_)),
    export_c_func!(AudioFileReadBytes(_, _, _, _, _)),
    export_c_func!(AudioFileWriteBytes(_, _, _, _, _)),
    export_c_func!(AudioFileReadPackets(_, _, _, _, _, _, _)),
    export_c_func!(AudioFileReadPacketData(_, _, _, _, _, _, _)),
    export_c_func!(AudioFileWritePackets(_, _, _, _, _, _, _)),
    export_c_func!(AudioFileGetPropertyInfo(_, _, _, _)),
    export_c_func!(AudioFileGetProperty(_, _, _, _)),
    export_c_func!(AudioFileSetProperty(_, _, _, _)),
    export_c_func!(AudioFileCountUserData(_, _, _)),
    export_c_func!(AudioFileGetUserDataSize(_, _, _, _)),
    export_c_func!(AudioFileGetUserDataSize64(_, _, _, _)),
    export_c_func!(AudioFileGetUserData(_, _, _, _, _)),
    export_c_func!(AudioFileGetUserDataAtOffset(_, _, _, _, _, _)),
    export_c_func!(AudioFileSetUserData(_, _, _, _, _)),
    export_c_func!(AudioFileRemoveUserData(_, _, _)),
    export_c_func!(AudioFileGetGlobalInfoSize(_, _, _, _)),
    export_c_func!(AudioFileGetGlobalInfo(_, _, _, _, _)),
    export_c_func!(AudioFileOptimize(_)),
    export_c_func!(AudioFormatGetPropertyInfo(_, _, _, _)),
    export_c_func!(AudioFormatGetProperty(_, _, _, _, _)),
];

#[cfg(test)]
mod packet_read_tests {
    use super::*;

    #[test]
    fn packet_data_finishes_with_a_short_buffer_then_zero_packets() {
        let capacity = Some(4096);
        let request = fixed_packet_bytes(2048, 2, capacity).unwrap();
        for available in [4096, 1438, 0] {
            assert_eq!(packet_read_status(capacity, available < request), 0);
        }
        assert_eq!(packet_read_status(None, true), eofErr);
        assert_eq!(packet_read_status(None, false), 0);
    }

    #[test]
    fn fixed_packets_fit_whole_in_the_byte_capacity() {
        assert_eq!(fixed_packet_bytes(8, 2, Some(5)), Some(4));
        assert_eq!(fixed_packet_bytes(8, 2, Some(1)), Some(0));
        assert_eq!(fixed_packet_bytes(8, 2, None), Some(16));
        assert_eq!(fixed_packet_bytes(u32::MAX, 2, Some(8)), Some(8));
        assert_eq!(fixed_packet_bytes(u32::MAX, 2, None), None);
    }

    #[test]
    fn descriptions_of_fixed_size_packets_are_left_alone() {
        let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
        let options = crate::options::Options {
            headless: true,
            popup_errors: false,
            ..Default::default()
        };
        let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
        let env = &mut Environment::new_without_app(options, icon).unwrap();
        let file = env.mem.alloc_and_write(OpaqueAudioFileID { _filler: 0 });
        State::get(&mut env.framework_state)
            .audio_files
            .insert(file, create_dummy_audio_file());

        let num_packets = env.mem.alloc_and_write(2u32);
        let descriptions = env.mem.alloc(32);
        env.mem.bytes_at_mut(descriptions.cast(), 32).fill(0xaa);
        let buffer = env.mem.alloc(8);
        let status = AudioFileReadPackets(
            env,
            file,
            false,
            MutPtr::null(),
            descriptions,
            0,
            num_packets,
            buffer,
        );
        assert_eq!(status, 0);
        assert_eq!(env.mem.read(num_packets), 2);
        assert_eq!(env.mem.bytes_at(descriptions.cast(), 32), [0xaa; 32]);
    }
}

#[cfg(test)]
mod output_file_tests {
    use super::*;

    fn pcm16_mono() -> (AudioStreamBasicDescription, Vec<u8>) {
        let samples = [i16::MIN, -1, 0, 1, i16::MAX];
        let data = samples.into_iter().flat_map(i16::to_le_bytes).collect();
        (
            AudioStreamBasicDescription {
                sample_rate: 44100.0,
                format_id: kAudioFormatLinearPCM,
                format_flags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
                bytes_per_packet: 2,
                frames_per_packet: 1,
                bytes_per_frame: 2,
                channels_per_frame: 1,
                bits_per_channel: 16,
                _reserved: 0,
            },
            data,
        )
    }

    fn assert_roundtrip(file_type: AudioFileTypeID) {
        let (format, expected) = pcm16_mono();
        let encoded = encode_audio_file(file_type, &format, &expected).unwrap();
        let mut decoded = audio::AudioFile::read_from_vec(encoded).unwrap();
        assert_eq!(decoded.byte_count(), expected.len() as u64);
        let mut actual = vec![0; expected.len()];
        assert_eq!(decoded.read_bytes(0, &mut actual).unwrap(), expected.len());
        assert_eq!(actual, expected);
    }

    #[test]
    fn caf_output_roundtrips_pcm() {
        assert_roundtrip(kAudioFileCAFType);
    }

    #[test]
    fn wave_output_roundtrips_pcm() {
        assert_roundtrip(kAudioFileWaveType);
    }
}

#[cfg(test)]
mod format_list_tests {
    use super::*;

    #[test]
    fn format_list_item_matches_the_ios_layout() {
        // AudioStreamBasicDescription (40 bytes) + AudioChannelLayoutTag.
        assert_eq!(guest_size_of::<AudioFormatListItem>(), 44);
        assert_eq!(property_size(kAudioFilePropertyFormatList), 44);
        // 'flst' used to be mistaken for kAudioFilePropertyPacketToFrame.
        assert_ne!(
            kAudioFilePropertyFormatList,
            kAudioFilePropertyPacketToFrame
        );
    }

    #[test]
    fn channel_layout_tags() {
        assert_eq!(channel_layout_tag(1), 0x0064_0001);
        assert_eq!(channel_layout_tag(2), 0x0065_0002);
        assert_eq!(channel_layout_tag(6), 0xFFFF_0006);
    }

    #[test]
    fn fill_format_info_populates_ima4_and_lpcm_fields() {
        assert_eq!(guest_size_of::<AudioClassDescription>(), 12);
        let lpcm = fill_format_info(AudioStreamBasicDescription {
            sample_rate: 0.0,
            format_id: kAudioFormatLinearPCM,
            format_flags: 0,
            bytes_per_packet: 0,
            frames_per_packet: 0,
            bytes_per_frame: 0,
            channels_per_frame: 2,
            bits_per_channel: 16,
            _reserved: 0,
        });
        assert_eq!({ lpcm.sample_rate }, 44100.0);
        assert_eq!({ lpcm.frames_per_packet }, 1);
        assert_eq!({ lpcm.bytes_per_frame }, 4);
        assert_eq!({ lpcm.bytes_per_packet }, 4);

        let ima = fill_format_info(AudioStreamBasicDescription {
            sample_rate: 22050.0,
            format_id: kAudioFormatAppleIMA4,
            format_flags: 0,
            bytes_per_packet: 0,
            frames_per_packet: 0,
            bytes_per_frame: 0,
            channels_per_frame: 2,
            bits_per_channel: 0,
            _reserved: 0,
        });
        assert_eq!({ ima.frames_per_packet }, 64);
        assert_eq!({ ima.bytes_per_packet }, 68);
    }
}
