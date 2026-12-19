// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Keep the prelinked system libraries and original stack at their guest
// addresses. Only the backing offsets are compact. No host pointer escapes
// into the guest register file.
pub(super) const LOW_LEN: u32 = 0x1200_0000;
pub(super) const LIB_BASE: u32 = 0x3000_0000;
pub(super) const LIB_LEN: u32 = 0x0900_0000;
const STACK_BASE: u32 = super::Mem::MAIN_THREAD_STACK_LOW_END;
const STACK_LEN: usize = super::Mem::MAIN_THREAD_STACK_SIZE as usize
    + super::Mem::MAIN_THREAD_STACK_GUARD as usize;
pub(super) const LEN: usize = LOW_LEN as usize + LIB_LEN as usize + STACK_LEN;

pub(super) fn offset(address: u32, length: u32) -> Option<usize> {
    let (base, size, offset) = if address < LOW_LEN {
        (0, LOW_LEN as usize, 0)
    } else if (LIB_BASE..LIB_BASE + LIB_LEN).contains(&address) {
        (LIB_BASE, LIB_LEN as usize, LOW_LEN as usize)
    } else if address >= STACK_BASE {
        (STACK_BASE, STACK_LEN, LOW_LEN as usize + LIB_LEN as usize)
    } else {
        return None;
    };
    let within = (address - base) as usize;
    (length as usize <= size - within).then_some(offset + within)
}

pub(super) fn address(offset: usize) -> u32 {
    if offset < LOW_LEN as usize {
        offset as u32
    } else if offset < (LOW_LEN + LIB_LEN) as usize {
        LIB_BASE + (offset as u32 - LOW_LEN)
    } else {
        STACK_BASE + (offset as u32 - LOW_LEN - LIB_LEN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_round_trip_and_never_bridge_holes() {
        assert_eq!(offset(u32::MAX, 1), Some(LEN - 1));
        for addr in [0, LOW_LEN - 1, LIB_BASE, LIB_BASE + LIB_LEN - 1, STACK_BASE, u32::MAX] {
            assert_eq!(address(offset(addr, 1).unwrap()), addr);
        }
        for last in [LOW_LEN - 1, LIB_BASE + LIB_LEN - 1, u32::MAX] {
            assert_eq!(offset(last, 2), None);
        }
        assert_eq!(offset(LOW_LEN, 0), None);
        assert_eq!(offset(LIB_BASE - 1, 2), None);
        assert_eq!(offset(0, u32::MAX), None);
    }
}
