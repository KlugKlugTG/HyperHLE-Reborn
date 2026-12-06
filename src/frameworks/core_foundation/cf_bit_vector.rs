/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Packed bit vectors. Bit zero is the high bit of the first byte.

use super::cf_allocator::CFAllocatorRef;
use super::cf_array::K_CF_NOT_FOUND;
use super::cf_type::CFTypeID;
use super::{CFHashCode, CFIndex, CFRange, CFTypeRef};
use crate::dyld::{export_c_func, FunctionExports};
use crate::mem::{ConstPtr, MutPtr};
use crate::objc::{id, msg, nil, objc_classes, ClassExports, HostObject};
use crate::Environment;
use std::ops::Range;

#[derive(Clone, Default)]
struct BitVector {
    count: usize,
    bytes: Vec<u8>,
    mutable: bool,
}

impl HostObject for BitVector {}

impl BitVector {
    fn indices(&self, range: CFRange) -> Range<usize> {
        let start = usize::try_from(range.location).expect("Negative bit index");
        let length = usize::try_from(range.length).expect("Negative bit range length");
        let end = start + length;
        assert!(end <= self.count, "Bit vector range is out of bounds");
        start..end
    }

    fn one_index(&self, index: CFIndex) -> usize {
        self.indices(CFRange {
            location: index,
            length: 1,
        })
        .start
    }

    fn bit(&self, index: usize) -> u32 {
        u32::from(self.bytes[index / 8] & bit_mask(index) != 0)
    }

    fn clear_padding(&mut self) {
        if self.count % 8 != 0 {
            *self.bytes.last_mut().unwrap() &= u8::MAX << (8 - self.count % 8);
        }
    }

    fn modify(&mut self, range: CFRange, op: impl Fn(u8, u8) -> u8) {
        assert!(self.mutable, "Attempt to modify an immutable bit vector");
        for index in self.indices(range) {
            let byte = &mut self.bytes[index / 8];
            *byte = op(*byte, bit_mask(index));
        }
    }
}

fn bit_mask(index: usize) -> u8 {
    0x80 >> (index % 8)
}

pub const CLASSES: ClassExports = objc_classes! {
(env, this, _cmd);

@implementation _touchHLE_CFBitVector: NSObject

- (bool)isEqual:(id)other {
    if other == this {
        return true;
    }
    let class = env.objc.get_known_class("_touchHLE_CFBitVector", &mut env.mem);
    if !msg![env; other isKindOfClass:class] {
        return false;
    }
    let first = env.objc.borrow::<BitVector>(this);
    let second = env.objc.borrow::<BitVector>(other);
    first.count == second.count && first.bytes == second.bytes
}

- (CFHashCode)hash {
    env.objc.borrow::<BitVector>(this).count as CFHashCode
}

@end
};

fn create(env: &mut Environment, vector: BitVector) -> CFTypeRef {
    let class = env
        .objc
        .get_known_class("_touchHLE_CFBitVector", &mut env.mem);
    env.objc.alloc_object(class, Box::new(vector), &mut env.mem)
}

fn CFBitVectorGetTypeID(env: &mut Environment) -> CFTypeID {
    env.objc
        .get_known_class("_touchHLE_CFBitVector", &mut env.mem)
        .to_bits() as CFTypeID
}

fn CFBitVectorCreate(
    env: &mut Environment,
    _allocator: CFAllocatorRef,
    input: ConstPtr<u8>,
    count: CFIndex,
) -> CFTypeRef {
    let Ok(count) = usize::try_from(count) else {
        return nil;
    };
    let length = count.div_ceil(8);
    let bytes = if input.is_null() || length == 0 {
        let mut bytes = Vec::new();
        if bytes.try_reserve_exact(length).is_err() {
            return nil;
        }
        bytes.resize(length, 0);
        bytes
    } else {
        env.mem.bytes_at(input, length as u32).to_vec()
    };
    let mut vector = BitVector {
        count,
        bytes,
        mutable: false,
    };
    vector.clear_padding();
    create(env, vector)
}

fn copy(env: &mut Environment, original: CFTypeRef, capacity: CFIndex, mutable: bool) -> CFTypeRef {
    let Ok(capacity) = usize::try_from(capacity) else {
        return nil;
    };
    let mut vector = env.objc.borrow::<BitVector>(original).clone();
    let additional = capacity.div_ceil(8).saturating_sub(vector.bytes.len());
    if vector.bytes.try_reserve_exact(additional).is_err() {
        return nil;
    }
    vector.mutable = mutable;
    create(env, vector)
}

fn CFBitVectorCreateCopy(
    env: &mut Environment,
    _allocator: CFAllocatorRef,
    original: CFTypeRef,
) -> CFTypeRef {
    copy(env, original, 0, false)
}

fn CFBitVectorCreateMutable(
    env: &mut Environment,
    _allocator: CFAllocatorRef,
    capacity: CFIndex,
) -> CFTypeRef {
    let Ok(capacity) = usize::try_from(capacity) else {
        return nil;
    };
    let mut bytes = Vec::new();
    if bytes.try_reserve_exact(capacity.div_ceil(8)).is_err() {
        return nil;
    }
    create(
        env,
        BitVector {
            count: 0,
            bytes,
            mutable: true,
        },
    )
}

fn CFBitVectorCreateMutableCopy(
    env: &mut Environment,
    _allocator: CFAllocatorRef,
    capacity: CFIndex,
    original: CFTypeRef,
) -> CFTypeRef {
    copy(env, original, capacity, true)
}

fn CFBitVectorGetCount(env: &mut Environment, vector: CFTypeRef) -> CFIndex {
    env.objc.borrow::<BitVector>(vector).count as CFIndex
}

fn CFBitVectorGetCountOfBit(
    env: &mut Environment,
    vector: CFTypeRef,
    range: CFRange,
    value: u32,
) -> CFIndex {
    let vector = env.objc.borrow::<BitVector>(vector);
    vector
        .indices(range)
        .filter(|&i| vector.bit(i) == value)
        .count() as CFIndex
}

fn CFBitVectorContainsBit(
    env: &mut Environment,
    vector: CFTypeRef,
    range: CFRange,
    value: u32,
) -> bool {
    CFBitVectorGetFirstIndexOfBit(env, vector, range, value) != K_CF_NOT_FOUND
}

fn CFBitVectorGetBitAtIndex(env: &mut Environment, vector: CFTypeRef, index: CFIndex) -> u32 {
    let vector = env.objc.borrow::<BitVector>(vector);
    vector.bit(vector.one_index(index))
}

fn CFBitVectorGetBits(
    env: &mut Environment,
    vector: CFTypeRef,
    range: CFRange,
    output: MutPtr<u8>,
) {
    let vector = env.objc.borrow::<BitVector>(vector);
    let indices = vector.indices(range);
    if indices.is_empty() {
        return;
    }
    let bytes = env
        .mem
        .bytes_at_mut(output, indices.len().div_ceil(8) as u32);
    bytes.fill(0);
    for (offset, index) in indices.enumerate() {
        bytes[offset / 8] |= (vector.bit(index) as u8) * bit_mask(offset);
    }
}

fn CFBitVectorGetFirstIndexOfBit(
    env: &mut Environment,
    vector: CFTypeRef,
    range: CFRange,
    value: u32,
) -> CFIndex {
    let vector = env.objc.borrow::<BitVector>(vector);
    vector
        .indices(range)
        .find(|&i| vector.bit(i) == value)
        .map_or(K_CF_NOT_FOUND, |i| i as CFIndex)
}

fn CFBitVectorGetLastIndexOfBit(
    env: &mut Environment,
    vector: CFTypeRef,
    range: CFRange,
    value: u32,
) -> CFIndex {
    let vector = env.objc.borrow::<BitVector>(vector);
    vector
        .indices(range)
        .rfind(|&i| vector.bit(i) == value)
        .map_or(K_CF_NOT_FOUND, |i| i as CFIndex)
}

fn CFBitVectorSetCount(env: &mut Environment, vector: CFTypeRef, count: CFIndex) {
    let vector = env.objc.borrow_mut::<BitVector>(vector);
    assert!(vector.mutable, "Attempt to resize an immutable bit vector");
    let count = usize::try_from(count).expect("Negative bit count");
    vector.bytes.resize(count.div_ceil(8), 0);
    vector.count = count;
    vector.clear_padding();
}

fn CFBitVectorFlipBitAtIndex(env: &mut Environment, vector: CFTypeRef, index: CFIndex) {
    CFBitVectorFlipBits(
        env,
        vector,
        CFRange {
            location: index,
            length: 1,
        },
    );
}

fn CFBitVectorFlipBits(env: &mut Environment, vector: CFTypeRef, range: CFRange) {
    env.objc
        .borrow_mut::<BitVector>(vector)
        .modify(range, |byte, mask| byte ^ mask);
}

fn CFBitVectorSetBitAtIndex(env: &mut Environment, vector: CFTypeRef, index: CFIndex, value: u32) {
    CFBitVectorSetBits(
        env,
        vector,
        CFRange {
            location: index,
            length: 1,
        },
        value,
    );
}

fn CFBitVectorSetBits(env: &mut Environment, vector: CFTypeRef, range: CFRange, value: u32) {
    env.objc
        .borrow_mut::<BitVector>(vector)
        .modify(range, |byte, mask| {
            if value == 0 {
                byte & !mask
            } else {
                byte | mask
            }
        });
}

fn CFBitVectorSetAllBits(env: &mut Environment, vector: CFTypeRef, value: u32) {
    let vector = env.objc.borrow_mut::<BitVector>(vector);
    assert!(vector.mutable, "Attempt to modify an immutable bit vector");
    vector.bytes.fill(if value == 0 { 0 } else { u8::MAX });
    vector.clear_padding();
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(CFBitVectorGetTypeID()),
    export_c_func!(CFBitVectorCreate(_, _, _)),
    export_c_func!(CFBitVectorCreateCopy(_, _)),
    export_c_func!(CFBitVectorCreateMutable(_, _)),
    export_c_func!(CFBitVectorCreateMutableCopy(_, _, _)),
    export_c_func!(CFBitVectorGetCount(_)),
    export_c_func!(CFBitVectorGetCountOfBit(_, _, _)),
    export_c_func!(CFBitVectorContainsBit(_, _, _)),
    export_c_func!(CFBitVectorGetBitAtIndex(_, _)),
    export_c_func!(CFBitVectorGetBits(_, _, _)),
    export_c_func!(CFBitVectorGetFirstIndexOfBit(_, _, _)),
    export_c_func!(CFBitVectorGetLastIndexOfBit(_, _, _)),
    export_c_func!(CFBitVectorSetCount(_, _)),
    export_c_func!(CFBitVectorFlipBitAtIndex(_, _)),
    export_c_func!(CFBitVectorFlipBits(_, _)),
    export_c_func!(CFBitVectorSetBitAtIndex(_, _, _)),
    export_c_func!(CFBitVectorSetBits(_, _, _)),
    export_c_func!(CFBitVectorSetAllBits(_, _)),
];
