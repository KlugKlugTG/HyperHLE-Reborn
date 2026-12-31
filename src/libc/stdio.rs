/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `stdio.h`

use super::posix_io::{
    self, off_t, O_APPEND, O_CREAT, O_RDONLY, O_RDWR, O_TRUNC, O_WRONLY, STDERR_FILENO,
    STDIN_FILENO, STDOUT_FILENO,
};
use crate::dyld::{
    export_c_func, export_c_func_aliased, ConstantExports, FunctionExports, HostConstant,
};
use crate::fs::{FsError, GuestPath};
use crate::libc::errno::{
    get_errno, set_errno, EACCES, EBADF, EILSEQ, EINVAL, ENOENT, ENOTDIR, ENOTEMPTY, EOVERFLOW,
};
use crate::libc::string::strlen;
use crate::libc::wchar::{wchar_t, wint_t, WEOF};
use crate::mem::{
    guest_size_of, ConstPtr, ConstVoidPtr, GuestUSize, Mem, MutPtr, MutVoidPtr, Ptr, SafeRead,
};
use crate::Environment;

use std::collections::HashMap;

// Standard C functions

pub mod printf;

const EOF: i32 = -1;

struct FILEHostObject {
    /// `ungetc()` implementation
    pushbacks: Vec<u8>,
    /// `ferror()` implementation
    error: bool,
}

#[allow(clippy::upper_case_acronyms)]
#[repr(C)]
/// C `FILE` struct (`struct __sFILE`), with Darwin's 32-bit layout.
///
/// Apple's `stdio.h` declares this struct publicly, and its `getc()`, `putc()`,
/// `feof()`, `ferror()`, `clearerr()` and `fileno()` macros and inline
/// functions compile accesses to these fields straight into the app:
///
/// ```c
/// #define __sgetc(p) (--(p)->_r < 0 ? __srget(p) : (int)(*(p)->_p++))
/// #define __sputc(c, p) (--(p)->_w >= 0 || ... ? ... : __swbuf(c, p))
/// ```
///
/// HyperHLE does not buffer in guest memory, so `_r` and `_w` always stay 0
/// between calls. That sends every macro use to `__srget()`/`__swbuf()`.
///
/// Source: <https://github.com/apple-oss-distributions/Libc/blob/main/include/_stdio.h>
struct FILE {
    /// Current position in the buffer.
    _p: MutPtr<u8>,
    /// Read space left for `getc()`.
    _r: i32,
    /// Write space left for `putc()`.
    _w: i32,
    /// `__SRD`, `__SEOF` etc.
    _flags: i16,
    /// The file descriptor.
    _file: i16,
    _bf_base: MutPtr<u8>,
    _bf_size: i32,
    _lbfsize: i32,
    _cookie: MutVoidPtr,
    _close: MutVoidPtr,
    _read: MutVoidPtr,
    _seek: MutVoidPtr,
    _write: MutVoidPtr,
    _ub_base: MutPtr<u8>,
    _ub_size: i32,
    _extra: MutVoidPtr,
    _ur: i32,
    _ubuf_and_nbuf: [u8; 4],
    _lb_base: MutPtr<u8>,
    _lb_size: i32,
    _blksize: i32,
    _offset: [u32; 2],
}
unsafe impl SafeRead for FILE {}

const __SNBF: i16 = 0x0002;
const __SRD: i16 = 0x0004;
const __SWR: i16 = 0x0008;
const __SRW: i16 = 0x0010;
const __SEOF: i16 = 0x0020;
const __SERR: i16 = 0x0040;

const FILE_R_OFFSET: GuestUSize = std::mem::offset_of!(FILE, _r) as GuestUSize;
const FILE_W_OFFSET: GuestUSize = std::mem::offset_of!(FILE, _w) as GuestUSize;
const FILE_FLAGS_OFFSET: GuestUSize = std::mem::offset_of!(FILE, _flags) as GuestUSize;
const FILE_FD_OFFSET: GuestUSize = std::mem::offset_of!(FILE, _file) as GuestUSize;

impl FILE {
    /// An unbuffered stream for `fd`. `flags` is one of [__SRD], [__SWR] and
    /// [__SRW].
    fn new(fd: posix_io::FileDescriptor, flags: i16) -> Self {
        FILE {
            _p: Ptr::null(),
            _r: 0,
            _w: 0,
            _flags: flags | __SNBF,
            // Descriptors are allocated lowest-first, so they stay far below
            // the limit Darwin has here too.
            _file: fd.try_into().unwrap_or(-1),
            _bf_base: Ptr::null(),
            _bf_size: 0,
            _lbfsize: 0,
            _cookie: Ptr::null(),
            _close: Ptr::null(),
            _read: Ptr::null(),
            _seek: Ptr::null(),
            _write: Ptr::null(),
            _ub_base: Ptr::null(),
            _ub_size: 0,
            _extra: Ptr::null(),
            _ur: 0,
            _ubuf_and_nbuf: [0; 4],
            _lb_base: Ptr::null(),
            _lb_size: 0,
            _blksize: 0,
            _offset: [0; 2],
        }
    }

    /// Stream flags matching `open()` flags.
    fn flags_for_open_flags(open_flags: i32) -> i16 {
        if open_flags & O_RDWR != 0 {
            __SRW
        } else if open_flags & O_WRONLY != 0 {
            __SWR
        } else {
            __SRD
        }
    }
}

/// Descriptor of a guest stream (the `_file` field).
fn stream_fd(mem: &Mem, file_ptr: MutPtr<FILE>) -> posix_io::FileDescriptor {
    let fd: i16 = mem.read((file_ptr.cast::<u8>() + FILE_FD_OFFSET).cast::<i16>());
    fd.into()
}

/// How many streams are added at a time once all others are in use
/// (`NDYNAMIC` in Apple's Libc).
const STREAMS_PER_BLOCK: GuestUSize = 10;
/// Size of the `struct glue` that precedes the streams of a block. It also
/// means that no stream has the address of a heap allocation, so a mistaken
/// `free(stream)` is rejected, as it is on iOS.
const GLUE_SIZE: GuestUSize = 16;

/// Flags of a guest stream. A stream without any is not open.
fn stream_flags(mem: &Mem, file_ptr: MutPtr<FILE>) -> i16 {
    mem.read((file_ptr.cast::<u8>() + FILE_FLAGS_OFFSET).cast())
}

/// Take a closed stream for `fopen()` and friends, and set it up as `file`.
///
/// Darwin never gives the memory of a stream back to the heap: it reuses the
/// first one that has been closed. Apps that touch a stream after closing it,
/// or close it twice, therefore find a closed stream, rather than some other
/// object or the descriptor of an unrelated file.
/// <https://github.com/apple-oss-distributions/Libc/blob/Libc-763.13/stdio/FreeBSD/findfp.c>
fn acquire_stream(env: &mut Environment, file: FILE) -> MutPtr<FILE> {
    let pool = &env.libc_state.stdio.stream_pool;
    let closed = pool
        .iter()
        .copied()
        .find(|&stream| stream_flags(&env.mem, stream) == 0);
    let stream = closed.unwrap_or_else(|| {
        let size = guest_size_of::<FILE>() * STREAMS_PER_BLOCK;
        let block: MutPtr<u8> = env.mem.calloc(GLUE_SIZE + size).cast();
        let first: MutPtr<FILE> = (block + GLUE_SIZE).cast();
        env.libc_state
            .stdio
            .stream_pool
            .extend((0..STREAMS_PER_BLOCK).map(|i| first + i));
        first
    });
    env.mem.write(stream, file);
    State::get_mut(env).file_streams.insert(
        stream,
        FILEHostObject {
            pushbacks: Vec::new(),
            error: false,
        },
    );
    stream
}

/// Mark a stream as closed, which makes it available for reuse.
fn release_stream(env: &mut Environment, stream: MutPtr<FILE>) {
    State::get_mut(env).file_streams.remove(&stream);
    let mut closed = FILE::new(-1, 0);
    closed._flags = 0;
    env.mem.write(stream, closed);
}

/// Bring the fields that `stdio.h` macros access in line with the host state:
/// no buffered bytes, and the current EOF and error indicators.
fn sync_stream(env: &mut Environment, file_ptr: MutPtr<FILE>) {
    // The flags of a closed stream must stay clear, or it would look open.
    if file_ptr.is_null() || stream_flags(&env.mem, file_ptr) == 0 {
        return;
    }
    let fd = stream_fd(&env.mem, file_ptr);
    let eof = posix_io::eof(env, fd) != 0;
    let error = State::get_mut(env)
        .file_streams
        .get(&file_ptr)
        .is_some_and(|host_object| host_object.error);
    let base = file_ptr.cast::<u8>();
    env.mem.write((base + FILE_R_OFFSET).cast::<i32>(), 0);
    env.mem.write((base + FILE_W_OFFSET).cast::<i32>(), 0);
    let flags_ptr: MutPtr<i16> = (base + FILE_FLAGS_OFFSET).cast();
    let mut flags = env.mem.read(flags_ptr) & !(__SEOF | __SERR);
    if eof {
        flags |= __SEOF;
    }
    if error {
        flags |= __SERR;
    }
    env.mem.write(flags_ptr, flags);
}

#[derive(Default)]
pub struct State {
    file_streams: HashMap<MutPtr<FILE>, FILEHostObject>,
    /// Every stream that [acquire_stream] has allocated, open or closed.
    stream_pool: Vec<MutPtr<FILE>>,
    next_temporary_file_id: u64,
    tmpnam_buffer: Option<MutPtr<u8>>,
}
impl State {
    fn get_mut(env: &mut Environment) -> &mut Self {
        &mut env.libc_state.stdio
    }
    fn get_file_host_obj_mut(
        &mut self,
        mem: &mut Mem,
        file_ptr: MutPtr<FILE>,
    ) -> &mut FILEHostObject {
        // Lazily materialize a host object for any `FILE*` we don't know about
        // yet. This covers two scenarios that occur in real iPhone OS apps:
        //
        // 1. Standard streams (`stdin`/`stdout`/`stderr`): apps may use the
        //    libc-provided `FILE*` symbols without ever calling `fopen`, so
        //    there is no `FILEHostObject` until the first I/O call.
        // 2. App-provided `FILE*`s that got out of sync with our bookkeeping.
        //    Several games (e.g. the path that triggered HyperHLE log #1,
        //    Ankagua's resource loader) call `free()` directly on a `FILE*`,
        //    skipping `fclose()`. The allocator can then hand the same
        //    address back to a later `fopen()`, or — for read-only streams
        //    that were never tracked at all — the guest hands us the raw
        //    file descriptor wrapper without going through our `fopen()` at
        //    all. In either case, `get_mut(...).unwrap()` used to panic the
        //    whole emulator. POSIX `stdio` itself reports an error on
        //    invalid streams rather than aborting the process, so we mirror
        //    that behaviour: create a fresh host object with default state
        //    and let the surrounding code report errors via `errno` /
        //    `ferror()` if the underlying `fd` turns out to be invalid.
        self.file_streams.entry(file_ptr).or_insert_with(|| {
            let fd = stream_fd(mem, file_ptr);
            if !matches!(fd, STDIN_FILENO | STDOUT_FILENO | STDERR_FILENO) {
                log!(
                    "Warning: stdio host object for FILE* {:?} (fd {}) was \
                     missing; lazily recreating with default state. The guest \
                     likely called free() on the FILE* without fclose() or \
                     handed us a stream we never tracked.",
                    file_ptr,
                    fd
                );
            }
            FILEHostObject {
                pushbacks: Vec::new(),
                error: false,
            }
        });
        self.file_streams.get_mut(&file_ptr).unwrap()
    }
}

#[allow(non_camel_case_types)]
type fpos_t = off_t;

// https://github.com/apple-oss-distributions/Libc/blob/main/gen/FreeBSD/popen.c
// A pipe cannot be opened without spawning a child process.
fn popen(env: &mut Environment, _command: ConstPtr<u8>, mode: ConstPtr<u8>) -> MutPtr<FILE> {
    let error = if mode.is_null() {
        crate::libc::errno::EFAULT
    } else {
        match env.mem.cstr_at_utf8(mode) {
            Ok("r" | "w" | "r+" | "w+") => crate::libc::errno::ENOSYS,
            _ => EINVAL,
        }
    };
    set_errno(env, error);
    MutPtr::null()
}

fn fopen(env: &mut Environment, filename: ConstPtr<u8>, mode: ConstPtr<u8>) -> MutPtr<FILE> {
    // Geometry Dash music bypass: FMOD's streaming pipeline livelocks inside
    // the emulator (see audio::music_bypass), so watch for the game opening
    // its MP3 tracks and hand them to a host-side player instead.
    let mut music_track = None;
    if env.options.gd_music_bypass {
        let guest_path = crate::fs::GuestPathBuf::from(
            String::from_utf8_lossy(env.mem.cstr_at(filename)).into_owned(),
        );
        music_track = crate::audio::music_bypass::on_music_file_open(env, &guest_path);
    }
    // Some testing on macOS suggests Apple's implementation will just ignore
    // flags it doesn't know about, and unfortunately real-world apps seem to
    // rely on this, e.g. using "wt" to mean open for writing in text mode,
    // even though that's not a real flag. The one thing that is required is for
    // a known basic mode (r/w/a) to come first.

    let mode = env.mem.cstr_at(mode);
    let [basic_mode @ (b'r' | b'w' | b'a'), flags @ ..] = mode else {
        // Real Apple libc returns NULL + EINVAL for malformed modes. Match
        // that behaviour instead of taking down the host.
        log!(
            "Warning: fopen() called with unexpected/missing mode first character: {:?}; returning NULL.",
            mode.first()
        );
        set_errno(env, EINVAL);
        return Ptr::null();
    };
    let mut plus = false;
    for &flag in flags {
        match flag {
            // binary flag does nothing on UNIX
            b'b' => (),
            // text flag is meaningless on UNIX too
            b't' => (),
            b'+' => plus = true,
            other => {
                log!("Tolerating unrecognized fopen() mode flag: {:?}", other);
            }
        }
    }

    let flags = match (basic_mode, plus) {
        (b'r', false) => O_RDONLY,
        (b'r', true) => O_RDWR,
        (b'w', false) => O_WRONLY | O_CREAT | O_TRUNC,
        (b'w', true) => O_RDWR | O_CREAT | O_TRUNC,
        (b'a', false) => O_WRONLY | O_APPEND | O_CREAT,
        (b'a', true) => O_RDWR | O_APPEND | O_CREAT,
        _ => {
            // basic_mode is one of b'r' | b'w' | b'a' per the pattern above;
            // this arm is only reachable if that pattern is changed without
            // updating this match. Fall back to read-only as a safe default.
            log!(
                "Warning: fopen() basic_mode {:?} fell through; defaulting to O_RDONLY.",
                basic_mode
            );
            O_RDONLY
        }
    };

    match posix_io::open_direct(env, filename, flags) {
        -1 => Ptr::null(),
        fd => {
            let file = FILE::new(fd, FILE::flags_for_open_flags(flags));
            let res = acquire_stream(env, file);
            if let Some(name) = music_track {
                crate::audio::music_bypass::register_music_file(res.to_bits(), name);
            }
            res
        }
    }
}

/// `FILE *fdopen(int fd, const char *mode)` — wrap an already-open
/// descriptor. The mode string is advisory here; the descriptor's flags were
/// fixed at open() time.
fn fdopen(env: &mut Environment, fd: posix_io::FileDescriptor, mode: ConstPtr<u8>) -> MutPtr<FILE> {
    if !env.libc_state.posix_io.is_fd_open(fd) {
        set_errno(env, EBADF);
        return Ptr::null();
    }
    let flags = if mode.is_null() {
        __SRW
    } else {
        match env.mem.cstr_at(mode) {
            mode if mode.contains(&b'+') => __SRW,
            [b'r', ..] => __SRD,
            _ => __SWR,
        }
    };
    acquire_stream(env, FILE::new(fd, flags))
}

fn freopen(
    env: &mut Environment,
    filename: ConstPtr<u8>,
    mode: ConstPtr<u8>,
    stream: MutPtr<FILE>,
) -> MutPtr<FILE> {
    set_errno(env, 0);

    if stream.is_null() {
        return Ptr::null();
    }

    // 1. Сбрасываем буфер и закрываем старый дескриптор
    let old_fd = stream_fd(&env.mem, stream);
    let _ = posix_io::fflush(env, old_fd);
    let _ = posix_io::close(env, old_fd);

    // Очищаем состояние в хост-объекте (ошибки и возвращенные символы ungetc)
    let host_obj = env
        .libc_state
        .stdio
        .get_file_host_obj_mut(&mut env.mem, stream);
    host_obj.pushbacks.clear();
    host_obj.error = false;

    if filename.is_null() {
        log!("Warning: freopen() with NULL filename (changing mode) is not fully supported, returning NULL.");
        release_stream(env, stream);
        return Ptr::null();
    }

    // 2. Парсим режим открытия (точно так же, как в fopen)
    let mode_str = env.mem.cstr_at(mode);
    let [basic_mode @ (b'r' | b'w' | b'a'), flags @ ..] = mode_str else {
        log!(
            "freopen(): Unexpected or missing mode first character: {:?}",
            mode_str.first()
        );
        release_stream(env, stream);
        return Ptr::null();
    };

    let mut plus = false;
    for &flag in flags {
        match flag {
            b'b' => (), // бинарный флаг ничего не делает в UNIX
            b'+' => plus = true,
            other => {
                log!("Tolerating unrecognized freopen() mode flag: {:?}", other);
            }
        }
    }

    let open_flags = match (basic_mode, plus) {
        (b'r', false) => O_RDONLY,
        (b'r', true) => O_RDWR,
        (b'w', false) => O_WRONLY | O_CREAT | O_TRUNC,
        (b'w', true) => O_RDWR | O_CREAT | O_TRUNC,
        (b'a', false) => O_WRONLY | O_APPEND | O_CREAT,
        (b'a', true) => O_RDWR | O_APPEND | O_CREAT,
        _ => {
            log!(
                "Warning: freopen() basic_mode {:?} fell through; defaulting to O_RDONLY.",
                basic_mode
            );
            O_RDONLY
        }
    };

    // 3. Открываем новый файл
    let new_fd = posix_io::open_direct(env, filename, open_flags);

    if new_fd == -1 {
        // The original stream is closed even if the new file does not open.
        release_stream(env, stream);
        return Ptr::null();
    }

    // 4. Связываем новый дескриптор со старым потоком
    // В памяти гостя перезаписываем структуру FILE
    env.mem.write(
        stream,
        FILE::new(new_fd, FILE::flags_for_open_flags(open_flags)),
    );

    log_dbg!(
        "freopen() successfully reopened fd {} as new fd {} for stream {:?}",
        old_fd,
        new_fd,
        stream
    );

    stream
}

fn fread(
    env: &mut Environment,
    buffer: MutVoidPtr,
    item_size: GuestUSize,
    n_items: GuestUSize,
    file_ptr: MutPtr<FILE>,
) -> GuestUSize {
    let res = fread_inner(env, buffer, item_size, n_items, file_ptr);
    sync_stream(env, file_ptr);
    res
}
fn fread_inner(
    env: &mut Environment,
    mut buffer: MutVoidPtr,
    item_size: GuestUSize,
    n_items: GuestUSize,
    file_ptr: MutPtr<FILE>,
) -> GuestUSize {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    crate::audio::music_bypass::note_stdio_activity(file_ptr.to_bits());

    if item_size == 0 {
        return 0;
    }

    // Yes, the item_size/n_items split doesn't mean anything. The C standard
    // really does expect you to just multiply and divide like this, with no
    // attempt being made to ensure a whole number are read or written!
    let mut total_size = match item_size.checked_mul(n_items) {
        Some(total_size) => total_size,
        None => {
            // item_size * n_items overflows 32 bits; report an error
            // instead of wrapping (or panicking) and reading garbage.
            log!("Warning: fread(): item_size * n_items overflows; returning 0.",);
            set_errno(env, EOVERFLOW);
            return 0;
        }
    };
    if total_size == 0 {
        return 0;
    }
    let fd = stream_fd(&env.mem, file_ptr);
    let FILEHostObject {
        ref mut pushbacks, ..
    } = env
        .libc_state
        .stdio
        .get_file_host_obj_mut(&mut env.mem, file_ptr);
    let already_read = if !pushbacks.is_empty() {
        let to_copy = pushbacks.len().min(total_size as usize);
        let offset = pushbacks.len() - to_copy;

        pushbacks[offset..].reverse();
        let to_copy: GuestUSize = to_copy.try_into().unwrap();
        env.mem
            .bytes_at_mut(buffer.cast(), to_copy)
            .copy_from_slice(&pushbacks[offset..]);
        pushbacks.truncate(offset);

        total_size -= to_copy;
        let ptr: MutPtr<u8> = buffer.cast();
        buffer = (ptr + to_copy).cast();
        to_copy
    } else {
        0
    };
    // ungetc rewinds the descriptor for each pushed-back byte. Consume those
    // positions before reading from the descriptor again, as fgetc does.
    if already_read != 0 && posix_io::lseek(env, fd, off_t::from(already_read), SEEK_CUR) < 0 {
        env.libc_state
            .stdio
            .get_file_host_obj_mut(&mut env.mem, file_ptr)
            .error = true;
        return already_read / item_size;
    }
    // Real stdio `fread` keeps issuing read(2) calls until it has satisfied the
    // full request, hit end-of-file, or hit an error, and it sets the stream's
    // EOF indicator when a read returns 0 before the request is filled. A
    // single short read is therefore NOT reported as an error: the caller is
    // expected to check feof()/ferror() to tell EOF from a real failure.
    //
    // We previously did just one posix_io::read(). For a regular file that
    // returns fewer bytes than requested (the normal case near EOF), that left
    // the stream's EOF indicator unset, because posix_io::read only marks EOF
    // on a zero-length read. LevelDB's fread-based SequentialFile::Read relies
    // on `if (bytes < wanted && !feof(f)) return IOError;`, so the unset EOF
    // flag turned a perfectly good short read of a small file (e.g. a freshly
    // written LevelDB `CURRENT`, 16 bytes) into an I/O error. That made
    // Minecraft PE's `DB::Open` fail and fall back to repairing a doubled
    // `db/db` path, so a newly created world could never be entered. Looping
    // here — exactly like a real libc — issues the follow-up read that returns
    // 0, sets the EOF indicator, and lets feof() report the truth.
    let mut total_read: GuestUSize = 0;
    let mut had_error = false;
    while total_read < total_size {
        let want = total_size - total_read;
        let dst: MutVoidPtr = {
            let base: MutPtr<u8> = buffer.cast();
            (base + total_read).cast()
        };
        match posix_io::read(env, fd, dst, want) {
            -1 => {
                had_error = true;
                break;
            }
            0 => break, // EOF; posix_io::read has set the fd's EOF indicator
            n => total_read += n as GuestUSize,
        }
    }
    if had_error {
        env.libc_state
            .stdio
            .get_file_host_obj_mut(&mut env.mem, file_ptr)
            .error = true;
    }
    (total_read + already_read) / item_size
}

fn getline(
    env: &mut Environment,
    line: MutPtr<MutPtr<u8>>,
    cap: MutPtr<GuestUSize>,
    stream: MutPtr<FILE>,
) -> i32 {
    if line.is_null() || cap.is_null() || stream.is_null() {
        set_errno(env, crate::libc::errno::EINVAL);
        return -1;
    }
    let mut buf = env.mem.read(line);
    let mut capacity = env.mem.read(cap);
    let mut length = 0u32;
    loop {
        let c = fgetc(env, stream);
        if c == EOF {
            if length == 0 || ferror(env, stream) != 0 {
                return -1;
            }
            break;
        }
        if buf.is_null() || length + 1 >= capacity {
            let new_capacity = if buf.is_null() {
                128
            } else {
                capacity.saturating_mul(2).max(128)
            };
            if new_capacity > i32::MAX as u32 {
                set_errno(env, crate::libc::errno::ENOMEM);
                return -1;
            }
            buf = if buf.is_null() {
                env.mem.alloc(new_capacity).cast()
            } else {
                env.mem.realloc(buf.cast(), new_capacity).cast()
            };
            capacity = new_capacity;
            env.mem.write(line, buf);
            env.mem.write(cap, capacity);
        }
        env.mem.write(buf + length, c as u8);
        length += 1;
        if c == i32::from(b'\n') {
            break;
        }
    }
    env.mem.write(buf + length, 0u8);
    length as i32
}

fn __swbuf(env: &mut Environment, c: i32, stream: MutPtr<FILE>) -> i32 {
    fputc(env, c & 0xff, stream)
}

fn fgetc(env: &mut Environment, file_ptr: MutPtr<FILE>) -> i32 {
    let res = fgetc_inner(env, file_ptr);
    sync_stream(env, file_ptr);
    res
}
fn fgetc_inner(env: &mut Environment, file_ptr: MutPtr<FILE>) -> i32 {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    let fd = stream_fd(&env.mem, file_ptr);
    let FILEHostObject {
        ref mut pushbacks, ..
    } = env
        .libc_state
        .stdio
        .get_file_host_obj_mut(&mut env.mem, file_ptr);
    if let Some(pushback) = pushbacks.pop() {
        let new_offset = posix_io::lseek(env, fd, 1, SEEK_CUR);
        if new_offset < 0 {
            // The stream is unseekable (e.g. a pipe); the pushback character
            // cannot be consumed positionally. Return it anyway, matching
            // the observable behaviour on streams where seeking works.
            log_dbg!("fgetc: pushback seek failed on fd {:?}", fd);
        }
        return pushback.into();
    }

    let buffer = env.mem.alloc(1);

    let res = match posix_io::read(env, fd, buffer, 1) {
        -1 => {
            env.libc_state
                .stdio
                .get_file_host_obj_mut(&mut env.mem, file_ptr)
                .error = true;
            EOF
        }
        bytes_read => {
            let bytes_read: GuestUSize = bytes_read.try_into().unwrap();
            if bytes_read < 1 {
                EOF
            } else {
                let buf: MutPtr<u8> = buffer.cast();
                env.mem.read(buf) as i32
            }
        }
    };
    // Free the temporary buffer on every path; it used to leak one
    // allocation per fgetc()/getc() call.
    env.mem.free(buffer);
    res
}

fn getc(env: &mut Environment, file_ptr: MutPtr<FILE>) -> i32 {
    // `getc` is essentially identical to the `fgetc`
    fgetc(env, file_ptr)
}

fn getchar(_env: &mut Environment) -> i32 {
    // The standard input of an iOS app is /dev/null.
    EOF
}

fn ungetc(env: &mut Environment, c: i32, file_ptr: MutPtr<FILE>) -> i32 {
    let res = ungetc_inner(env, c, file_ptr);
    sync_stream(env, file_ptr);
    res
}
fn ungetc_inner(env: &mut Environment, c: i32, file_ptr: MutPtr<FILE>) -> i32 {
    // POSIX: ungetc(EOF) is a no-op returning EOF; failed seeks leave the
    // stream unchanged and return EOF rather than aborting.
    if c == EOF {
        return EOF;
    }
    let fd = stream_fd(&env.mem, file_ptr);
    if posix_io::lseek(env, fd, 0, SEEK_CUR) < 0 {
        return EOF;
    }
    // Note: successful seeking clears EOF indicator
    if posix_io::lseek(env, fd, -1, SEEK_CUR) < 0 {
        return EOF;
    }
    let FILEHostObject {
        ref mut pushbacks, ..
    } = env
        .libc_state
        .stdio
        .get_file_host_obj_mut(&mut env.mem, file_ptr);
    // C converts the int argument to unsigned char; a value outside
    // 0..=255 must not panic the host.
    pushbacks.push(c as u8);
    log_dbg!("ungetc pushbacks: {:?}", pushbacks);
    c
}

fn fgets(
    env: &mut Environment,
    str: MutPtr<u8>,
    size: GuestUSize,
    stream: MutPtr<FILE>,
) -> MutPtr<u8> {
    // C11 §7.21.7.7: fgets reads at most size - 1 characters so the
    // terminating NUL always fits inside the caller's buffer. The old
    // code could read size characters and then write the NUL one byte
    // past the end of the buffer.
    if size == 0 {
        return Ptr::null();
    }
    let mut read = 0;
    let mut tmp = str;
    while read < size - 1 && fread(env, tmp.cast(), 1, 1, stream) != 0 {
        tmp += 1;
        read += 1;
        if env.mem.read(tmp - 1) == b'\n' {
            break;
        }
    }

    if read == 0 {
        return Ptr::null();
    } else {
        env.mem.write(tmp, b'\0');
    }
    str
}

/// Read one character, encoded as UTF-8 like in every iPhone OS locale.
///
/// The bytes of an invalid sequence are consumed, and `errno` tells the error
/// and the end of the file apart.
fn getwc(env: &mut Environment, stream: MutPtr<FILE>) -> wint_t {
    let Ok(first) = u8::try_from(fgetc(env, stream)) else {
        return WEOF;
    };
    let length = match first {
        0x00..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => {
            set_errno(env, EILSEQ);
            return WEOF;
        }
    };
    let mut bytes = [first, 0, 0, 0];
    for byte in &mut bytes[1..length] {
        match u8::try_from(fgetc(env, stream)) {
            Ok(next) => *byte = next,
            Err(_) => {
                set_errno(env, EILSEQ);
                return WEOF;
            }
        }
    }
    match std::str::from_utf8(&bytes[..length]) {
        Ok(string) => string.chars().next().unwrap() as wint_t,
        Err(_) => {
            set_errno(env, EILSEQ);
            WEOF
        }
    }
}

fn fgetwc(env: &mut Environment, stream: MutPtr<FILE>) -> wint_t {
    getwc(env, stream)
}

fn ungetwc(env: &mut Environment, c: wint_t, stream: MutPtr<FILE>) -> wint_t {
    let Some(character) = u32::try_from(c).ok().and_then(char::from_u32) else {
        return WEOF;
    };
    for &byte in character.encode_utf8(&mut [0; 4]).as_bytes().iter().rev() {
        if ungetc(env, byte.into(), stream) == EOF {
            return WEOF;
        }
    }
    c
}

/// `wchar_t *fgetws(wchar_t *ws, int n, FILE *stream)`
/// <https://pubs.opengroup.org/onlinepubs/9699919799/functions/fgetws.html>
fn fgetws(
    env: &mut Environment,
    ws: MutPtr<wchar_t>,
    n: i32,
    stream: MutPtr<FILE>,
) -> MutPtr<wchar_t> {
    let mut read = 0;
    while (read as i32) < n - 1 {
        let c = getwc(env, stream);
        if c == WEOF {
            if get_errno(env) == EILSEQ || ferror(env, stream) != 0 {
                return Ptr::null();
            }
            break;
        }
        env.mem.write(ws + read, c);
        read += 1;
        if c == '\n' as wint_t {
            break;
        }
    }
    if read == 0 {
        return Ptr::null();
    }
    env.mem.write(ws + read, 0);
    ws
}

fn fputs(env: &mut Environment, str: ConstPtr<u8>, stream: MutPtr<FILE>) -> i32 {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    let str_len = strlen(env, str);
    // POSIX: fputs() returns EOF when the write fails. fwrite() returns
    // the number of items (of 1) written, so anything but 1 is a failure.
    let written = fwrite(env, str.cast(), str_len, 1, stream);
    if written == 1 {
        written.try_into().unwrap()
    } else {
        EOF
    }
}

fn fputc(env: &mut Environment, c: i32, stream: MutPtr<FILE>) -> i32 {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    // C converts the int argument to unsigned char; a value outside
    // 0..=255 must not panic the host.
    let ptr: MutPtr<u8> = env.mem.alloc_and_write(c as u8);
    let res = fwrite(env, ptr.cast_const().cast(), 1, 1, stream)
        .try_into()
        .unwrap();
    env.mem.free(ptr.cast());
    res
}

// From man page,
// `The putc() macro acts essentially identically to fputc(),
// but is a macro that expands in-line.`
fn putc(env: &mut Environment, c: i32, stream: MutPtr<FILE>) -> i32 {
    fputc(env, c, stream)
}

fn fwrite(
    env: &mut Environment,
    buffer: ConstVoidPtr,
    item_size: GuestUSize,
    n_items: GuestUSize,
    file_ptr: MutPtr<FILE>,
) -> GuestUSize {
    let res = fwrite_inner(env, buffer, item_size, n_items, file_ptr);
    sync_stream(env, file_ptr);
    res
}
fn fwrite_inner(
    env: &mut Environment,
    buffer: ConstVoidPtr,
    item_size: GuestUSize,
    n_items: GuestUSize,
    file_ptr: MutPtr<FILE>,
) -> GuestUSize {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    if item_size == 0 || buffer.is_null() {
        return 0;
    }

    let fd = stream_fd(&env.mem, file_ptr);

    let total_size = match item_size.checked_mul(n_items) {
        Some(total_size) => total_size,
        None => {
            // item_size * n_items overflows 32 bits; report an error
            // instead of wrapping (or panicking) and writing garbage.
            log!("Warning: fwrite(): item_size * n_items overflows; returning 0.",);
            set_errno(env, EOVERFLOW);
            return 0;
        }
    };

    match posix_io::write(env, fd, buffer, total_size) {
        -1 => {
            env.libc_state
                .stdio
                .get_file_host_obj_mut(&mut env.mem, file_ptr)
                .error = true;
            0
        }
        bytes_written => bytes_written as GuestUSize / item_size,
    }
}

const SEEK_SET: i32 = posix_io::SEEK_SET;
const SEEK_CUR: i32 = posix_io::SEEK_CUR;
const SEEK_END: i32 = posix_io::SEEK_END;
fn fseek(env: &mut Environment, file_ptr: MutPtr<FILE>, offset: i32, whence: i32) -> i32 {
    fseeko(env, file_ptr, offset.into(), whence)
}
fn fseeko(env: &mut Environment, file_ptr: MutPtr<FILE>, offset: off_t, whence: i32) -> i32 {
    let res = fseeko_inner(env, file_ptr, offset, whence);
    sync_stream(env, file_ptr);
    res
}
fn fseeko_inner(env: &mut Environment, file_ptr: MutPtr<FILE>, offset: off_t, whence: i32) -> i32 {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    let fd = stream_fd(&env.mem, file_ptr);

    if ![SEEK_SET, SEEK_CUR, SEEK_END].contains(&whence) {
        log!("fseeko: invalid whence {}, returning -1", whence);
        set_errno(env, EINVAL);
        return -1;
    }
    if offset == 0 && whence == SEEK_SET {
        // A music stream rewound to the start: GD restarted the track
        // (death + respawn, level retry).
        crate::audio::music_bypass::note_stdio_rewind(file_ptr.to_bits());
    }
    match posix_io::lseek(env, fd, offset, whence) {
        -1 => -1,
        _cur_pos => {
            let FILEHostObject {
                ref mut pushbacks, ..
            } = env
                .libc_state
                .stdio
                .get_file_host_obj_mut(&mut env.mem, file_ptr);
            pushbacks.clear();
            0
        }
    }
}

fn ftell(env: &mut Environment, file_ptr: MutPtr<FILE>) -> i32 {
    // 32-bit off_t saturation: report i32::MAX (with errno = EOVERFLOW
    // semantics) instead of panicking when the position exceeds 2GiB.
    ftello(env, file_ptr).try_into().unwrap_or(i32::MAX)
}
fn ftello(env: &mut Environment, file_ptr: MutPtr<FILE>) -> off_t {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    let fd = stream_fd(&env.mem, file_ptr);
    posix_io::lseek(env, fd, 0, posix_io::SEEK_CUR)
}

fn rewind(env: &mut Environment, file_ptr: MutPtr<FILE>) {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    env.libc_state
        .stdio
        .get_file_host_obj_mut(&mut env.mem, file_ptr)
        .error = false;

    // Note: this call will clean pushbacks as well
    fseek(env, file_ptr, 0, SEEK_SET);
}

fn fclose(env: &mut Environment, file_ptr: MutPtr<FILE>) -> i32 {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    if file_ptr.is_null() {
        log!("fclose(NULL) => EOF");
        return EOF;
    }

    // Closing a stream twice is an error, and must not close the descriptor
    // again: it can belong to another file by now.
    // https://github.com/apple-oss-distributions/Libc/blob/Libc-763.13/stdio/FreeBSD/fclose.c
    if stream_flags(&env.mem, file_ptr) == 0 {
        log_dbg!("fclose({:?}): the stream is not open", file_ptr);
        set_errno(env, EBADF);
        return EOF;
    }

    let fd = stream_fd(&env.mem, file_ptr);
    if matches!(fd, STDIN_FILENO | STDOUT_FILENO | STDERR_FILENO) {
        log!(
            "Warning! fclose({:?}) is called for standard descriptor {}.",
            file_ptr,
            fd
        );
    }

    crate::audio::music_bypass::unregister_music_file(file_ptr.to_bits());

    release_stream(env, file_ptr);

    let close_result = match posix_io::close(env, fd) {
        0 => 0,
        -1 => EOF,
        other => {
            // posix_io::close should only ever return 0 or -1, but be defensive.
            log!(
                "Warning: posix_io::close returned unexpected value {} from fclose(); treating as EOF.",
                other
            );
            EOF
        }
    };

    close_result
}

fn ferror(env: &mut Environment, file_ptr: MutPtr<FILE>) -> i32 {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    let error = env
        .libc_state
        .stdio
        .get_file_host_obj_mut(&mut env.mem, file_ptr)
        .error;

    if error {
        1
    } else {
        0
    }
}

fn fsetpos(env: &mut Environment, file_ptr: MutPtr<FILE>, pos: ConstPtr<fpos_t>) -> i32 {
    let res = fsetpos_inner(env, file_ptr, pos);
    sync_stream(env, file_ptr);
    res
}
fn fsetpos_inner(env: &mut Environment, file_ptr: MutPtr<FILE>, pos: ConstPtr<fpos_t>) -> i32 {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    let fd = stream_fd(&env.mem, file_ptr);

    let res = posix_io::lseek(env, fd, env.mem.read(pos), SEEK_SET);
    if res == -1 {
        -1
    } else {
        let FILEHostObject {
            ref mut pushbacks, ..
        } = env
            .libc_state
            .stdio
            .get_file_host_obj_mut(&mut env.mem, file_ptr);
        pushbacks.clear();
        0
    }
}

fn fgetpos(env: &mut Environment, file_ptr: MutPtr<FILE>, pos: MutPtr<fpos_t>) -> i32 {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    let fd = stream_fd(&env.mem, file_ptr);

    let res = posix_io::lseek(env, fd, 0, posix_io::SEEK_CUR);
    if res == -1 {
        return -1;
    }
    env.mem.write(pos, res);
    0
}

fn feof(env: &mut Environment, file_ptr: MutPtr<FILE>) -> i32 {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    let fd = stream_fd(&env.mem, file_ptr);
    posix_io::eof(env, fd)
}

fn clearerr(env: &mut Environment, file_ptr: MutPtr<FILE>) {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    env.libc_state
        .stdio
        .get_file_host_obj_mut(&mut env.mem, file_ptr)
        .error = false;

    let fd = stream_fd(&env.mem, file_ptr);
    posix_io::clearerr(env, fd);
    sync_stream(env, file_ptr);
}

fn fflush(env: &mut Environment, file_ptr: MutPtr<FILE>) -> i32 {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    let fd = stream_fd(&env.mem, file_ptr);
    posix_io::fflush(env, fd)
}

fn puts(env: &mut Environment, s: ConstPtr<u8>) -> i32 {
    let mut bytes = env.mem.cstr_at(s).to_vec();
    bytes.push(b'\n');
    if posix_io::write_bytes(env, STDOUT_FILENO, &bytes) != bytes.len() as i32 {
        return EOF;
    }
    // 0 is the nonnegative success value BSD libc (hence iPhone OS)
    // returns for puts(); the standard only requires a nonnegative value.
    0
}

fn putchar(env: &mut Environment, c: u8) -> i32 {
    if posix_io::write_bytes(env, STDOUT_FILENO, &[c]) == 1 {
        c as i32
    } else {
        EOF
    }
}

/// `int remove(const char *path);` — POSIX/Darwin `remove(3)`.
/// Calls `unlink(2)` for files and `rmdir(2)` for directories; our
/// `Fs::remove()` already chooses the right operation based on the node
/// type, so we just dispatch and translate `FsError` to errno per Apple's
/// `man 3 remove` / `man 2 unlink` / `man 2 rmdir`.
fn remove(env: &mut Environment, path: ConstPtr<u8>) -> i32 {
    set_errno(env, 0);

    if Ptr::is_null(path) {
        log!("remove(NULL) => -1, ENOENT");
        set_errno(env, ENOENT);
        return -1;
    }

    let Ok(path_str) = env.mem.cstr_at_utf8(path) else {
        log!(
            "Warning: remove({:?}) called with non-UTF-8 path; returning -1/ENOENT",
            path
        );
        set_errno(env, ENOENT);
        return -1;
    };
    let path_owned = path_str.to_owned();

    match env.fs.remove(GuestPath::new(&path_owned)) {
        Ok(()) => {
            log_dbg!("remove('{}') => 0", path_owned);
            0
        }
        Err(e) => {
            let errno = match e {
                FsError::DirectoryNotEmpty => ENOTEMPTY,
                FsError::DoesNotExist | FsError::NonexistentParentDir => ENOENT,
                FsError::InvalidParentDir => ENOTDIR,
                FsError::AccessDenied | FsError::ReadonlyParentDir => EACCES,
                FsError::AlreadyExist => EINVAL,
            };
            // Deleting a not-yet-existing save/option file is a normal
            // first-launch pattern for games (Asphalt calls remove() before
            // writing); hide it behind debug logging instead of alarming the
            // user.
            log_dbg!("remove('{}') failed: {:?}", path_owned, e);
            set_errno(env, errno);
            -1
        }
    }
}

// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/tmpnam.3.html
// tmpnam returns an unused guest path without creating a file. A null
// argument requests storage reused on the next call.
fn tmpnam(env: &mut Environment, buffer: MutPtr<u8>) -> MutPtr<u8> {
    let dst = if buffer.is_null() {
        *env.libc_state
            .stdio
            .tmpnam_buffer
            .get_or_insert_with(|| env.mem.alloc(1024).cast())
    } else {
        buffer
    };
    loop {
        let counter = &mut State::get_mut(env).next_temporary_file_id;
        *counter = counter.wrapping_add(1);
        let name = format!("/tmp/tmp.{:016x}", *counter);
        if !env.fs.exists(GuestPath::new(&name)) {
            let len = name.len() as GuestUSize;
            env.mem
                .bytes_at_mut(dst, len)
                .copy_from_slice(name.as_bytes());
            env.mem.write(dst + len, 0);
            return dst;
        }
    }
}

fn tmpfile(env: &mut Environment) -> MutPtr<FILE> {
    // Use the sandbox's writable temporary directory. Like Darwin, open
    // exclusively and unlink while the file descriptor is still live.
    // https://github.com/apple-oss-distributions/Libc/blob/main/stdio/FreeBSD/tmpfile.c
    let dir = env.fs.home_directory().join("tmp");
    loop {
        let counter = &mut State::get_mut(env).next_temporary_file_id;
        *counter = counter.wrapping_add(1);
        let path = dir.join(format!("tmp.{counter:016x}"));
        let name = env.mem.alloc_and_write_cstr(path.as_str().as_bytes());
        let flags = O_RDWR | O_CREAT | posix_io::O_EXCL;
        let fd = posix_io::open_with_mode(env, name.cast_const(), flags, 0o600);
        if fd == -1 {
            env.mem.free(name.cast());
            if super::errno::get_errno(env) == super::errno::EEXIST {
                continue;
            }
            return Ptr::null();
        }
        let result = remove(env, name.cast_const());
        env.mem.free(name.cast());
        if result != 0 {
            let error = super::errno::get_errno(env);
            posix_io::close(env, fd);
            set_errno(env, error);
            return Ptr::null();
        }
        return fdopen(env, fd, Ptr::null());
    }
}

fn setbuf(env: &mut Environment, stream: MutPtr<FILE>, _buf: ConstPtr<u8>) {
    // errno is cleared at entry; posix_io (and explicit error paths)
    // set the real errno when an operation fails.
    set_errno(env, 0);

    // assert!(buf.is_null());
    log!(
        "Warning: ignoring a setbuf() for {:?} with NULL (unbuffered)",
        stream
    );
}

fn setvbuf(
    _env: &mut Environment,
    _stream: MutVoidPtr, // FILE*
    _buf: MutVoidPtr,    // char*
    mode: i32,
    _size: GuestUSize,
) -> i32 {
    // _IONBF = 2, _IOLBF = 1, _IOFBF = 0
    log_dbg!("setvbuf(mode={}) — ignored, returning 0", mode);
    0
}

// POSIX-specific functions

fn fileno(env: &mut Environment, file_ptr: MutPtr<FILE>) -> posix_io::FileDescriptor {
    let fd = stream_fd(&env.mem, file_ptr);
    fd
}

/// `flockfile()` — acquire ownership of a FILE stream for thread-safe I/O.
///
/// Since the emulator is single-threaded, this is a no-op, but it is a proper
/// implementation: in a single-threaded context the calling thread always has
/// exclusive access to the FILE.
fn flockfile(_env: &mut Environment, _file_ptr: MutPtr<FILE>) {
    log_dbg!("flockfile({:?}) (no-op, single-threaded)", _file_ptr);
}

/// `funlockfile()` — release ownership of a FILE stream.
///
/// Counterpart to `flockfile()`. Single-threaded no-op.
fn funlockfile(_env: &mut Environment, _file_ptr: MutPtr<FILE>) {
    log_dbg!("funlockfile({:?}) (no-op, single-threaded)", _file_ptr);
}

/// `ftrylockfile()` — try to acquire ownership of a FILE stream.
///
/// Returns 0 on success. In a single-threaded emulator the lock is always
/// available, so this always succeeds.
fn ftrylockfile(_env: &mut Environment, _file_ptr: MutPtr<FILE>) -> i32 {
    log_dbg!(
        "ftrylockfile({:?}) => 0 (no-op, single-threaded)",
        _file_ptr
    );
    0 // success
}

pub const CONSTANTS: ConstantExports = &[
    (
        "___stdinp",
        HostConstant::Custom(|env| -> ConstVoidPtr {
            let ptr = env.mem.alloc_and_write(FILE::new(STDIN_FILENO, __SRD));
            // Note: Host object would be created lazily
            env.mem.alloc_and_write(ptr).cast().cast_const()
        }),
    ),
    (
        "___stdoutp",
        HostConstant::Custom(|env| -> ConstVoidPtr {
            let ptr = env.mem.alloc_and_write(FILE::new(STDOUT_FILENO, __SWR));
            // Note: Host object would be created lazily
            env.mem.alloc_and_write(ptr).cast().cast_const()
        }),
    ),
    (
        "___stderrp",
        HostConstant::Custom(|env| -> ConstVoidPtr {
            let ptr = env.mem.alloc_and_write(FILE::new(STDERR_FILENO, __SWR));
            // Note: Host object would be created lazily
            env.mem.alloc_and_write(ptr).cast().cast_const()
        }),
    ),
    // BSD/Darwin `___sF` — an array of 3 `__sFILE` structs used by older
    // binaries (armv6 era) that reference stdin/stdout/stderr via this
    // symbol rather than the individual `___stdinp` / `___stdoutp` /
    // `___stderrp` pointers. Digital Chocolate engine games (StuntCar,
    // Pyramid Bloxx, etc.) link against this symbol.
    (
        "___sF",
        HostConstant::Custom(|env| -> ConstVoidPtr {
            let base: MutPtr<FILE> = env.mem.alloc(guest_size_of::<FILE>() * 3).cast();
            env.mem.write(base, FILE::new(STDIN_FILENO, __SRD));
            env.mem.write(base + 1, FILE::new(STDOUT_FILENO, __SWR));
            env.mem.write(base + 2, FILE::new(STDERR_FILENO, __SWR));
            base.cast_const().cast()
        }),
    ),
];

pub const FUNCTIONS: FunctionExports = &[
    // Standard C functions
    export_c_func!(popen(_, _)),
    export_c_func!(fopen(_, _)),
    export_c_func_aliased!("fopen$DARWIN_EXTSN", fopen(_, _)),
    export_c_func!(fdopen(_, _)),
    export_c_func!(freopen(_, _, _)),
    export_c_func!(fread(_, _, _, _)),
    export_c_func!(fgetc(_)),
    export_c_func!(getline(_, _, _)),
    export_c_func!(__swbuf(_, _)),
    export_c_func!(getc(_)),
    export_c_func!(getchar()),
    export_c_func!(ungetc(_, _)),
    export_c_func!(fgets(_, _, _)),
    export_c_func!(getwc(_)),
    export_c_func!(fgetwc(_)),
    export_c_func!(ungetwc(_, _)),
    export_c_func!(fgetws(_, _, _)),
    export_c_func!(fputs(_, _)),
    export_c_func!(fputc(_, _)),
    export_c_func!(putc(_, _)),
    export_c_func!(fwrite(_, _, _, _)),
    export_c_func!(fseek(_, _, _)),
    export_c_func!(fseeko(_, _, _)),
    export_c_func!(ftell(_)),
    export_c_func!(ftello(_)),
    export_c_func!(rewind(_)),
    export_c_func!(fsetpos(_, _)),
    export_c_func!(fgetpos(_, _)),
    export_c_func!(feof(_)),
    export_c_func!(clearerr(_)),
    export_c_func!(fflush(_)),
    export_c_func!(fclose(_)),
    export_c_func!(ferror(_)),
    export_c_func!(puts(_)),
    export_c_func!(putchar(_)),
    export_c_func!(remove(_)),
    export_c_func!(tmpnam(_)),
    export_c_func!(tmpfile()),
    export_c_func!(setbuf(_, _)),
    export_c_func!(setvbuf(_, _, _, _)),
    // POSIX-specific functions
    export_c_func!(fileno(_)),
    export_c_func!(flockfile(_)),
    export_c_func!(funlockfile(_)),
    export_c_func!(ftrylockfile(_)),
    // BSD/Darwin internal stdio functions.
    // ___srget is the slow-path single-character read called by the getc()
    // macro when the FILE's inline buffer is empty. It's semantically
    // identical to fgetc(). Apps compiled against the iOS SDK reference
    // this symbol directly because the SDK headers expand getc() to an
    // inline that calls ___srget on buffer miss.
    // The Mach-O symbol is "___srget" (C name "__srget" with _ prefix).
    (
        "___srget",
        &(fgetc as fn(&mut crate::Environment, MutPtr<FILE>) -> i32),
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    // The offsets are part of the ABI: Apple's stdio.h macros access them.
    // https://github.com/apple-oss-distributions/Libc/blob/main/include/_stdio.h
    #[test]
    fn file_struct_has_darwin_layout() {
        assert_eq!(guest_size_of::<FILE>(), 88);
        assert_eq!(std::mem::offset_of!(FILE, _p), 0);
        assert_eq!(FILE_R_OFFSET, 4);
        assert_eq!(FILE_W_OFFSET, 8);
        assert_eq!(FILE_FLAGS_OFFSET, 12);
        assert_eq!(FILE_FD_OFFSET, 14);
        assert_eq!(std::mem::offset_of!(FILE, _lbfsize), 24);
        assert_eq!(std::mem::offset_of!(FILE, _ub_base), 48);
        assert_eq!(std::mem::offset_of!(FILE, _offset), 80);
    }

    #[test]
    fn stream_flags_follow_the_open_mode() {
        assert_eq!(FILE::flags_for_open_flags(O_RDONLY), __SRD);
        assert_eq!(
            FILE::flags_for_open_flags(O_WRONLY | O_CREAT | O_TRUNC),
            __SWR
        );
        assert_eq!(FILE::flags_for_open_flags(O_RDWR | O_CREAT), __SRW);
    }
}
