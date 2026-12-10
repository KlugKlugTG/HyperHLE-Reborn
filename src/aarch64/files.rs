/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Files, for the 64-bit runtime.
//!
//! A 64-bit app opens its own bundle's files the same way a 32-bit one does:
//! with `fopen` and friends from libSystem. None of that touches the guest's
//! memory except the data being read or written, so the whole layer is a thin
//! translation onto the host's `std::fs`.
//!
//! Guest `FILE *` values are opaque handles, never real guest addresses. An
//! app only ever stores a `FILE *` and passes it back, so a handle outside the
//! addressable window is safe and cannot be corrupted by a stray write. The
//! one special case is the standard streams: `__stdoutp` is a *data* import
//! that binds to a zero-filled cell, so a `FILE *` of 0 means "whatever the
//! app thinks stdout is", and output goes to the emulator's own stdout.

use std::cell::RefCell;
use std::io::{Read, Seek, SeekFrom, Write};

use super::host::HostCall;
use crate::libc::errno;

/// Handles are `HANDLE_BASE + index`, one per open file. The base is above
/// the guest's addressable window so a handle can never be mistaken for a
/// pointer the app can read or write.
const HANDLE_BASE: u64 = 0x7f00_0000_0000;

/// Directory handles are a second range, so a `DIR *` can never be mistaken
/// for a `FILE *`.
const DIR_HANDLE_BASE: u64 = 0x7f01_0000_0000;

/// `struct dirent` as arm64 Darwin lays it out.
const DIRENT_NAME: usize = 21;
const DIRENT_SIZE: usize = 21 + 1024;

/// `struct stat` as arm64 Darwin lays it out. Only the fields an app reads
/// before opening a file are filled in; the rest stay zero.
const STAT_SIZE: usize = 144;
const STAT_MODE: usize = 4;
const STAT_NLINK: usize = 6;
const STAT_INO: usize = 8;
const STAT_UID: usize = 16;
const STAT_GID: usize = 20;
const STAT_SIZE_OFFSET: usize = 96;
const STAT_MTIME: usize = 48;
const STAT_BLOCKS: usize = 104;
const STAT_BLKSIZE: usize = 112;

/// One open file.
struct OpenFile {
    file: std::fs::File,
    writable: bool,
    /// Set once a read has run off the end, for `feof`.
    eof: bool,
}

/// One open directory.
struct OpenDirectory {
    entries: Vec<(String, bool)>,
    next: usize,
    /// The `struct dirent` the guest reads between `readdir` calls.
    buffer: u64,
}

/// Every file and directory the guest has open.
#[derive(Default)]
struct FileTable {
    entries: Vec<Option<OpenFile>>,
    directories: Vec<Option<OpenDirectory>>,
}

impl FileTable {
    fn insert(&mut self, entry: OpenFile) -> u64 {
        if let Some(index) = self.entries.iter().position(|slot| slot.is_none()) {
            self.entries[index] = Some(entry);
            return HANDLE_BASE + index as u64;
        }
        self.entries.push(Some(entry));
        HANDLE_BASE + (self.entries.len() - 1) as u64
    }

    fn index_of(handle: u64) -> Option<usize> {
        if handle < HANDLE_BASE {
            return None;
        }
        let index = (handle - HANDLE_BASE) as usize;
        Some(index)
    }

    fn get_mut(&mut self, handle: u64) -> Option<&mut OpenFile> {
        let index = Self::index_of(handle)?;
        self.entries.get_mut(index)?.as_mut()
    }

    fn remove(&mut self, handle: u64) -> Option<OpenFile> {
        let index = Self::index_of(handle)?;
        self.entries.get_mut(index)?.take()
    }

    fn open(&mut self, path: &str, mode: &str) -> Option<u64> {
        let writable = mode.contains('w') || mode.contains('a') || mode.contains('+');
        let mut options = std::fs::OpenOptions::new();
        options.read(!mode.starts_with('w') || mode.contains('+'));
        if mode.starts_with('w') {
            options.write(true).create(true).truncate(true);
        } else if mode.starts_with('a') {
            options.append(true).create(true).write(true);
        } else if writable {
            options.write(true);
        }
        let file = options.open(path).ok()?;
        Some(self.insert(OpenFile {
            file,
            writable,
            eof: false,
        }))
    }
}

impl FileTable {
    fn insert_directory(&mut self, directory: OpenDirectory) -> u64 {
        let index = match self.directories.iter().position(|slot| slot.is_none()) {
            Some(index) => index,
            None => {
                self.directories.push(None);
                self.directories.len() - 1
            }
        };
        self.directories[index] = Some(directory);
        DIR_HANDLE_BASE + index as u64
    }

    fn directory_mut(&mut self, handle: u64) -> Option<&mut OpenDirectory> {
        if handle < DIR_HANDLE_BASE {
            return None;
        }
        let index = (handle - DIR_HANDLE_BASE) as usize;
        self.directories.get_mut(index)?.as_mut()
    }

    fn remove_directory(&mut self, handle: u64) -> Option<OpenDirectory> {
        if handle < DIR_HANDLE_BASE {
            return None;
        }
        let index = (handle - DIR_HANDLE_BASE) as usize;
        self.directories.get_mut(index)?.take()
    }
}

thread_local! {
    static FILES: RefCell<FileTable> = RefCell::new(FileTable::default());
}

/// Run `f` with the file table.
fn with_files<T>(f: impl FnOnce(&mut FileTable) -> T) -> T {
    FILES.with(|table| f(&mut table.borrow_mut()))
}

/// The `errno` value that matches a host error.
fn errno_for(error: &std::io::Error) -> i32 {
    match error.kind() {
        std::io::ErrorKind::NotFound => errno::ENOENT,
        std::io::ErrorKind::PermissionDenied => errno::EACCES,
        std::io::ErrorKind::AlreadyExists => errno::EEXIST,
        std::io::ErrorKind::InvalidInput => errno::EBADF,
        _ => errno::EIO,
    }
}

pub fn set_errno(call: &mut HostCall<'_>, value: i32) {
    super::host::set_errno(call, value);
}

/// `fopen(path, mode)`
pub fn fopen(call: &mut HostCall<'_>) -> u64 {
    let path = call.cstring(call.arg(0));
    let mode = call.cstring(call.arg(1));
    match with_files(|table| table.open(&path, &mode)) {
        Some(handle) => handle,
        None => {
            set_errno(call, errno::ENOENT);
            0
        }
    }
}

/// Write `bytes` to `stream`, which is what `fprintf` and `fputs` need.
pub fn write_stream(stream: u64, call: &mut HostCall<'_>, bytes: &[u8]) {
    if stream == 0 {
        call.print(&String::from_utf8_lossy(bytes));
        return;
    }
    let written = with_files(|table| match table.get_mut(stream) {
        Some(entry) if entry.writable => entry.file.write(bytes).unwrap_or(0),
        _ => 0,
    });
    if written == 0 {
        set_errno(call, errno::EBADF);
    }
}

/// `fclose(stream)`
pub fn fclose(call: &mut HostCall<'_>) -> u64 {
    let stream = call.arg(0);
    if stream == 0 {
        return 0;
    }
    match with_files(|table| table.remove(stream)) {
        Some(mut entry) => {
            let _ = entry.file.flush();
            0
        }
        None => {
            set_errno(call, errno::EBADF);
            u64::MAX
        }
    }
}

/// `fread(buffer, size, count, stream)`
pub fn fread(call: &mut HostCall<'_>) -> u64 {
    let buffer = call.arg(0);
    let size = call.arg(1).min(u32::MAX as u64) as usize;
    let count = call.arg(2).min(u32::MAX as u64) as usize;
    let stream = call.arg(3);
    let total = size.saturating_mul(count);
    if total == 0 {
        return 0;
    }
    let mut bytes = vec![0u8; total];
    let read = with_files(|table| match table.get_mut(stream) {
        Some(entry) => match entry.file.read(&mut bytes) {
            Ok(read) => {
                entry.eof = read < total;
                read
            }
            Err(_) => 0,
        },
        None => 0,
    });
    if read > 0 {
        call.write_bytes(buffer, &bytes[..read]);
    }
    if size == 0 {
        0
    } else {
        (read / size) as u64
    }
}

/// `fwrite(buffer, size, count, stream)`
pub fn fwrite(call: &mut HostCall<'_>) -> u64 {
    let buffer = call.arg(0);
    let size = call.arg(1).min(u32::MAX as u64) as usize;
    let count = call.arg(2).min(u32::MAX as u64) as usize;
    let stream = call.arg(3);
    let total = size.saturating_mul(count);
    if total == 0 {
        return 0;
    }
    let bytes = call.read_bytes(buffer, total);
    if stream == 0 {
        call.print(&String::from_utf8_lossy(&bytes));
        return count as u64;
    }
    let written = with_files(|table| match table.get_mut(stream) {
        Some(entry) if entry.writable => entry.file.write(&bytes).unwrap_or(0),
        _ => 0,
    });
    if written == 0 {
        set_errno(call, errno::EBADF);
        return 0;
    }
    if size == 0 {
        0
    } else {
        (written / size) as u64
    }
}

/// `fseek(stream, offset, whence)`
pub fn fseek(call: &mut HostCall<'_>) -> u64 {
    let stream = call.arg(0);
    let offset = call.arg(1) as i64;
    let whence = call.arg(2);
    let target = match whence {
        0 => {
            if offset < 0 {
                set_errno(call, errno::EBADF);
                return u64::MAX;
            }
            SeekFrom::Start(offset as u64)
        }
        1 => SeekFrom::Current(offset),
        2 => SeekFrom::End(offset),
        _ => {
            set_errno(call, errno::EBADF);
            return u64::MAX;
        }
    };
    let moved = with_files(|table| match table.get_mut(stream) {
        Some(entry) => match entry.file.seek(target) {
            Ok(_) => {
                entry.eof = false;
                0
            }
            Err(_) => u64::MAX,
        },
        None => u64::MAX,
    });
    if moved != 0 {
        set_errno(call, errno::EBADF);
    }
    moved
}

/// `ftell(stream)`
pub fn ftell(call: &mut HostCall<'_>) -> u64 {
    let stream = call.arg(0);
    let position = with_files(|table| match table.get_mut(stream) {
        Some(entry) => entry.file.stream_position().ok(),
        None => None,
    });
    match position {
        Some(position) => position,
        None => {
            set_errno(call, errno::EBADF);
            u64::MAX
        }
    }
}

/// `fgets(buffer, size, stream)`
pub fn fgets(call: &mut HostCall<'_>) -> u64 {
    let buffer = call.arg(0);
    let size = call.arg(1).min(1 << 20) as usize;
    let stream = call.arg(2);
    if size == 0 {
        return 0;
    }
    let mut line = Vec::new();
    let read_any = with_files(|table| match table.get_mut(stream) {
        Some(entry) => {
            let mut byte = [0u8; 1];
            while line.len() + 1 < size {
                match entry.file.read(&mut byte) {
                    Ok(0) => {
                        entry.eof = true;
                        break;
                    }
                    Ok(_) => {
                        line.push(byte[0]);
                        if byte[0] == b'\n' {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            !line.is_empty()
        }
        None => false,
    });
    if !read_any {
        return 0;
    }
    line.push(0);
    call.write_bytes(buffer, &line);
    buffer
}

/// `fgetc(stream)` and `getc(stream)`
pub fn fgetc(call: &mut HostCall<'_>) -> u64 {
    let stream = call.arg(0);
    let mut byte = [0u8; 1];
    let read = with_files(|table| match table.get_mut(stream) {
        Some(entry) => match entry.file.read(&mut byte) {
            Ok(1) => 1,
            Ok(_) => {
                entry.eof = true;
                0
            }
            Err(_) => 0,
        },
        None => 0,
    });
    if read == 1 {
        byte[0] as u64
    } else {
        u64::MAX
    }
}

/// `fputc(character, stream)`
pub fn fputc(call: &mut HostCall<'_>) -> u64 {
    let character = call.arg(0) as u8;
    let stream = call.arg(1);
    if stream == 0 {
        call.print(&(character as char).to_string());
        return character as u64;
    }
    let written = with_files(|table| match table.get_mut(stream) {
        Some(entry) if entry.writable => entry.file.write(&[character]).unwrap_or(0),
        _ => 0,
    });
    if written == 1 {
        character as u64
    } else {
        u64::MAX
    }
}

/// `fflush(stream)`
pub fn fflush(call: &mut HostCall<'_>) -> u64 {
    let stream = call.arg(0);
    let flushed = with_files(|table| match table.get_mut(stream) {
        Some(entry) => entry.file.flush().is_ok(),
        None => true,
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
    with_files(|table| match table.get_mut(stream) {
        Some(entry) => entry.eof as u64,
        None => 1,
    })
}

/// `ferror(stream)`
///
/// Read and write errors are reported through the return value here, so this
/// is always "no error"; an app that checks it gets a clear answer instead of
/// an unbound import.
pub fn ferror(_call: &mut HostCall<'_>) -> u64 {
    0
}

/// `remove(path)` and `unlink(path)`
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
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            set_errno(call, errno::EEXIST);
            u64::MAX
        }
        Err(error) => {
            set_errno(call, errno_for(&error));
            u64::MAX
        }
    }
}

/// `access(path, mode)`
pub fn access(call: &mut HostCall<'_>) -> u64 {
    let path = call.cstring(call.arg(0));
    let mode = call.arg(1);
    let metadata = match std::fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) => {
            set_errno(call, errno_for(&error));
            return u64::MAX;
        }
    };
    let writable = mode & 2 != 0;
    if writable && metadata.permissions().readonly() {
        set_errno(call, errno::EACCES);
        return u64::MAX;
    }
    if mode & 1 != 0 && metadata.is_dir() {
        set_errno(call, errno::EACCES);
        return u64::MAX;
    }
    0
}

/// `stat(path, buffer)`
///
/// Only the fields an app reads before deciding how to open a file are
/// filled in. The layout is the arm64 Darwin one, which is not the same as
/// Linux's: `st_dev` is four bytes and the timestamps come before the size.
pub fn stat(call: &mut HostCall<'_>) -> u64 {
    let path = call.cstring(call.arg(0));
    let buffer = call.arg(1);
    let metadata = match std::fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) => {
            set_errno(call, errno_for(&error));
            return u64::MAX;
        }
    };
    let mut bytes = vec![0u8; STAT_SIZE];
    let mode: u16 = if metadata.is_dir() {
        0o40_755
    } else {
        0o100_644
    };
    bytes[STAT_MODE..STAT_MODE + 2].copy_from_slice(&mode.to_le_bytes());
    bytes[STAT_NLINK..STAT_NLINK + 2].copy_from_slice(&1u16.to_le_bytes());
    bytes[STAT_INO..STAT_INO + 8].copy_from_slice(&1u64.to_le_bytes());
    bytes[STAT_UID..STAT_UID + 4].copy_from_slice(&501u32.to_le_bytes());
    bytes[STAT_GID..STAT_GID + 4].copy_from_slice(&501u32.to_le_bytes());
    let size = metadata.len();
    bytes[STAT_SIZE_OFFSET..STAT_SIZE_OFFSET + 8].copy_from_slice(&size.to_le_bytes());
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    bytes[STAT_MTIME..STAT_MTIME + 8].copy_from_slice(&mtime.to_le_bytes());
    bytes[STAT_MTIME + 8..STAT_MTIME + 12].copy_from_slice(&0i32.to_le_bytes());
    let blocks = size.div_ceil(512);
    bytes[STAT_BLOCKS..STAT_BLOCKS + 8].copy_from_slice(&blocks.to_le_bytes());
    bytes[STAT_BLKSIZE..STAT_BLKSIZE + 4].copy_from_slice(&4096u32.to_le_bytes());
    if !call.write_bytes(buffer, &bytes) {
        return u64::MAX;
    }
    0
}

/// `getcwd(buffer, size)`
pub fn getcwd(call: &mut HostCall<'_>) -> u64 {
    let buffer = call.arg(0);
    let size = call.arg(1).min(1 << 16) as usize;
    let current = std::env::var("PWD")
        .ok()
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| "/".to_owned());
    if size != 0 && current.len() + 1 > size {
        set_errno(call, errno::EIO);
        return 0;
    }
    let mut bytes = current.into_bytes();
    bytes.push(0);
    if !call.write_bytes(buffer, &bytes) {
        return 0;
    }
    buffer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_is_never_a_guest_address() {
        assert!(HANDLE_BASE > crate::aarch64::cpu::ADDRESS_SPACE_END);
    }

    #[test]
    fn missing_files_report_enoent() {
        assert!(std::fs::metadata("/this/path/has/never/existed").is_err());
        assert_eq!(
            errno_for(&std::io::Error::from(std::io::ErrorKind::NotFound)),
            errno::ENOENT
        );
    }
}

/// `close(fd)`, for the sockets and pipes that share the descriptor space.
///
/// The runtime has no descriptor table of its own yet: files are `FILE *`
/// handles, and everything else that would be a descriptor is refused at the
/// call that creates it. Closing an unknown descriptor therefore succeeds,
/// which is what a caller that opened nothing expects.
pub fn close(_call: &mut HostCall<'_>) -> u64 {
    0
}

/// `fcntl(fd, command, argument)`.
///
/// `F_GETFL`/`F_SETFL` are the two an app uses on a file it opened itself, and
/// `F_GETFD`/`F_SETFD` on a descriptor it inherited. Reporting "no flags" is
/// the honest answer for all four, because nothing here sets any.
pub fn fcntl(_call: &mut HostCall<'_>) -> u64 {
    0
}

/// `opendir(path)`
pub fn opendir(call: &mut HostCall<'_>) -> u64 {
    let path = call.cstring(call.arg(0));
    let entries = match std::fs::read_dir(&path) {
        Ok(entries) => entries,
        Err(error) => {
            set_errno(call, errno_for(&error));
            return 0;
        }
    };
    let mut collected = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_directory = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
        collected.push((name, is_directory));
    }
    // `readdir` hands out `.` and `..` first on a device, so a directory walk
    // that skips them keeps the same shape as the one it replaces.
    collected.sort();
    let buffer = super::host::malloc(call, DIRENT_SIZE as u64);
    let handle = with_files(|table| {
        table.insert_directory(OpenDirectory {
            entries: collected,
            next: 0,
            buffer,
        })
    });
    handle
}

/// `readdir(directory)`
pub fn readdir(call: &mut HostCall<'_>) -> u64 {
    let handle = call.arg(0);
    let next = with_files(|table| {
        let directory = table.directory_mut(handle)?;
        let entry = directory.entries.get(directory.next)?.clone();
        directory.next += 1;
        Some((entry, directory.buffer))
    });
    let Some(((name, is_directory), buffer)) = next else {
        return 0;
    };
    let mut record = vec![0u8; DIRENT_SIZE];
    let name_bytes = name.as_bytes();
    let length = name_bytes.len().min(1023);
    record[18..20].copy_from_slice(&(length as u16).to_ne_bytes());
    record[20] = if is_directory { 4 } else { 8 };
    record[DIRENT_NAME..DIRENT_NAME + length].copy_from_slice(&name_bytes[..length]);
    call.write_bytes(buffer, &record);
    buffer
}

/// `closedir(directory)`
pub fn closedir(call: &mut HostCall<'_>) -> u64 {
    let handle = call.arg(0);
    with_files(|table| table.remove_directory(handle));
    0
}
