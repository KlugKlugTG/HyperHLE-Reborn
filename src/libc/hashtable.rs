/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Apple Libc's private `hashtable` API (`hash_create`, `hash_search`,
//! `hash_free`), exported by libSystem and used by apps for generic
//! key/value tables (GeometryJump's asset/decoder caching code imports it).
//!
//! The guest ABI follows Apple's `hashtable.h`:
//!
//! ```c
//! hashtable_t hash_create(int key_type, int (*cmp)(void *, void *), u_int32_t size);
//! void *hash_search(hashtable_t t, const void *key, void *user_data, int *insert);
//! void hash_free(hashtable_t t, void (*free)(void *, int), int user_data);
//! ```
//!
//! `hash_search` returns a pointer to the caller-writable value cell for
//! `key`, creating the entry first when `insert` requests it (`*insert` is
//! set to 1 when a new entry was created, 0 when an existing one matched).
//!
//! We keep the real table host-side, keyed by an opaque guest handle, and
//! allocate an 8-byte value cell in guest memory per entry. The guest
//! comparator callback is not invoked: equality is structural on the key
//! (bytes of the guest string for string keys, raw bits otherwise), which
//! matches how these tables are used in practice and avoids guest reentry.

use crate::abi::GuestFunction;
use crate::mem::GuestUSize;
use crate::dyld::{export_c_func, FunctionExports};
use crate::environment::Environment;
use crate::libc::errno::{set_errno, EINVAL};
use crate::mem::{ConstVoidPtr, Mem, MutPtr, MutVoidPtr};
use std::collections::HashMap;

/// `HASH_STRING_KEY` — `key_type` asking for NUL-terminated guest C-string
/// keys (see Apple's Libc `hashtable.h`).
#[allow(dead_code)]
const HASH_STRING_KEY: i32 = 1;
/// Values seen in guest call sites; kept for documentation.
#[allow(dead_code)]
const HASH_INT_KEY: i32 = 2;
/// Values seen in guest call sites; kept for documentation.
#[allow(dead_code)]
const HASH_POINTER_KEY: i32 = 3;

/// Fake guest pointer used as an opaque table handle. It is never
/// dereferenced by guest code, but must be non-NULL (callers treat NULL as
/// an error) and stable for the lifetime of the table.
const HANDLE_BASE: u32 = 0x6000_0000;

#[derive(Default)]
pub struct State {
    next_handle: u32,
    tables: HashMap<u32, Table>,
}

struct Table {
    string_keys: bool,
    /// key (host-side key bits or owned string) -> guest value-cell pointer
    entries: HashMap<Key, MutVoidPtr>,
    value_cells: Vec<MutVoidPtr>,
}

#[derive(PartialEq, Eq, Hash, Clone)]
enum Key {
    Str(Vec<u8>),
    Bits(u32),
}

fn key_from(mem: &Mem, key_type: i32, key: ConstVoidPtr) -> Key {
    if key_type == HASH_STRING_KEY && !key.is_null() {
        Key::Str(mem.cstr_at(key.cast::<u8>()).to_vec())
    } else {
        Key::Bits(key.to_bits())
    }
}

/// `hashtable_t hash_create(int key_type, int (*cmp)(void *, void *), u_int32_t size)`
fn hash_create(env: &mut Environment, key_type: i32, _cmp: MutVoidPtr, _size: GuestUSize) -> MutVoidPtr {
    let state = &mut env.libc_state.hashtable;
    if state.next_handle == u32::MAX {
        return MutVoidPtr::null();
    }
    let handle = HANDLE_BASE + state.next_handle;
    state.next_handle += 1;
    state.tables.insert(
        handle,
        Table {
            string_keys: key_type == HASH_STRING_KEY,
            entries: HashMap::new(),
            value_cells: Vec::new(),
        },
    );
    MutVoidPtr::from_bits(handle)
}

/// `void *hash_search(hashtable_t t, const void *key, void *user_data, int *insert)`
fn hash_search(
    env: &mut Environment,
    table: MutVoidPtr,
    key: ConstVoidPtr,
    _user_data: MutVoidPtr,
    insert: MutPtr<i32>,
) -> MutVoidPtr {
    if table.is_null() {
        set_errno(env, EINVAL);
        return MutVoidPtr::null();
    }
    let want_insert = !insert.is_null() && env.mem.read(insert) != 0;
    let state = &mut env.libc_state.hashtable;
    let Some(t) = state.tables.get_mut(&table.to_bits()) else {
        set_errno(env, EINVAL);
        return MutVoidPtr::null();
    };
    let key_type = if t.string_keys { HASH_STRING_KEY } else { HASH_POINTER_KEY };
    let host_key = key_from(&env.mem, key_type, key);
    if let Some(&cell) = t.entries.get(&host_key) {
        if !insert.is_null() {
            env.mem.write(insert, 0);
        }
        cell
    } else if want_insert {
        let cell: MutVoidPtr = env.mem.alloc(8).cast();
        t.entries.insert(host_key, cell);
        t.value_cells.push(cell);
        if !insert.is_null() {
            env.mem.write(insert, 1);
        }
        cell
    } else {
        if !insert.is_null() {
            env.mem.write(insert, 0);
        }
        MutVoidPtr::null()
    }
}

/// `void hash_free(hashtable_t t, void (*free)(void *, int), int user_data)`
fn hash_free(
    env: &mut Environment,
    table: MutVoidPtr,
    _free_fn: MutVoidPtr,
    _user_data: i32,
) {
    if table.is_null() {
        return;
    }
    // The guest free-callback is deliberately not invoked: HyperHLE never
    // re-enters guest code from allocator-ish host callbacks, and the value
    // cells live in guest memory that is freed wholesale when the app exits.
    env.libc_state.hashtable.tables.remove(&table.to_bits());
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(hash_create(_, _, _)),
    export_c_func!(hash_search(_, _, _, _)),
    export_c_func!(hash_free(_, _, _)),
];
