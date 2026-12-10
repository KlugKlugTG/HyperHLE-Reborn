/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! `FILE *` and the file-descriptor calls, for a 64-bit guest.
//!
//! A guest `FILE *` is an opaque handle, not a guest address: nothing in the
//! app dereferences it, it only passes it back to these functions. Handing out
//! handles keeps the host's own buffers and positions out of the guest's
//! address space, where a stray write could corrupt them.
//!
//! The handles are small integers above [HANDLE_BASE] so that they can never
//! be confused with a real pointer (and a null handle is still null, which is
//! how `fopen` reports failure).

use super::host::HostCall;
use std::cell::RefCell;
use std::io::{Read, Seek, SeekFrom, Write};

/// The first handle handed out. Anything below this is not a file.
pub const HANDLE_BASE: u64 = 0x0000_4000_0000_0000;

/// One open guest file.
struct OpenFile {
    file: std::fs::File,
    /// Set by `fopen` from its mode string.
    readable: bool,
    writable: bool,
    /// Where the handle lives in the guest's namespace, for `freopen`-style
    /// reuse and for diagnostics.
    path: String,
}

/// Every file the guest has open, in handle order.
#[derive(Default)]
struct FileTable {
    entries: Vec<Option<OpenFile>>,
}

impl FileTable {
    fn open(&mut self, path: &str, mode: &str) -> Option<u64> {
        let readable = mode.starts_with('r') || mode.contains('+');
        let writable = mode.starts_with('w') || mode.starts_with('a') || mode.contains('+');
        let mut options = std::fs::OpenOptions::new();
        options.read(readable).write(writable);
        if mode.starts_with('w') {
            options.create(true).truncate(true);
        } else if mode.starts_with('a') {
            options.create(true).append(true);
        }
        let file = options.open(path).ok()?;
        let entry = OpenFile {
            file,
            readable,
            writable,
            path: path.to_owned(),
        };
        // Reuse a closed slot so a long-running app does not grow the table
        // without bound.
        if let Some(index) = self.entries.iter().position(Option::is_none) {
            self.entries[index] = Some(entry);
            Some(HANDLE_BASE + index as u64)
        } else {
            self.entries.push(Some(entry));
            Some(HANDLE_BASE + (self.entries.len() - 1) as u64)
        }
    }

    fn get(&mut self, handle: u64) -> Option<&mut OpenFile> {
        if handle < HANDLE_BASE {
            return None;
        }
        let index = (handle - HANDLE_BASE) as usize;
        self.entries.get_mut(index).and_then(Option::as_mut)
    }

    fn close(&mut self, handle: u64) -> bool {
        if handle < HANDLE_BASE {
            return false;
        }
        let index = (handle - HANDLE_BASE) as usize;
        match self.entries.get_mut(index) {
            Some(slot @ Some(_)) => {
                *slot = None;
                true
            }
            _ => false,
        }
    }
}

thread_local! {
    static FILES: RefCell<FileTable> = RefCell::new(FileTable::default());
}

fn with_files<T>(f: impl FnOnce(&mut FileTable) -> T) -> T {
    FILES.with(|table| f(&mut table.borrow_mut()))
}

/// Write to the stream a guest handed us, treating zero as standard output.
///
/// `__stdoutp` binds to a cell that holds zero unless the runtime fills it in,
/// and a `printf` that silently did nothing because of that would be very hard
/// to diagnose, so an unknown stream means "the console".
pub fn write_stream(stream: u64, call: &mut HostCall<'_>, bytes: &[u8]) {
    if stream == 0 || stream == 1 {
        call.out.extend_from_slice(bytes);
        return;
    }
    let written = with_files(|table| match table.get(stream) {
        Some(entry) if entry.writable => entry.file.write_all(bytes).is_ok(),
        _ => false,
    });
    if !written && stream == 2 {
        call.out.extend_from_slice(bytes);
    }
}

fn set_errno(call: &mut HostCall<'_>, value: i32) {
    super::host::set_errno(call, value);
}

/// `fopen(path, mode)`
pub fn fopen(call: &mut HostCall<'_>) -> u64 {
    let path = call.cstring(call.arg(0));
    let mode = call.cstring(call.arg(1));
    match with_files(|table| table.open(&path, &mode)) {
        Some(handle) => handle,
        None => {
            set_errno(call, crate::libc::errno::ENOENT);
            0
        }
    }
}

/// `fclose(stream)`
pub fn fclose(call: &mut HostCall<'_>) -> u64 {
    let stream = call.arg(0);
    if stream == 0 {
        return u64::MAX;
    }
    let closed = with_files(|table| table.close(stream));
    if closed {
        0
    } else {
        set_errno(call, crate::libc::errno::EBADF);
        u64::MAX
    }
}

/// `fread(buffer, size, count, stream)`
pub fn fread(call: &mut HostCall<'_>) -> u64 {
    let buffer = call.arg(0);
    let size = call.arg(1) as usize;
    let count = call.arg(2) as usize;
    let stream = call.arg(3);
    let wanted = size.saturating_mul(count);
    if wanted == 0 || buffer == 0 {
        return 0;
    }
    let mut bytes = vec![0u8; wanted];
    let read = with_files(|table| match table.get(stream) {
        Some(entry) if entry.readable => entry.file.read(&mut bytes).unwrap_or(0),
        _ => 0,
    });
    if read == 0 {
        return 0;
    }
    call.write_bytes(buffer, &bytes[..read]);
    (read / size.max(1)) as u64
}

/// `fwrite(buffer, size, count, stream)`
pub fn fwrite(call: &mut HostCall<'_>) -> u64 {
    let buffer = call.arg(0);
    let size = call.arg(1) as usize;
    let count = call.arg(2) as usize;
    let stream = call.arg(3);
    let wanted = size.saturating_mul(count);
    if wanted == 0 {
        return 0;
    }
    let bytes = call.read_bytes(buffer, wanted);
    write_stream(stream, call, &bytes);
    count as u64
}

/// `fgets(buffer, size, stream)`
pub fn fgets(call: &mut HostCall<'_>) -> u64 {
    let buffer = call.arg(0);
    let size = call.arg(1) as usize;
    let stream = call.arg(2);
    if size == 0 || buffer == 0 {
        return 0;
    }
    let mut line = Vec::new();
    with_files(|table| {
        if let Some(entry) = table.get(stream) {
            let mut byte = [0u8; 1];
            while line.len() + 1 < size {
                match entry.file.read(&mut byte) {
                    Ok(1) => {
                        line.push(byte[0]);
                        if byte[0] == b'\n' {
                            break;
                        }
                    }
                    _ => break,
                }
            }
        }
    });
    if line.is_empty() {
        return 0;
    }
    line.push(0);
    call.write_bytes(buffer, &line);
    buffer
}

/// `fgetc(stream)`
pub fn fgetc(call: &mut HostCall<'_>) -> u64 {
    let stream = call.arg(0);
    let mut byte = [0u8; 1];
    let read = with_files(|table| match table.get(stream) {
        Some(entry) => entry.file.read(&mut byte).unwrap_or(0),
        None => 0,
    });
    if read == 0 {
        u64::MAX
    } else {
        byte[0] as u64
    }
}

/// `fputc(character, stream)`
pub fn fputc(call: &mut HostCall<'_>) -> u64 {
    let byte = call.arg(0) as u8;
    let stream = call.arg(1);
    write_stream(stream, call, &[byte]);
    byte as u64
}

/// `fseek(stream, offset, whence)`
pub fn fseek(call: &mut HostCall<'_>) -> u64 {
    let stream = call.arg(0);
    let offset = call.arg(1) as i64;
    let whence = call.arg(2);
    let position = match whence {
        0 => Some(SeekFrom::Start(offset.max(0) as u64)),
        1 => Some(SeekFrom::Current(offset)),
        2 => Some(SeekFrom::End(offset)),
        _ => None,
    };
    let Some(position) = position else {
        return u64::MAX;
    };
    let moved = with_files(|table| match table.get(stream) {
        Some(entry) => entry.file.seek(position).is_ok(),
        None => false,
    });
    if moved {
        0
    } else {
        set_errno(call, crate::libc::errno::EBADF);
        u64::MAX
    }
}

/// `ftell(stream)`
pub fn ftell(call: &mut HostCall<'_>) -> u64 {
    let stream = call.arg(0);
    let position = with_files(|table| match table.get(stream) {
        Some(entry) => entry.file.stream_position().ok(),
        None => None,
    });
    match position {
        Some(position) => position,
        None => {
            set_errno(call, crate::libc::errno::EBADF);
            u64::MAX
        }
    }
}

/// `fflush(stream)`
pub fn fflush(call: &mut HostCall<'_>) -> u64 {
    let stream = call.arg(0);
    let flushed = with_files(|table| match table.get(stream) {
        Some(entry) => entry.file.flush().is_ok(),
        None => stream == 0,
    });
    if flushed {
        0
    } else {
        u64::MAX
    }
}

/// `feof(stream)`, which is true once a read has run off the end.
pub fn feof(call: &mut HostCall<'_>) -> u64 {
    let stream = call.arg(0);
    let at_end = with_files(|table| match table.get(stream) {
        Some(entry) => {
            let position = entry.file.stream_position().unwrap_or(0);
            let length = entry.file.metadata().map(|meta| meta.len()).unwrap_or(0);
            position >= length
        }
        None => true,
    });
    at_end as u64
}

/// `remove(path)`
pub fn remove(call: &mut HostCall<'_>) -> u64 {
    let path = call.cstring(call.arg(0));
    match std::fs::remove_file(&path) {
        Ok(()) => 0,
        Err(error) => {
            set_errno(call, errno_for(&error));
            u64::MAX
        }
    }
}

/// `rename(from, to)`
pub fn rename(call: &mut HostCall<'_>) -> u64 {
    let from = call.cstring(call.arg(0));
    let to = call.cstring(call.arg(1));
    match std::fs::rename(&from, &to) {
        Ok(()) => 0,
        Err(error) => {
            set_errno(call, errno_for(&error));
            u64::MAX
        }
    }
}

/// `mkdir(path, mode)`
pub fn mkdir(call: &mut HostCall<'_>) -> u64 {
    let path = call.cstring(call.arg(0));
    match std::fs::create_dir(&path) {
        Ok(()) => 0,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => 0,
        Err(error) => {
            set_errno(call, errno_for(&error));
            u64::MAX
        }
    }
}

/// `access(path, mode)`
pub fn access(call: &mut HostCall<'_>) -> u64 {
    let path = call.cstring(call.arg(0));
    if std::path::Path::new(&path).exists() {
        0
    } else {
        set_errno(call, crate::libc::errno::ENOENT);
        u64::MAX
    }
}

/// `stat(path, buffer)`
///
/// The guest expects a `struct stat`, which differs between the guest's SDK
/// and the host, so only the fields an app reads in practice are filled in and
/// the rest is left zeroed.
pub fn stat(call: &mut HostCall<'_>) -> u64 {
    let path = call.cstring(call.arg(0));
    let buffer = call.arg(1);
    let Ok(metadata) = std::fs::metadata(&path) else {
        set_errno(call, crate::libc::errno::ENOENT);
        return u64::MAX;
    };
    let mut raw = [0u8; 144];
    let size = metadata.len();
    raw[0..8].copy_from_slice(&0u64.to_le_bytes());
    raw[8..16].copy_from_slice(&0u64.to_le_bytes());
    raw[16..24].copy_from_slice(&0u64.to_le_bytes());
    // `st_size` sits at offset 96 in the 64-bit Darwin `struct stat`.
    raw[96..104].copy_from_slice(&size.to_le_bytes());
    let mode = if metadata.is_dir() { 0o040755u32 } else { 0o100644u32 };
    // `st_mode` is the 16-bit field at offset 4 in the same structure.
    raw[4..8].copy_from_slice(&mode.to_le_bytes());
    call.write_bytes(buffer, &raw);
    0
}

/// `getcwd(buffer, size)`
pub fn getcwd(call: &mut HostCall<'_>) -> u64 {
    let buffer = call.arg(0);
    let size = call.arg(1) as usize;
    let Ok(cwd) = std::env::current_dir() else {
        return 0;
    };
    let text = cwd.to_string_lossy().to_string();
    if buffer == 0 || size == 0 {
        return 0;
    }
    copy_out(call, buffer, size, &text);
    buffer
}

fn copy_out(call: &mut HostCall<'_>, buffer: u64, size: usize, text: &str) {
    let mut bytes = text.as_bytes().to_vec();
    bytes.truncate(size.saturating_sub(1));
    bytes.push(0);
    call.write_bytes(buffer, &bytes);
}

/// The closest BSD errno for a host error.
fn errno_for(error: &std::io::Error) -> i32 {
    use crate::libc::errno;
    match error.kind() {
        std::io::ErrorKind::NotFound => errno::ENOENT,
        std::io::ErrorKind::PermissionDenied => errno::EACCES,
        std::io::ErrorKind::AlreadyExists => errno::EEXIST,
        _ => errno::EIO,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_round_trips() {
        let directory = std::env::temp_dir().join("hyperhle-aarch64-files");
        let _ = std::fs::create_dir_all(&directory);
        let path = directory.join("round-trip.txt");
        let handle = with_files(|table| table.open(path.to_str().unwrap(), "w"));
        assert!(handle.is_some());
        let handle = handle.unwrap();
        assert!(with_files(|table| table.get(handle).is_some()));
        assert!(with_files(|table| table.close(handle)));
        assert!(with_files(|table| table.get(handle).is_none()));
    }

    #[test]
    fn handles_are_never_small_pointers() {
        assert!(HANDLE_BASE > u32::MAX as u64);
    }
}
