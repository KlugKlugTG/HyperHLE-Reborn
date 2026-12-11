/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Connected local sockets keep their data inside the guest process.

use super::{POLLHUP, POLLIN, POLLOUT, POLLRDNORM, POLLWRNORM, SOCK_DGRAM};
use crate::libc::errno::{EAGAIN, EMSGSIZE, EPIPE};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

const BUFFER_CAPACITY: usize = 64 * 1024;

struct Channel {
    reader_open: bool,
    writer_open: bool,
    bytes: VecDeque<u8>,
    packet_lengths: VecDeque<usize>,
}

impl Channel {
    fn new() -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Self {
            reader_open: true,
            writer_open: true,
            bytes: VecDeque::new(),
            packet_lengths: VecDeque::new(),
        }))
    }

    fn free_bytes(&self) -> usize {
        BUFFER_CAPACITY - self.bytes.len() - self.packet_lengths.len()
    }

    fn has_data(&self) -> bool {
        !self.bytes.is_empty() || !self.packet_lengths.is_empty()
    }
}

/// Duplicate descriptors share the same endpoint and close it on last drop.
pub(super) struct Endpoint {
    incoming: Rc<RefCell<Channel>>,
    outgoing: Rc<RefCell<Channel>>,
    datagrams: bool,
}

impl Endpoint {
    pub(super) fn pair(socket_type: i32) -> [Rc<Self>; 2] {
        let a = Channel::new();
        let b = Channel::new();
        let datagrams = socket_type == SOCK_DGRAM;
        [
            Rc::new(Self {
                incoming: a.clone(),
                outgoing: b.clone(),
                datagrams,
            }),
            Rc::new(Self {
                incoming: b,
                outgoing: a,
                datagrams,
            }),
        ]
    }

    pub(super) fn send(&self, buf: &[u8]) -> Result<usize, i32> {
        let mut queue = self.outgoing.borrow_mut();
        if !queue.reader_open || !queue.writer_open {
            return Err(EPIPE);
        }
        let space = queue.free_bytes();
        let count = if self.datagrams {
            // Account for the packet boundary even for zero-byte datagrams.
            if buf.len() >= BUFFER_CAPACITY {
                return Err(EMSGSIZE);
            }
            if buf.len() >= space {
                return Err(EAGAIN);
            }
            queue.packet_lengths.push_back(buf.len());
            buf.len()
        } else {
            if space == 0 && !buf.is_empty() {
                return Err(EAGAIN);
            }
            buf.len().min(space)
        };
        queue.bytes.extend(&buf[..count]);
        Ok(count)
    }

    pub(super) fn recv(&self, buf: &mut [u8], peek: bool) -> Result<usize, i32> {
        let mut queue = self.incoming.borrow_mut();
        if !queue.reader_open || (buf.is_empty() && !self.datagrams) {
            return Ok(0);
        }
        if !queue.has_data() {
            return if queue.writer_open {
                Err(EAGAIN)
            } else {
                Ok(0)
            };
        }
        let first_packet = queue.packet_lengths.front().copied();
        let count = first_packet.unwrap_or(queue.bytes.len()).min(buf.len());
        for (dest, &src) in buf[..count].iter_mut().zip(queue.bytes.iter()) {
            *dest = src;
        }
        if !peek {
            // A short datagram read consumes the complete packet.
            let consumed = queue.packet_lengths.pop_front().unwrap_or(count);
            drop(queue.bytes.drain(..consumed));
        }
        Ok(count)
    }

    pub(super) fn bytes_available(&self) -> i32 {
        let queue = self.incoming.borrow();
        queue
            .packet_lengths
            .front()
            .copied()
            .unwrap_or(queue.bytes.len()) as i32
    }

    pub(super) fn poll(&self, events: i16) -> i16 {
        let incoming = self.incoming.borrow();
        let outgoing = self.outgoing.borrow();
        let mut ready = 0;
        if events & (POLLIN | POLLRDNORM) != 0
            && (!incoming.reader_open || !incoming.writer_open || incoming.has_data())
        {
            ready |= POLLIN | POLLRDNORM;
        }
        if events & (POLLOUT | POLLWRNORM) != 0
            && outgoing.reader_open
            && outgoing.writer_open
            && outgoing.free_bytes() != 0
        {
            ready |= POLLOUT | POLLWRNORM;
        }
        if !incoming.writer_open && !outgoing.reader_open {
            ready |= POLLHUP;
        }
        ready
    }

    pub(super) fn shutdown(&self, read: bool, write: bool) {
        if read {
            let mut queue = self.incoming.borrow_mut();
            queue.reader_open = false;
            queue.bytes.clear();
            queue.packet_lengths.clear();
        }
        if write {
            self.outgoing.borrow_mut().writer_open = false;
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.shutdown(true, true);
    }
}
