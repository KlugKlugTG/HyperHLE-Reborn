/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Guest-local cryptographic primitives. Private contexts are deliberately
//! separate from CommonCrypto's public ABI.
use crate::dyld::{export_c_func, FunctionExports, HostDylib};
use crate::mem::{ConstVoidPtr, GuestUSize, MutPtr, MutVoidPtr, Ptr};
use crate::Environment;
use digest::{Digest, DynDigest};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind { Md5, Sha1, Sha224, Sha256, Sha384, Sha512 }

impl Kind {
    fn sizes(self) -> (u32, u32, u32) {
        match self {
            Self::Md5 => (16, 16, 64),
            Self::Sha1 => (20, 20, 64),
            Self::Sha224 => (28, 32, 64),
            Self::Sha256 => (32, 32, 64),
            Self::Sha384 => (48, 64, 128),
            Self::Sha512 => (64, 64, 128),
        }
    }
    fn new_hasher(self) -> Box<dyn DynDigest> {
        match self {
            Self::Md5 => Box::new(md5::Md5::new()),
            Self::Sha1 => Box::new(sha1::Sha1::new()),
            Self::Sha224 => Box::new(sha2::Sha224::new()),
            Self::Sha256 => Box::new(sha2::Sha256::new()),
            Self::Sha384 => Box::new(sha2::Sha384::new()),
            Self::Sha512 => Box::new(sha2::Sha512::new()),
        }
    }
}
#[derive(Default)]
pub struct State {
    descriptors: HashMap<Kind, ConstVoidPtr>,
    contexts: HashMap<u32, (Kind, Box<dyn DynDigest>)>,
    rng: Option<MutVoidPtr>,
}

fn kind_for(env: &Environment, di: ConstVoidPtr) -> Option<Kind> {
    env.libc_state.system_components.corecrypto.descriptors.iter()
        .find_map(|(&kind, &ptr)| (ptr == di).then_some(kind))
}

// ARM32 ccdigest_info's public prefix: size fields, OID, initial state,
// compression function, final function. The HLE digest entry points handle
// opaque contexts; direct low-level compression is not implemented.
fn descriptor(env: &mut Environment, kind: Kind) -> ConstVoidPtr {
    if let Some(&di) = env.libc_state.system_components.corecrypto.descriptors.get(&kind) { return di; }
    let Ok(final_fn) = env.dyld.create_proc_address(&mut env.mem, &mut env.cpu, "_ccdigest_final") else { return Ptr::null(); };
    let (output, state, block) = kind.sizes();
    let di = env.mem.alloc(48).cast::<u32>();
    env.mem.bytes_at_mut(di.cast(), 48).fill(0);
    for (i, word) in [output, state, block].into_iter().enumerate() {
        env.mem.write(di + i as u32, word);
    }
    // A real initial state permits clients that inspect the descriptor to do so.
    let initial: Vec<u8> = match kind {
        Kind::Md5 => [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476].into_iter().flat_map(u32::to_le_bytes).collect(),
        Kind::Sha1 => [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0].into_iter().flat_map(u32::to_le_bytes).collect(),
        Kind::Sha224 => [0xc1059ed8u32, 0x367cd507, 0x3070dd17, 0xf70e5939, 0xffc00b31, 0x68581511, 0x64f98fa7, 0xbefa4fa4].into_iter().flat_map(u32::to_le_bytes).collect(),
        Kind::Sha256 => [0x6a09e667u32, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19].into_iter().flat_map(u32::to_le_bytes).collect(),
        Kind::Sha384 => [0xcbbb9d5dc1059ed8u64, 0x629a292a367cd507, 0x9159015a3070dd17, 0x152fecd8f70e5939, 0x67332667ffc00b31, 0x8eb44a8768581511, 0xdb0c2e0d64f98fa7, 0x47b5481dbefa4fa4].into_iter().flat_map(u64::to_le_bytes).collect(),
        Kind::Sha512 => [0x6a09e667f3bcc908u64, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1, 0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179].into_iter().flat_map(u64::to_le_bytes).collect(),
    };
    let iv = env.mem.alloc(state);
    env.mem.bytes_at_mut(iv.cast(), state).copy_from_slice(&initial);
    env.mem.write(di + 5, iv.to_bits());
    env.mem.write(di + 7, final_fn.addr_with_thumb_bit());
    let di: ConstVoidPtr = di.cast().cast_const();
    env.libc_state.system_components.corecrypto.descriptors.insert(kind, di);
    di
}
fn ccmd5_di(env: &mut Environment) -> ConstVoidPtr { descriptor(env, Kind::Md5) }
fn ccsha1_di(env: &mut Environment) -> ConstVoidPtr { descriptor(env, Kind::Sha1) }
fn ccsha224_di(env: &mut Environment) -> ConstVoidPtr { descriptor(env, Kind::Sha224) }
fn ccsha256_di(env: &mut Environment) -> ConstVoidPtr { descriptor(env, Kind::Sha256) }
fn ccsha384_di(env: &mut Environment) -> ConstVoidPtr { descriptor(env, Kind::Sha384) }
fn ccsha512_di(env: &mut Environment) -> ConstVoidPtr { descriptor(env, Kind::Sha512) }

fn ccdigest(env: &mut Environment, di: ConstVoidPtr, len: GuestUSize, data: ConstVoidPtr, out: MutVoidPtr) {
    let Some(kind) = kind_for(env, di) else { log!("Call to unimplemented corecrypto digest descriptor"); return; };
    if out.is_null() || (len != 0 && data.is_null()) { return; }
    let mut hasher = kind.new_hasher();
    if len != 0 { hasher.update(env.mem.bytes_at(data.cast(), len)); }
    let digest = hasher.finalize();
    env.mem.bytes_at_mut(out.cast(), kind.sizes().0).copy_from_slice(&digest);
}
fn ccdigest_init(env: &mut Environment, di: ConstVoidPtr, ctx: MutVoidPtr) {
    let Some(kind) = kind_for(env, di) else { log!("Call to unimplemented corecrypto digest descriptor"); return; };
    if ctx.is_null() { return; }
    let (_, state, block) = kind.sizes();
    env.mem.bytes_at_mut(ctx.cast(), state + block + 12).fill(0);
    env.libc_state.system_components.corecrypto.contexts.insert(ctx.to_bits(), (kind, kind.new_hasher()));
}
fn ccdigest_update(env: &mut Environment, di: ConstVoidPtr, ctx: MutVoidPtr, len: GuestUSize, data: ConstVoidPtr) {
    let Some(kind) = kind_for(env, di) else { return; };
    if ctx.is_null() || len == 0 || data.is_null() { return; }
    let bytes = env.mem.bytes_at(data.cast(), len);
    if let Some((saved, hash)) = env.libc_state.system_components.corecrypto.contexts.get_mut(&ctx.to_bits()) {
        if *saved == kind { hash.update(bytes); }
    } else {
        log!("Call to unimplemented corecrypto digest context (not initialized by ccdigest_init)");
    }
}
fn ccdigest_final(env: &mut Environment, di: ConstVoidPtr, ctx: MutVoidPtr, out: MutVoidPtr) {
    let Some(kind) = kind_for(env, di) else { return; };
    if out.is_null() { return; }
    if let Some((saved, hash)) = env.libc_state.system_components.corecrypto.contexts.remove(&ctx.to_bits()) {
        if saved == kind {
            let digest = hash.finalize();
            env.mem.bytes_at_mut(out.cast(), kind.sizes().0).copy_from_slice(&digest);
        }
    } else {
        log!("Call to unimplemented corecrypto digest context (not initialized by ccdigest_init)");
    }
}
fn cc_clear(env: &mut Environment, len: GuestUSize, ptr: MutVoidPtr) {
    if len != 0 && !ptr.is_null() { env.mem.bytes_at_mut(ptr.cast(), len).fill(0); }
    env.libc_state.system_components.corecrypto.contexts.remove(&ptr.to_bits());
}
fn cc_cmp_safe(env: &mut Environment, len: GuestUSize, a: ConstVoidPtr, b: ConstVoidPtr) -> i32 {
    if len == 0 { return 0; }
    if a.is_null() || b.is_null() { return 1; }
    let mut diff = 0u8;
    for (&a, &b) in env.mem.bytes_at(a.cast(), len).iter().zip(env.mem.bytes_at(b.cast(), len)) {
        diff |= a ^ b;
    }
    i32::from(diff != 0)
}
fn ccrng_generate(env: &mut Environment, _rng: MutVoidPtr, len: GuestUSize, out: MutVoidPtr) -> i32 {
    if len == 0 { return 0; }
    if out.is_null() { return -1; }
    match getrandom::getrandom(env.mem.bytes_at_mut(out.cast(), len)) { Ok(()) => 0, Err(_) => -1 }
}
fn ccrng(env: &mut Environment, error: MutPtr<i32>) -> MutVoidPtr {
    if let Some(rng) = env.libc_state.system_components.corecrypto.rng {
        if !error.is_null() { env.mem.write(error, 0); }
        return rng;
    }
    let Ok(generate) = env.dyld.create_proc_address(&mut env.mem, &mut env.cpu, "_ccrng_generate") else {
        if !error.is_null() { env.mem.write(error, -1); }
        return Ptr::null();
    };
    let rng = env.mem.alloc_and_write(generate.addr_with_thumb_bit()).cast();
    env.libc_state.system_components.corecrypto.rng = Some(rng);
    if !error.is_null() { env.mem.write(error, 0); }
    rng
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(ccmd5_di()),
    export_c_func!(ccsha1_di()),
    export_c_func!(ccsha224_di()),
    export_c_func!(ccsha256_di()),
    export_c_func!(ccsha384_di()),
    export_c_func!(ccsha512_di()),
    export_c_func!(ccdigest(_, _, _, _)),
    export_c_func!(ccdigest_init(_, _)),
    export_c_func!(ccdigest_update(_, _, _, _)),
    export_c_func!(ccdigest_final(_, _, _)),
    export_c_func!(cc_clear(_, _)),
    export_c_func!(cc_cmp_safe(_, _, _)),
    export_c_func!(ccrng(_)),
    export_c_func!(ccrng_generate(_, _, _)),
];
pub const DYLIB: HostDylib = HostDylib {
    path: "/usr/lib/system/libcorecrypto.dylib", aliases: &[],
    class_exports: &[], constant_exports: &[], function_exports: &[FUNCTIONS],
};
