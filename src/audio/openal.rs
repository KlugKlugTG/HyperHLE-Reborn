/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Wrapper for OpenAL usage.

// ============================================================
// ИСПРАВЛЕНИЕ:
//
// OpenAL::GetBufferi — параметр value должен быть *const ALint → *mut ALint
//
// СТАРОЕ: pub unsafe fn GetBufferi(&self, buffer: ALuint, param: ALenum, value: *const ALint)
// НОВОЕ:  pub unsafe fn GetBufferi(&self, buffer: ALuint, param: ALenum, value: *mut ALint)
//
// alGetBufferi в OpenAL API является getter-функцией: она ЗАПИСЫВАЕТ
// возвращаемое целое значение по указателю value. В al.h объявлено:
//   AL_API void AL_APIENTRY alGetBufferi(ALuint buffer, ALenum param, ALint *value);
// Передача *const ALint означает, что вызывающий код не может получить
// результат через изменяемую ссылку, а Rust не позволяет тривиально
// передать &mut i32 туда, где ожидается *const.
// Исправлено в соответствии с lib.rs (openal-soft wrapper).
// ============================================================

use al_sys::alc_types::{ALCcontext, ALCdevice};
use std::marker::PhantomData;
use touchHLE_openal_soft_wrapper as al_sys;
use touchHLE_openal_soft_wrapper::alc_types::ALCint;

pub use al_sys::al_defines::*;
pub use al_sys::al_types;
pub use al_sys::alc_defines::*;
pub use al_sys::alc_types;
pub use al_sys::{
    alcCaptureCloseDevice, alcCaptureOpenDevice, alcCaptureSamples, alcCaptureStart,
    alcCaptureStop, alcCloseDevice, alcGetEnumValue, alcGetError, alcGetIntegerv, alcGetString,
    alcIsExtensionPresent, alcOpenDevice,
};

use al_types::*;

// OpenAL Soft AL_SOFT_hold_on_disconnect (alc/inprogext.h).
#[cfg(any(target_os = "android", test))]
const AL_STOP_SOURCES_ON_DISCONNECT_SOFT: ALenum = 0x19ab;

/// Suspend the mixer while SDL blocks the guest. Unlike pausing each
/// source, this preserves which sounds the game itself had paused.
///
/// # Safety
/// The caller must hold a live OpenAL Soft playback device throughout.
#[cfg(any(target_os = "android", test))]
pub(crate) unsafe fn set_device_paused(device: *mut ALCdevice, paused: bool) {
    if paused {
        unsafe { al_sys::alcDevicePauseSOFT(device) };
        return;
    }

    unsafe { al_sys::alcDeviceResumeSOFT(device) };
    // A lost output route can also make the backend restart fail.
    // Reopen in place to keep all context, buffer and source handles.
    const ALC_CONNECTED: ALCint = 0x313;
    let mut connected = 1;
    unsafe { al_sys::alcGetIntegerv(device, ALC_CONNECTED, 1, &mut connected) };
    if connected == 0 {
        let ok =
            unsafe { al_sys::alcReopenDeviceSOFT(device, std::ptr::null(), std::ptr::null()) };
        if ok == ALC_FALSE {
            log!("Could not reopen disconnected OpenAL output after resume");
        } else {
            log!("Reopened disconnected OpenAL output after resume");
        }
    }
}

static OPENALMANAGER_INSTANCE_EXISTS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
pub struct OpenALManager {}
impl OpenALManager {
    pub fn new() -> Result<Self, String> {
        if OPENALMANAGER_INSTANCE_EXISTS.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return Err("Only one OpenALManager can exist at a time!".to_string());
        }
        // OpenAL Soft picks a single playback backend at first-use time, based
        // on whichever entry in `BackendList` initialises first. On Linux the
        // ALSA backend's `init()` always succeeds whenever libasound is
        // present, even on hosts that have no sound cards (no `/dev/snd`,
        // sandboxes, headless containers, CI, etc.). The actual
        // `alcOpenDevice(NULL)` call then fails, and crucially OpenAL Soft has
        // no fallback: subsequent attempts (including `alcOpenDevice("No
        // Output")`) all go through the already-committed ALSA factory and
        // also fail, leaving touchHLE with no usable audio context. That used
        // to manifest as a black-screen crash because AudioToolbox would
        // unwind the main thread when its lazy OpenAL context could not be
        // created.
        //
        // Detect that situation up-front and ask OpenAL Soft to use its
        // `null` ("No Output") backend by setting `ALSOFT_DRIVERS=null`. The
        // env var is read on the first OpenAL call, so it must be set before
        // any device is opened. We only do this if the user hasn't already
        // chosen a driver explicitly.
        ensure_openal_backend_available();
        Ok(Self {})
    }
}

fn ensure_openal_backend_available() {
    // Respect any user-provided override.
    if std::env::var_os("ALSOFT_DRIVERS").is_some() {
        return;
    }

    if host_audio_backend_available() {
        return;
    }

    log!(
        "No host audio backend detected; forcing OpenAL Soft to use the \
        \"null\" (\"No Output\") backend so emulation can run silently. \
        Set ALSOFT_DRIVERS to override this fallback."
    );
    // SAFETY: `OpenALManager::new` runs once, very early in startup, before
    // touchHLE creates any worker thread, and before any OpenAL call has been
    // made. No other thread can be reading the environment concurrently.
    unsafe {
        std::env::set_var("ALSOFT_DRIVERS", "null");
        if std::env::var_os("ALSOFT_BUFFER_SIZE").is_none() {
            std::env::set_var("ALSOFT_BUFFER_SIZE", "1024");
        }
    }
}

#[cfg(target_os = "linux")]
fn host_audio_backend_available() -> bool {
    // ALSA: `/dev/snd` is the canonical sound-device tree the kernel exposes
    // when at least one sound card is present.
    if std::path::Path::new("/dev/snd").exists() {
        return true;
    }

    // PulseAudio / PipeWire user sockets.
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        let runtime = std::path::Path::new(&runtime);
        if runtime.join("pulse").join("native").exists() || runtime.join("pipewire-0").exists() {
            return true;
        }
    }

    // Out-of-band PulseAudio configuration.
    if std::env::var_os("PULSE_SERVER").is_some()
        || std::env::var_os("PULSE_RUNTIME_PATH").is_some()
    {
        return true;
    }
    false
}

#[cfg(not(target_os = "linux"))]
fn host_audio_backend_available() -> bool {
    // CoreAudio / WASAPI / OpenAL on Apple / Windows / Android are part of
    // the OS and are always available, so we don't need to probe.
    true
}

impl Drop for OpenALManager {
    fn drop(&mut self) {
        OPENALMANAGER_INSTANCE_EXISTS.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

#[derive(Debug)]
pub struct OpenALContext {
    context: *mut ALCcontext,
    // We don't need to guarantee the lifetime or thread-safety of the device -
    // OpenAL (should) do that for us.
    device: *mut ALCdevice,
    /// Contexts made from a guest device borrow it; internally opened devices
    /// must be closed after their context has been destroyed.
    owns_device: bool,
    #[cfg(any(target_os = "android", test))]
    hold_on_disconnect: bool,
}

impl OpenALContext {
    pub fn new(_manager: &mut OpenALManager) -> Result<Self, String> {
        // Try the host's default audio device first.
        let mut device = unsafe { al_sys::alcOpenDevice(std::ptr::null()) };
        if device.is_null() {
            // Fall back to OpenAL Soft's "No Output" null backend so that
            // emulation can keep running on hosts without a working audio
            // device (for example: headless/CI hosts, broken ALSA configs,
            // restricted Android audio policies). Sound will be silent, but
            // the emulator will not crash and the audio APIs will continue
            // to behave as expected from the guest's perspective.
            log!(
                "Could not open default OpenAL device; \
                 falling back to OpenAL Soft \"No Output\" (silent) backend. \
                 Sound will not be audible."
            );
            let null_name = b"No Output\0";
            device = unsafe { al_sys::alcOpenDevice(null_name.as_ptr() as *const _) };
            if device.is_null() {
                return Err(
                    "Could not open OpenAL device (default and \"No Output\" both failed)"
                        .to_string(),
                );
            }
        }
        match unsafe { Self::new_with_device_and_attrlist(_manager, device, std::ptr::null()) } {
            Ok(mut ctx) => {
                ctx.owns_device = true;
                Ok(ctx)
            }
            Err(e) => {
                log!(
                    "Could not create OpenAL context on selected device: {}; trying OpenAL Soft \"No Output\" backend.",
                    e
                );

                unsafe {
                    al_sys::alcCloseDevice(device);
                    // SAFETY: This is a last-chance fallback during audio context creation.
                    // touchHLE is still on the main startup/audio path here, and this is only
                    // used after the selected OpenAL device failed to create a context.
                    std::env::set_var("ALSOFT_DRIVERS", "null");
                }

                let null_name = b"No Output\0";
                let null_device = unsafe { al_sys::alcOpenDevice(null_name.as_ptr() as *const _) };

                if null_device.is_null() {
                    return Err(
                        "Could not open OpenAL null backend after context creation failure"
                            .to_string(),
                    );
                }

                match unsafe {
                    Self::new_with_device_and_attrlist(_manager, null_device, std::ptr::null())
                } {
                    Ok(mut ctx) => {
                        ctx.owns_device = true;
                        Ok(ctx)
                    }
                    Err(error) => {
                        unsafe { al_sys::alcCloseDevice(null_device) };
                        Err(error)
                    }
                }
            }
        }
    }

    pub unsafe fn new_with_device_and_attrlist(
        _manager: &mut OpenALManager,
        device: *mut ALCdevice,
        attrlist: *const ALCint,
    ) -> Result<Self, String> {
        let context = unsafe { al_sys::alcCreateContext(device, attrlist) };
        if context.is_null() {
            return Err("Could not open OpenAL context".to_string());
        }
        log_dbg!(
            "New OpenAL device ({:?}) and context ({:?})",
            device,
            context
        );
        let device_name = unsafe {
            let ptr = al_sys::alcGetString(device, ALC_DEVICE_SPECIFIER);
            if ptr.is_null() {
                "<unknown>".to_string()
            } else {
                std::ffi::CStr::from_ptr(ptr)
                    .to_string_lossy()
                    .into_owned()
            }
        };
        log_once!("OpenAL backend initialized: device=\"{}\"", device_name);
        Ok(Self {
            context,
            device,
            owns_device: false,
            #[cfg(any(target_os = "android", test))]
            hold_on_disconnect: false,
        })
    }

    pub fn make_current<'al_ctx, 'manager: 'al_ctx>(
        &'al_ctx mut self,
        _manager: &'manager mut OpenALManager,
    ) -> OpenAL<'al_ctx> {
        // OpenALsoft already caches the current context, no need to
        // check ourselves.
        let ret = unsafe { al_sys::alcMakeContextCurrent(self.context) };
        assert!(ret == ALC_TRUE);
        // Configure each context before its first source can play. Otherwise
        // a disconnect stops even looping sources before we can reopen.
        #[cfg(any(target_os = "android", test))]
        if !self.hold_on_disconnect {
            unsafe { al_sys::alDisable(AL_STOP_SOURCES_ON_DISCONNECT_SOFT) };
            self.hold_on_disconnect = true;
        }
        OpenAL {
            _al_lifetime: PhantomData,
        }
    }

    pub fn SuspendContext(&mut self) {
        unsafe { al_sys::alcSuspendContext(self.context) };
    }

    pub fn ProcessContext(&mut self) {
        unsafe { al_sys::alcProcessContext(self.context) };
    }

    pub fn GetContextsDevice(&self) -> *mut ALCdevice {
        self.device
    }

    // According to both OpenAL docs and OpenALsoft source code, this is
    // context independent, and can be called without one active.
    pub unsafe fn GetEnumValue(enumName: *const ALchar) -> ALenum {
        al_sys::alGetEnumValue(enumName)
    }
}

impl Drop for OpenALContext {
    fn drop(&mut self) {
        // Release a current context before destruction (OpenAL 1.1, 6.2.6).
        if unsafe { al_sys::alcGetCurrentContext() } == self.context {
            unsafe { al_sys::alcMakeContextCurrent(std::ptr::null_mut()) };
        }
        unsafe { al_sys::alcDestroyContext(self.context) };
        // alcDestroyContext leaves its device open. On Windows that also
        // leaves WASAPI's message thread joinable at native process shutdown.
        // https://www.openal.org/documentation/openal-1.1-specification.pdf
        if self.owns_device {
            unsafe { al_sys::alcCloseDevice(self.device) };
        }
    }
}

pub struct OpenAL<'al_ctx> {
    _al_lifetime: PhantomData<&'al_ctx ()>,
}

impl OpenAL<'_> {
    pub unsafe fn GetError(&self) -> ALenum {
        al_sys::alGetError()
    }

    pub unsafe fn DistanceModel(&self, value: ALenum) {
        al_sys::alDistanceModel(value)
    }

    pub unsafe fn IsBuffer(&self, buffer: ALuint) -> ALboolean {
        al_sys::alIsBuffer(buffer)
    }
    pub unsafe fn IsSource(&self, source: ALuint) -> ALboolean {
        al_sys::alIsSource(source)
    }
    pub unsafe fn IsExtensionPresent(&self, extName: *const ALchar) -> ALboolean {
        al_sys::alIsExtensionPresent(extName)
    }

    pub unsafe fn Enable(&self, capability: ALenum) {
        al_sys::alEnable(capability)
    }
    pub unsafe fn Disable(&self, capability: ALenum) {
        al_sys::alDisable(capability)
    }
    pub unsafe fn IsEnabled(&self, capability: ALenum) -> ALboolean {
        al_sys::alIsEnabled(capability)
    }
    pub unsafe fn GetBoolean(&self, param: ALenum) -> ALboolean {
        al_sys::alGetBoolean(param)
    }
    pub unsafe fn GetDouble(&self, param: ALenum) -> ALdouble {
        al_sys::alGetDouble(param)
    }
    pub unsafe fn GetFloat(&self, param: ALenum) -> ALfloat {
        al_sys::alGetFloat(param)
    }
    pub unsafe fn GetInteger(&self, param: ALenum) -> ALint {
        al_sys::alGetInteger(param)
    }
    pub unsafe fn GetBufferf(&self, buffer: ALuint, param: ALenum, value: *mut ALfloat) {
        al_sys::alGetBufferf(buffer, param, value)
    }

    // FIX: value изменён с *const ALint на *mut ALint —
    // alGetBufferi записывает значение по этому указателю.
    pub unsafe fn GetBufferi(&self, buffer: ALuint, param: ALenum, value: *mut ALint) {
        al_sys::alGetBufferi(buffer, param, value)
    }

    pub unsafe fn Listenerf(&self, param: ALenum, value: ALfloat) {
        al_sys::alListenerf(param, value)
    }
    pub unsafe fn Listener3f(
        &self,
        param: ALenum,
        value1: ALfloat,
        value2: ALfloat,
        value3: ALfloat,
    ) {
        al_sys::alListener3f(param, value1, value2, value3)
    }
    pub unsafe fn Listenerfv(&self, param: ALenum, values: *const ALfloat) {
        al_sys::alListenerfv(param, values)
    }
    pub unsafe fn Listeneri(&self, param: ALenum, value: ALint) {
        al_sys::alListeneri(param, value)
    }
    pub unsafe fn Listener3i(&self, param: ALenum, value1: ALint, value2: ALint, value3: ALint) {
        al_sys::alListener3i(param, value1, value2, value3)
    }
    pub unsafe fn Listeneriv(&self, param: ALenum, values: *const ALint) {
        al_sys::alListeneriv(param, values)
    }

    pub unsafe fn GetListenerf(&self, param: ALenum, value: *mut ALfloat) {
        al_sys::alGetListenerf(param, value)
    }
    pub unsafe fn GetListener3f(
        &self,
        param: ALenum,
        value1: *mut ALfloat,
        value2: *mut ALfloat,
        value3: *mut ALfloat,
    ) {
        al_sys::alGetListener3f(param, value1, value2, value3)
    }
    pub unsafe fn GetListenerfv(&self, param: ALenum, values: *mut ALfloat) {
        al_sys::alGetListenerfv(param, values)
    }
    pub unsafe fn GetListeneri(&self, param: ALenum, value: *mut ALint) {
        al_sys::alGetListeneri(param, value)
    }
    pub unsafe fn GetListener3i(
        &self,
        param: ALenum,
        value1: *mut ALint,
        value2: *mut ALint,
        value3: *mut ALint,
    ) {
        al_sys::alGetListener3i(param, value1, value2, value3)
    }
    pub unsafe fn GetListeneriv(&self, param: ALenum, values: *mut ALint) {
        al_sys::alGetListeneriv(param, values)
    }

    pub unsafe fn GenSources(&self, n: ALsizei, sources: *mut ALuint) {
        al_sys::alGenSources(n, sources)
    }
    pub unsafe fn DeleteSources(&self, n: ALsizei, sources: *const ALuint) {
        al_sys::alDeleteSources(n, sources)
    }

    pub unsafe fn Sourcef(&self, source: ALuint, param: ALenum, value: ALfloat) {
        al_sys::alSourcef(source, param, value)
    }
    pub unsafe fn Source3f(
        &self,
        source: ALuint,
        param: ALenum,
        value1: ALfloat,
        value2: ALfloat,
        value3: ALfloat,
    ) {
        al_sys::alSource3f(source, param, value1, value2, value3)
    }
    pub unsafe fn Sourcefv(&self, source: ALuint, param: ALenum, values: *const ALfloat) {
        al_sys::alSourcefv(source, param, values)
    }
    pub unsafe fn Sourcei(&self, source: ALuint, param: ALenum, value: ALint) {
        al_sys::alSourcei(source, param, value)
    }
    pub unsafe fn Source3i(
        &self,
        source: ALuint,
        param: ALenum,
        value1: ALint,
        value2: ALint,
        value3: ALint,
    ) {
        al_sys::alSource3i(source, param, value1, value2, value3)
    }
    pub unsafe fn Sourceiv(&self, source: ALuint, param: ALenum, values: *const ALint) {
        al_sys::alSourceiv(source, param, values)
    }

    pub unsafe fn GetSourcef(&self, source: ALuint, param: ALenum, value: *mut ALfloat) {
        al_sys::alGetSourcef(source, param, value)
    }
    pub unsafe fn GetSource3f(
        &self,
        source: ALuint,
        param: ALenum,
        value1: *mut ALfloat,
        value2: *mut ALfloat,
        value3: *mut ALfloat,
    ) {
        al_sys::alGetSource3f(source, param, value1, value2, value3)
    }
    pub unsafe fn GetSourcefv(&self, source: ALuint, param: ALenum, values: *mut ALfloat) {
        al_sys::alGetSourcefv(source, param, values)
    }
    pub unsafe fn GetSourcei(&self, source: ALuint, param: ALenum, value: *mut ALint) {
        al_sys::alGetSourcei(source, param, value)
    }
    pub unsafe fn GetSource3i(
        &self,
        source: ALuint,
        param: ALenum,
        value1: *mut ALint,
        value2: *mut ALint,
        value3: *mut ALint,
    ) {
        al_sys::alGetSource3i(source, param, value1, value2, value3)
    }
    pub unsafe fn GetSourceiv(&self, source: ALuint, param: ALenum, values: *mut ALint) {
        al_sys::alGetSourceiv(source, param, values)
    }

    pub unsafe fn SourcePlay(&self, source: ALuint) {
        al_sys::alSourcePlay(source)
    }
    pub unsafe fn SourcePause(&self, source: ALuint) {
        al_sys::alSourcePause(source)
    }
    pub unsafe fn SourceStop(&self, source: ALuint) {
        al_sys::alSourceStop(source)
    }
    pub unsafe fn SourceRewind(&self, source: ALuint) {
        al_sys::alSourceRewind(source)
    }

    pub unsafe fn SourcePlayv(&self, n: ALsizei, sources: *const ALuint) {
        al_sys::alSourcePlayv(n, sources)
    }
    pub unsafe fn SourcePausev(&self, n: ALsizei, sources: *const ALuint) {
        al_sys::alSourcePausev(n, sources)
    }
    pub unsafe fn SourceStopv(&self, n: ALsizei, sources: *const ALuint) {
        al_sys::alSourceStopv(n, sources)
    }
    pub unsafe fn SourceRewindv(&self, n: ALsizei, sources: *const ALuint) {
        al_sys::alSourceRewindv(n, sources)
    }

    pub unsafe fn SourceQueueBuffers(&self, source: ALuint, nb: ALsizei, buffers: *const ALuint) {
        al_sys::alSourceQueueBuffers(source, nb, buffers)
    }
    pub unsafe fn SourceUnqueueBuffers(&self, source: ALuint, nb: ALsizei, buffers: *mut ALuint) {
        al_sys::alSourceUnqueueBuffers(source, nb, buffers)
    }

    pub unsafe fn GenBuffers(&self, n: ALsizei, buffers: *mut ALuint) {
        al_sys::alGenBuffers(n, buffers)
    }
    pub unsafe fn DeleteBuffers(&self, n: ALsizei, buffers: *const ALuint) {
        al_sys::alDeleteBuffers(n, buffers)
    }

    pub unsafe fn BufferData(
        &self,
        buffer: ALuint,
        format: ALenum,
        data: *const ALvoid,
        size: ALsizei,
        samplerate: ALsizei,
    ) {
        al_sys::alBufferData(buffer, format, data, size, samplerate)
    }

    /// Like [Self::BufferData], but the result can be written to at any time,
    /// even while it plays. `None` if this isn't possible.
    pub unsafe fn writable_buffer(
        &self,
        buffer: ALuint,
        format: ALenum,
        data: *const ALvoid,
        size: ALsizei,
        samplerate: ALsizei,
    ) -> Option<*mut u8> {
        // AL_SOFTX_map_buffer (alc/inprogext.h).
        const WRITE: u32 = 0x2; // AL_MAP_WRITE_BIT_SOFT
        const PERSISTENT: u32 = 0x4; // AL_MAP_PERSISTENT_BIT_SOFT
        let access = WRITE | PERSISTENT;
        al_sys::alBufferStorageSOFT(buffer, format, data, size, samplerate, access);
        let memory = al_sys::alMapBufferSOFT(buffer, 0, size, access);
        (!memory.is_null()).then_some(memory.cast())
    }
    pub unsafe fn unmap_buffer(&self, buffer: ALuint) {
        al_sys::alUnmapBufferSOFT(buffer)
    }

    pub unsafe fn DopplerFactor(&self, dopplerFactor: ALfloat) {
        al_sys::alDopplerFactor(dopplerFactor)
    }
    pub unsafe fn DopplerVelocity(&self, dopplerVelocity: ALfloat) {
        al_sys::alDopplerVelocity(dopplerVelocity)
    }
    pub unsafe fn SpeedOfSound(&self, speed: ALfloat) {
        al_sys::alSpeedOfSound(speed)
    }
}

#[test]
fn playback_survives_device_sleep() {
    use std::time::{Duration, Instant};

    let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
    let mut manager = OpenALManager::new().unwrap();
    let mut context = OpenALContext::new(&mut manager).unwrap();
    let device = context.GetContextsDevice();
    let al = context.make_current(&mut manager);
    let mut source = 0;
    let mut buffer = 0;
    let samples = [128u8; 8000];
    unsafe {
        assert_eq!(al.IsEnabled(AL_STOP_SOURCES_ON_DISCONNECT_SOFT), 0);
        al.GenSources(1, &mut source);
        al.GenBuffers(1, &mut buffer);
        al.BufferData(buffer, AL_FORMAT_MONO8, samples.as_ptr().cast(), 8000, 8000);
        al.Sourcei(source, AL_BUFFER, buffer as ALint);
        set_device_paused(device, true);
        al.SourcePlay(source);
        let state = || {
            let mut value = 0;
            al.GetSourcei(source, AL_SOURCE_STATE, &mut value);
            value
        };
        assert_eq!(state(), AL_PLAYING);
        std::thread::sleep(Duration::from_millis(1100));
        assert_eq!(state(), AL_PLAYING);
        set_device_paused(device, false);
        let deadline = Instant::now() + Duration::from_secs(5);
        while state() == AL_PLAYING && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(state(), AL_STOPPED);
        al.DeleteSources(1, &source);
        al.DeleteBuffers(1, &buffer);
    }
}
