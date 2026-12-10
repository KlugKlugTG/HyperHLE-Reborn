/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The BSD socket calls, forwarded to the host.
//!
//! iPhone OS's networking is plain BSD sockets, so the fastest correct
//! implementation is to let the host do the work: a guest `socket()` opens a
//! real host socket, and `send`/`recv` move bytes across it. The only part that
//! is not a straight pass-through is addressing: the guest's `sockaddr` and
//! `hostent` structures are built in guest memory, so they are marshalled here.
//!
//! File descriptors are the one collision. `files.rs` hands out pseudo-handles
//! in a high range, so a real host descriptor cannot be returned unchanged:
//! the guest would see an `int` that `open`/`fopen` never produced and that
//! `close` would not recognise. Sockets are therefore offset by
//! [`SOCKET_BASE`], and [`host_descriptor`] turns a guest value back into the
//! descriptor the host knows.

use std::mem::size_of;
use std::net::ToSocketAddrs;
use std::sync::{Mutex, OnceLock};

use libc::{c_void, sockaddr, socklen_t};

use super::host::{set_errno, HostCall, HostFn};
use super::memory::GuestMem;
use crate::libc::errno;

/// Where socket descriptors start.
///
/// Well above the file handles `files.rs` allocates, and far below the address
/// space's user range, so a value in this band is unambiguously a socket.
pub const SOCKET_BASE: u64 = 0x7f01_0000_0000;

/// The host descriptor behind a guest socket value.
pub fn host_descriptor(value: u64) -> Option<i32> {
    if value < SOCKET_BASE {
        return None;
    }
    let offset = value - SOCKET_BASE;
    (offset <= i32::MAX as u64).then_some(offset as i32)
}

/// The guest value for a host socket descriptor.
fn guest_descriptor(host: i32) -> u64 {
    if host < 0 {
        return host as u64;
    }
    SOCKET_BASE + host as u64
}

/// Report a failed call the way BSD does: `-1` for the descriptor-shaped
/// calls, and the host's `errno` in the guest's `errno`.
fn failed(call: &mut HostCall<'_>, value: i32) -> u64 {
    set_errno(call, value);
    u64::MAX
}

/// The host's `errno`, for the calls that just failed.
fn last_errno() -> i32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(errno::EIO)
}

/// `socket(domain, type, protocol)`
pub fn socket(call: &mut HostCall<'_>) -> u64 {
    let domain = call.arg_i32(0);
    let kind = call.arg_i32(1);
    let protocol = call.arg_i32(2);
    let host = unsafe { libc::socket(domain, kind, protocol) };
    if host < 0 {
        return failed(call, last_errno());
    }
    guest_descriptor(host)
}

/// The host descriptor behind the first argument, or `-1` after setting
/// `EBADF`.
fn descriptor(call: &mut HostCall<'_>) -> Result<i32, u64> {
    let value = call.arg(0);
    match host_descriptor(value)
        .or_else(|| (value as i64 >= 0 && value < 1024).then_some(value as i32))
    {
        Some(host) => Ok(host),
        None => Err(failed(call, errno::EBADF)),
    }
}

/// `bind(fd, addr, length)`
pub fn bind(call: &mut HostCall<'_>) -> u64 {
    let host = match descriptor(call) {
        Ok(host) => host,
        Err(value) => return value,
    };
    let (address, length) = read_sockaddr(call, 1);
    let Some((address, length)) = address.zip(length) else {
        return failed(call, errno::EFAULT);
    };
    // Ports below 1024 need privilege the guest does not have, and the host
    // would refuse them for the wrong reason.
    let result = unsafe { libc::bind(host, &address as *const _ as *const sockaddr, length) };
    if result < 0 {
        return failed(call, last_errno());
    }
    0
}

/// `connect(fd, addr, length)`
pub fn connect(call: &mut HostCall<'_>) -> u64 {
    let host = match descriptor(call) {
        Ok(host) => host,
        Err(value) => return value,
    };
    let (address, length) = read_sockaddr(call, 1);
    let Some((address, length)) = address.zip(length) else {
        return failed(call, errno::EFAULT);
    };
    let result = unsafe { libc::connect(host, &address as *const _ as *const sockaddr, length) };
    if result < 0 {
        return failed(call, last_errno());
    }
    0
}

/// `listen(fd, backlog)`
pub fn listen(call: &mut HostCall<'_>) -> u64 {
    let host = match descriptor(call) {
        Ok(host) => host,
        Err(value) => return value,
    };
    let result = unsafe { libc::listen(host, call.arg_i32(1)) };
    if result < 0 {
        return failed(call, last_errno());
    }
    0
}

/// `accept(fd, addr, length)`
pub fn accept(call: &mut HostCall<'_>) -> u64 {
    let host = match descriptor(call) {
        Ok(host) => host,
        Err(value) => return value,
    };
    let address_pointer = call.arg(1);
    let length_pointer = call.arg(2);
    let mut address: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    let mut length = size_of::<libc::sockaddr_storage>() as socklen_t;
    let accepted =
        unsafe { libc::accept(host, &mut address as *mut _ as *mut sockaddr, &mut length) };
    if accepted < 0 {
        return failed(call, last_errno());
    }
    write_sockaddr(call, address_pointer, length_pointer, &address, length);
    guest_descriptor(accepted)
}

/// `send(fd, buffer, length, flags)`
pub fn send(call: &mut HostCall<'_>) -> u64 {
    transfer(call, Transfer::Send { to: None })
}

/// `recv(fd, buffer, length, flags)`
pub fn recv(call: &mut HostCall<'_>) -> u64 {
    transfer(call, Transfer::Receive { from: None })
}

/// `sendto(fd, buffer, length, flags, addr, addrlen)`
pub fn sendto(call: &mut HostCall<'_>) -> u64 {
    let (address, length) = read_sockaddr(call, 4);
    match address.zip(length) {
        Some((address, length)) => transfer(
            call,
            Transfer::Send {
                to: Some((address, length)),
            },
        ),
        None => failed(call, errno::EFAULT),
    }
}

/// `recvfrom(fd, buffer, length, flags, addr, addrlen)`
pub fn recvfrom(call: &mut HostCall<'_>) -> u64 {
    let address_pointer = call.arg(4);
    let length_pointer = call.arg(5);
    let received = transfer_into(
        call,
        Transfer::Receive { from: None },
        address_pointer,
        length_pointer,
    );
    received
}

/// What a transfer is doing, so `send`/`recv`/`sendto`/`recvfrom` share one
/// implementation.
enum Transfer {
    Send {
        to: Option<(libc::sockaddr_storage, socklen_t)>,
    },
    Receive {
        from: Option<(libc::sockaddr_storage, socklen_t)>,
    },
}

/// Move bytes between the guest buffer and the host socket.
fn transfer(call: &mut HostCall<'_>, direction: Transfer) -> u64 {
    transfer_into(call, direction, 0, 0)
}

/// The same, writing the peer address for `recvfrom`.
fn transfer_into(
    call: &mut HostCall<'_>,
    direction: Transfer,
    address_pointer: u64,
    length_pointer: u64,
) -> u64 {
    let host = match descriptor(call) {
        Ok(host) => host,
        Err(value) => return value,
    };
    let buffer = call.arg(1);
    let length = call.arg(2) as usize;
    let flags = call.arg_i32(3);
    match direction {
        Transfer::Send { to } => {
            let bytes = call.read_bytes(buffer, length);
            let sent = unsafe {
                match to {
                    Some((address, address_length)) => libc::sendto(
                        host,
                        bytes.as_ptr() as *const c_void,
                        bytes.len(),
                        flags,
                        &address as *const _ as *const sockaddr,
                        address_length,
                    ),
                    None => libc::send(host, bytes.as_ptr() as *const c_void, bytes.len(), flags),
                }
            };
            if sent < 0 {
                return failed(call, last_errno());
            }
            sent as u64
        }
        Transfer::Receive { from } => {
            let capacity = length.min(u32::MAX as usize);
            let mut bytes = vec![0u8; capacity];
            let mut address: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
            let mut address_length = size_of::<libc::sockaddr_storage>() as socklen_t;
            let received = unsafe {
                match from {
                    Some((mut address, mut address_length)) => libc::recvfrom(
                        host,
                        bytes.as_mut_ptr() as *mut c_void,
                        bytes.len(),
                        flags,
                        &mut address as *mut _ as *mut sockaddr,
                        &mut address_length,
                    ),
                    None if address_pointer != 0 => libc::recvfrom(
                        host,
                        bytes.as_mut_ptr() as *mut c_void,
                        bytes.len(),
                        flags,
                        &mut address as *mut _ as *mut sockaddr,
                        &mut address_length,
                    ),
                    None => libc::recv(host, bytes.as_mut_ptr() as *mut c_void, bytes.len(), flags),
                }
            };
            if received < 0 {
                return failed(call, last_errno());
            }
            let received = received as usize;
            call.write_bytes(buffer, &bytes[..received]);
            if address_pointer != 0 {
                write_sockaddr(
                    call,
                    address_pointer,
                    length_pointer,
                    &address,
                    address_length,
                );
            }
            received as u64
        }
    }
}

/// Read a guest `sockaddr` into a host structure.
fn read_sockaddr(
    call: &mut HostCall<'_>,
    index: usize,
) -> (Option<libc::sockaddr_storage>, Option<socklen_t>) {
    let pointer = call.arg(index);
    let length = call.arg(index + 1);
    if pointer == 0 || length == 0 {
        return (None, None);
    }
    let length = length.min(size_of::<libc::sockaddr_storage>() as u64) as socklen_t;
    let bytes = call.read_bytes(pointer, length as usize);
    if bytes.len() < size_of::<libc::sa_family_t>() {
        return (None, None);
    }
    let mut address: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    unsafe {
        std::ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            &mut address as *mut _ as *mut u8,
            bytes.len(),
        )
    }
    (Some(address), Some(length))
}

/// Write a host `sockaddr` back into guest memory, and its length too.
fn write_sockaddr(
    call: &mut HostCall<'_>,
    address_pointer: u64,
    length_pointer: u64,
    address: &libc::sockaddr_storage,
    length: socklen_t,
) {
    if address_pointer == 0 {
        return;
    }
    let bytes =
        unsafe { std::slice::from_raw_parts(address as *const _ as *const u8, length as usize) };
    call.write_bytes(address_pointer, bytes);
    if length_pointer != 0 {
        let _ = GuestMem::new(call.mem).write(length_pointer, length);
    }
}

/// `setsockopt(fd, level, name, value, length)`
pub fn setsockopt(call: &mut HostCall<'_>) -> u64 {
    option(call, true)
}

/// `getsockopt(fd, level, name, value, length)`
pub fn getsockopt(call: &mut HostCall<'_>) -> u64 {
    option(call, false)
}

fn option(call: &mut HostCall<'_>, setting: bool) -> u64 {
    let host = match descriptor(call) {
        Ok(host) => host,
        Err(value) => return value,
    };
    let level = call.arg_i32(1);
    let name = call.arg_i32(2);
    let pointer = call.arg(3);
    let length_pointer = call.arg(4);
    if setting {
        let length = call.arg(4).min(64) as usize;
        let bytes = call.read_bytes(pointer, length);
        let result = unsafe {
            libc::setsockopt(
                host,
                level,
                name,
                bytes.as_ptr() as *const c_void,
                bytes.len() as socklen_t,
            )
        };
        if result < 0 {
            return failed(call, last_errno());
        }
        return 0;
    }
    let mut length = call.arg(4).min(64) as socklen_t;
    let mut bytes = vec![0u8; length.max(4) as usize];
    let result = unsafe {
        libc::getsockopt(
            host,
            level,
            name,
            bytes.as_mut_ptr() as *mut c_void,
            &mut length,
        )
    };
    if result < 0 {
        return failed(call, last_errno());
    }
    let written = (length as usize).min(bytes.len());
    call.write_bytes(pointer, &bytes[..written]);
    if length_pointer != 0 {
        let _ = GuestMem::new(call.mem).write(length_pointer, length);
    }
    0
}

/// `getsockname(fd, addr, length)` and `getpeername`, which differ only in
/// which host call they make.
pub fn getsockname(call: &mut HostCall<'_>) -> u64 {
    name(call, true)
}

/// `getpeername(fd, addr, length)`
pub fn getpeername(call: &mut HostCall<'_>) -> u64 {
    name(call, false)
}

fn name(call: &mut HostCall<'_>, local: bool) -> u64 {
    let host = match descriptor(call) {
        Ok(host) => host,
        Err(value) => return value,
    };
    let mut address: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    let mut length = size_of::<libc::sockaddr_storage>() as socklen_t;
    let result = unsafe {
        let pointer = &mut address as *mut _ as *mut sockaddr;
        if local {
            libc::getsockname(host, pointer, &mut length)
        } else {
            libc::getpeername(host, pointer, &mut length)
        }
    };
    if result < 0 {
        return failed(call, last_errno());
    }
    write_sockaddr(call, call.arg(1), call.arg(2), &address, length);
    0
}

/// `gethostname(buffer, length)`, answered with the name the app expects to
/// see on a device.
pub fn gethostname(call: &mut HostCall<'_>) -> u64 {
    let buffer = call.arg(0);
    let length = call.arg(1) as usize;
    if buffer == 0 || length == 0 {
        return failed(call, errno::EINVAL);
    }
    let mut name = b"iPhone".to_vec();
    name.truncate(length.saturating_sub(1));
    name.push(0);
    call.write_bytes(buffer, &name);
    0
}

/// `inet_addr(text)`
pub fn inet_addr(call: &mut HostCall<'_>) -> u64 {
    let text = call.cstring(call.arg(0));
    match parse_ipv4(&text) {
        Some(octets) => u32::from_le_bytes(octets) as u64,
        None => u32::MAX as u64,
    }
}

/// Parse `a.b.c.d` into the four octets, in the order they appear in memory.
///
/// `inet_addr` accepts the short forms too (`"127.1"`, `"10"`), where the last
/// part fills the remaining bytes, so this follows the same rules. A part
/// above 255, a non-digit, or more than four parts is a failure, which the
/// caller reports as `INADDR_NONE`.
fn parse_ipv4(text: &str) -> Option<[u8; 4]> {
    let mut parts = [0u32; 4];
    let mut count = 0usize;
    for part in text.split('.') {
        if count == 4 || part.is_empty() {
            return None;
        }
        parts[count] = part.parse().ok()?;
        count += 1;
    }
    let mut octets = [0u8; 4];
    let mut position = 0usize;
    for (index, value) in parts[..count].iter().enumerate() {
        let last = index + 1 == count;
        if last {
            let remaining = 4 - position;
            if *value >= 1u32 << (8 * remaining) {
                return None;
            }
            for byte in 0..remaining {
                octets[position + byte] = (value >> (8 * (remaining - 1 - byte))) as u8;
            }
        } else {
            if *value > 255 {
                return None;
            }
            octets[position] = *value as u8;
            position += 1;
        }
    }
    Some(octets)
}

/// `inet_ntoa(address)`
///
/// The answer is a string the caller does not own and must not free, so it
/// lives in one buffer per process, as in BSD.
pub fn inet_ntoa(call: &mut HostCall<'_>) -> u64 {
    static BUFFER: OnceLock<Mutex<u64>> = OnceLock::new();
    let address = call.arg(0) as u32;
    let buffer = BUFFER.get_or_init(|| {
        let pointer = GuestMem::new(call.mem).alloc(16);
        Mutex::new(pointer)
    });
    let Ok(pointer) = buffer.lock().map(|cell| *cell) else {
        return 0;
    };
    let octets = address.to_le_bytes();
    let text = format!("{}.{}.{}.{}", octets[0], octets[1], octets[2], octets[3]);
    let mut bytes = text.into_bytes();
    bytes.truncate(15);
    bytes.push(0);
    call.write_bytes(pointer, &bytes);
    pointer
}

/// `gethostbyname(name)`
///
/// The guest gets a real `struct hostent` pointing at address lists built in
/// guest memory, because the app reads the structure directly.
pub fn gethostbyname(call: &mut HostCall<'_>) -> u64 {
    let name = call.cstring(call.arg(0));
    // Resolve through the host resolver. `ToSocketAddrs` is std's wrapper over
    // getaddrinfo, so this uses the same DNS path the host has rather than a
    // hard-coded table, and it needs no libc bindings of its own.
    let addresses: Vec<u32> = match (name.as_str(), 0u16).to_socket_addrs() {
        Ok(entries) => entries
            .filter_map(|entry| match entry.ip() {
                std::net::IpAddr::V4(v4) => Some(u32::from_le_bytes(v4.octets())),
                std::net::IpAddr::V6(_) => None,
            })
            .take(32)
            .collect(),
        Err(_) => Vec::new(),
    };
    let mut addresses = addresses;
    let mut host = 0u64;
    let mut host_address = 0u64;
    if !write_hostent(call, &name, &mut addresses, &mut host, &mut host_address) {
        return 0;
    }
    host
}

/// Size of the parts of a 64-bit `struct hostent` this runtime writes: the
/// name, the alias list, the address list, the addresses and the length.
const HOSTENT_SIZE: u32 = 6 * 8 + 16 + 16;

/// Build a `struct hostent` in guest memory.
fn write_hostent(
    call: &mut HostCall<'_>,
    name: &str,
    addresses: &mut [u32],
    out: &mut u64,
    address_out: &mut u64,
) -> bool {
    let mut guest = GuestMem::new(call.mem);
    let structure = guest.alloc(HOSTENT_SIZE);
    let name_bytes = {
        let mut bytes = name.as_bytes().to_vec();
        bytes.push(0);
        bytes
    };
    let name_pointer = guest.alloc(name_bytes.len() as u32);
    if structure == 0 || name_pointer == 0 {
        return false;
    }
    guest.write_bytes(name_pointer, &name_bytes).is_ok();
    let length = addresses.len() as u32;
    let address_bytes: Vec<u8> = addresses
        .iter()
        .flat_map(|address| address.to_le_bytes())
        .collect();
    let address_pointer = if length == 0 {
        0
    } else {
        guest.alloc((length * 4).max(4))
    };
    if address_pointer != 0 {
        guest.write_bytes(address_pointer, &address_bytes).is_ok();
    }
    let pointer_list = guest.alloc((length + 1) * 8);
    if pointer_list == 0 {
        return false;
    }
    let mut pointers: Vec<u64> = (0..length)
        .map(|index| address_pointer + index as u64 * 4)
        .collect();
    pointers.push(0);
    let pointer_bytes: Vec<u8> = pointers.iter().flat_map(|p| p.to_le_bytes()).collect();
    guest.write_bytes(pointer_list, &pointer_bytes).is_ok();
    let empty_list = guest.alloc(8);
    if empty_list != 0 {
        guest.write_bytes(empty_list, &0u64.to_le_bytes()).is_ok();
    }
    // struct hostent { char *h_name; char **h_aliases; int h_addrtype;
    //                  int h_length; char **h_addr_list; char *h_addr; }
    let fields = [
        name_pointer,
        empty_list,
        2, // AF_INET
        4,
        pointer_list,
        address_pointer,
    ];
    let bytes: Vec<u8> = fields
        .iter()
        .flat_map(|field| field.to_le_bytes())
        .collect();
    if guest.write_bytes(structure, &bytes).is_err() {
        return false;
    }
    *out = structure;
    *address_out = address_pointer;
    true
}

/// `shutdown(fd, how)`
pub fn shutdown(call: &mut HostCall<'_>) -> u64 {
    let host = match descriptor(call) {
        Ok(host) => host,
        Err(value) => return value,
    };
    let result = unsafe { libc::shutdown(host, call.arg_i32(1)) };
    if result < 0 {
        return failed(call, last_errno());
    }
    0
}

/// `close` for a socket descriptor. `files.rs` handles the file case.
pub fn close(call: &mut HostCall<'_>) -> Option<u64> {
    let host = host_descriptor(call.arg(0))?;
    let result = unsafe { libc::close(host) };
    if result < 0 {
        return Some(failed(call, last_errno()));
    }
    Some(0)
}

/// Every socket entry point above, by the name the guest imports.
pub const FUNCTIONS: &[(&str, HostFn)] = &[
    ("_socket", socket),
    ("_bind", bind),
    ("_connect", connect),
    ("_listen", listen),
    ("_accept", accept),
    ("_send", send),
    ("_recv", recv),
    ("_sendto", sendto),
    ("_recvfrom", recvfrom),
    ("_setsockopt", setsockopt),
    ("_getsockopt", getsockopt),
    ("_getsockname", getsockname),
    ("_getpeername", getpeername),
    ("_gethostname", gethostname),
    ("_inet_addr", inet_addr),
    ("_inet_ntoa", inet_ntoa),
    ("_gethostbyname", gethostbyname),
    ("_shutdown", shutdown),
];
