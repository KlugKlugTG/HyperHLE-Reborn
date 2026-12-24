/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Mach VM functions

use crate::dyld::{export_c_func, FunctionExports};
use crate::libc::mach::init::MACH_TASK_SELF;
use crate::libc::mach::mach_port::{self, KERN_INVALID_RIGHT};
use crate::libc::mach::port::{mach_port_t, MACH_PORT_NULL};
use crate::libc::mach::thread_info::{
    kern_return_t, KERN_INVALID_ADDRESS, KERN_INVALID_ARGUMENT, KERN_INVALID_TASK, KERN_NO_SPACE,
    KERN_SUCCESS,
};
use crate::mem::{
    ConstPtr, Mem, MutPtr, Ptr, SafeRead, SafeWrite, PAGE_SIZE, PAGE_SIZE_ALIGN_MASK,
};
use crate::Environment;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

type vm_map_t = mach_port_t;
type vm_purgable_t = i32;
type mach_vm_address_t = u32;
type mach_vm_size_t = u32;
type vm_prot_t = i32;
type vm_inherit_t = u32;

const VM_PROT_READ: vm_prot_t = 1;
const VM_PROT_WRITE: vm_prot_t = 2;
const VM_PROT_EXECUTE: vm_prot_t = 4;
const VM_PROT_ALL: vm_prot_t = VM_PROT_READ | VM_PROT_WRITE | VM_PROT_EXECUTE;
const KERN_PROTECTION_FAILURE: kern_return_t = 2;
pub(super) const VM_FLAGS_ANYWHERE: i32 = 1;
const VM_FLAGS_OVERWRITE: i32 = 0x4000;
const VM_FLAGS_ALIAS_MASK: i32 = 0xff00_0000u32 as i32;
const VM_FLAGS_PURGABLE: i32 = 2;
const VM_FLAGS_NO_CACHE: i32 = 0x10;

#[derive(Default)]
pub struct State {
    /// Keeping track of `vm_allocate` allocations: base address of the region
    /// -> its bookkeeping.
    allocations: BTreeMap<mach_vm_address_t, VmRegion>,
}

/// The ordinary, address-backed kind of Mach named memory entry.
pub(super) struct MemoryEntry {
    base: u32,
    size: u32,
    protection: vm_prot_t,
    /// Pages whose original mapping went away while the right was live.
    saved: HashMap<u32, Arc<[u8]>>,
}

impl MemoryEntry {
    fn source(&self, offset: u32, size: u32, protection: vm_prot_t) -> Result<u32, kern_return_t> {
        if protection & !self.protection != 0 {
            return Err(KERN_INVALID_RIGHT);
        }
        if offset > self.size || size > self.size - offset {
            return Err(KERN_INVALID_ARGUMENT);
        }
        Ok(self.base + (offset & !PAGE_SIZE_ALIGN_MASK))
    }
}

/// A named entry holds the underlying object independently of the original
/// virtual address. Preserve just the pages about to be unmapped or replaced.
/// Unaffected pages continue to reflect changes until the guest maps a copy.
fn preserve_entry_pages(mem: &Mem, ports: &mut mach_port::State, start: u32, end: u32) {
    for entry in ports
        .ports
        .values_mut()
        .filter_map(|p| p.memory_entry.as_mut())
    {
        let first = start.max(entry.base);
        let limit = end.min(entry.base.saturating_add(entry.size));
        for page in (first..limit).step_by(PAGE_SIZE as usize) {
            entry
                .saved
                .entry(page)
                .or_insert_with(|| Arc::from(mem.bytes_at(ConstPtr::from_bits(page), PAGE_SIZE)));
        }
    }
}

/// The default Mach entry starts on the containing page. Size is rounded
/// separately and may be shortened at a backing object's boundary.
/// https://github.com/apple-oss-distributions/xnu/blob/xnu-2422.115.4/osfmk/vm/vm_user.c#L2199-L2220
fn mach_make_memory_entry_64(
    env: &mut Environment,
    target_map: vm_map_t,
    size_ptr: MutPtr<u64>,
    offset: u64,
    permission: vm_prot_t,
    object_handle: MutPtr<mach_port_t>,
    parent_handle: mach_port_t,
) -> kern_return_t {
    if target_map != MACH_TASK_SELF {
        return KERN_INVALID_TASK;
    }
    if !guest_range_is_valid(&env.mem, size_ptr.to_bits(), 8)
        || !guest_range_is_valid(&env.mem, object_handle.to_bits(), 4)
        || permission & !VM_PROT_ALL != 0
    {
        return KERN_INVALID_ARGUMENT;
    }
    let Ok(offset) = u32::try_from(offset) else {
        return KERN_INVALID_ADDRESS;
    };
    let Some(size) = u32::try_from(env.mem.read(size_ptr))
        .ok()
        .and_then(|size| size.checked_next_multiple_of(PAGE_SIZE))
        .filter(|&size| size != 0)
    else {
        return KERN_INVALID_ARGUMENT;
    };
    let (base, size, saved) = if parent_handle == MACH_PORT_NULL {
        let base = offset & !PAGE_SIZE_ALIGN_MASK;
        if !guest_range_is_valid(&env.mem, base, size) {
            return KERN_INVALID_ADDRESS;
        }
        let Some(remaining) = env.mem.mapping_remaining(base) else {
            return KERN_INVALID_ADDRESS;
        };
        let mut size = size.min(remaining.next_multiple_of(PAGE_SIZE));
        // A reservation may still back other pages after a partial release.
        if let Some((_, region)) = env
            .libc_state
            .mach_vm
            .allocations
            .range(..=base)
            .next_back()
        {
            if let Some(&(hole, _)) = region.released.iter().find(|&&(_, end)| end > base) {
                if hole <= base {
                    return KERN_INVALID_ADDRESS;
                }
                size = size.min(hole - base);
            }
        }
        (base, size, HashMap::new())
    } else {
        let Some(parent) = env
            .libc_state
            .mach_ports
            .ports
            .get(&parent_handle)
            .and_then(|p| p.memory_entry.as_ref())
        else {
            return KERN_INVALID_ARGUMENT;
        };
        match parent.source(offset, size, permission) {
            Ok(base) => {
                let saved = parent
                    .saved
                    .iter()
                    .filter(|&(&page, _)| page >= base && page - base < size)
                    .map(|(&page, data)| (page, data.clone()))
                    .collect();
                (base, size, saved)
            }
            Err(KERN_INVALID_RIGHT) => return KERN_PROTECTION_FAILURE,
            Err(error) => return error,
        }
    };
    let ports = &mut env.libc_state.mach_ports;
    let Some(name) = ports.allocate() else {
        return KERN_NO_SPACE;
    };
    let port = ports.ports.get_mut(&name).unwrap();
    port.send_refs = 1;
    port.memory_entry = Some(Box::new(MemoryEntry {
        base,
        size,
        protection: permission,
        saved,
    }));
    env.mem.write(size_ptr, u64::from(size));
    env.mem.write(object_handle, name);
    KERN_SUCCESS
}

/// Bookkeeping for a single region handed out by `vm_allocate`/`vm_remap`.
#[derive(Default)]
struct VmRegion {
    /// Page-rounded size actually backed by a heap allocation.
    size: mach_vm_size_t,
    /// Sorted, disjoint `[start, end)` ranges within this region that the guest
    /// has already deallocated.
    ///
    /// Real Mach lets a caller deallocate *any* sub-range of a mapping — apps
    /// legitimately split one `vm_allocate` region into several buffers and
    /// release them one at a time — but the host heap allocation underneath can
    /// only be returned once the whole region has been released. Until then the
    /// sub-range deallocations are recorded here (and reported as successful, as
    /// the kernel would) instead of being rejected.
    released: Vec<(mach_vm_address_t, mach_vm_address_t)>,
}

impl VmRegion {
    /// Remove the newly mapped pages from any holes. An overwrite may
    /// cover both live and previously released pages of one reservation.
    fn reclaim(&mut self, start: u32, end: u32, overwrite: bool) -> bool {
        if !overwrite && !self.released.iter().any(|&(s, e)| s <= start && end <= e) {
            return false;
        }
        self.released = self
            .released
            .iter()
            .flat_map(|&(s, e)| [(s, e.min(start)), (s.max(end), e)])
            .filter(|&(s, e)| s < e)
            .collect();
        true
    }

    /// Record that `[start, end)` has been deallocated and report whether that
    /// completes the region.
    fn release(
        &mut self,
        base: mach_vm_address_t,
        start: mach_vm_address_t,
        end: mach_vm_address_t,
    ) -> bool {
        let mut ranges = std::mem::take(&mut self.released);
        ranges.push((start, end));
        ranges.sort_unstable();
        let mut coalesced: Vec<(mach_vm_address_t, mach_vm_address_t)> =
            Vec::with_capacity(ranges.len());
        for (s, e) in ranges {
            // Sorted order means the new range can only extend the last one.
            let touches_previous = match coalesced.last() {
                Some(&(_, last_end)) => s <= last_end,
                None => false,
            };
            if touches_previous {
                let last = coalesced.last_mut().unwrap();
                last.1 = last.1.max(e);
            } else {
                coalesced.push((s, e));
            }
        }
        self.released = coalesced;

        let region_end = base.saturating_add(self.size);
        self.released.len() == 1 && self.released[0].0 <= base && self.released[0].1 >= region_end
    }
}

const SUPPORTED_FLAGS: i32 = VM_FLAGS_ANYWHERE
    | VM_FLAGS_OVERWRITE
    | VM_FLAGS_ALIAS_MASK
    | VM_FLAGS_NO_CACHE
    | VM_FLAGS_PURGABLE;

/// Unlike vm_map, vm_allocate with VM_FLAGS_ANYWHERE starts at the map
/// minimum. The caller's address slot is output-only, even for a stack
/// variable containing an old pointer.
/// https://github.com/apple-oss-distributions/xnu/blob/xnu-2422.115.4/osfmk/vm/vm_user.c
pub fn vm_allocate(
    env: &mut Environment,
    target_task: vm_map_t,
    address_ptr: MutPtr<mach_vm_address_t>,
    size: mach_vm_size_t,
    flags: i32,
) -> kern_return_t {
    if target_task != MACH_TASK_SELF {
        return KERN_INVALID_TASK;
    }
    if !guest_range_is_valid(&env.mem, address_ptr.to_bits(), 4) || flags & !SUPPORTED_FLAGS != 0 {
        return KERN_INVALID_ARGUMENT;
    }
    let requested = if size == 0 || flags & VM_FLAGS_ANYWHERE != 0 {
        0
    } else {
        env.mem.read(address_ptr) & !PAGE_SIZE_ALIGN_MASK
    };
    map_anonymous(env, address_ptr, requested, size, 0, flags)
}

fn map_anonymous(
    env: &mut Environment,
    address_ptr: MutPtr<mach_vm_address_t>,
    requested: mach_vm_address_t,
    size: mach_vm_size_t,
    mask: mach_vm_address_t,
    flags: i32,
) -> kern_return_t {
    let address = match anonymous_mapping(env, requested, size, mask, flags) {
        Ok(address) => address,
        Err(error) => return error,
    };
    env.mem.write(address_ptr, address);
    KERN_SUCCESS
}

/// Foundation requests the same mappings without a guest output parameter.
pub(crate) fn allocate_pages(env: &mut Environment, size: u32) -> Result<u32, kern_return_t> {
    anonymous_mapping(env, 0, size, 0, VM_FLAGS_ANYWHERE)
}

fn anonymous_mapping(
    env: &mut Environment,
    requested: mach_vm_address_t,
    size: mach_vm_size_t,
    mask: mach_vm_address_t,
    flags: i32,
) -> Result<mach_vm_address_t, kern_return_t> {
    if size == 0 {
        return Ok(0);
    }
    let size = size
        .checked_next_multiple_of(PAGE_SIZE)
        .ok_or(KERN_INVALID_ARGUMENT)?;
    let address = remap_destination(env, requested, size, mask, flags)?;
    if flags & VM_FLAGS_ANYWHERE == 0 {
        // Existing pages reused for a fixed mapping can still contain data.
        env.mem.bytes_at_mut(Ptr::from_bits(address), size).fill(0);
    }
    if flags & VM_FLAGS_OVERWRITE != 0 {
        env.cpu.invalidate_cache_range(address, size);
    }
    crate::mem::note_allocation_site(env.cpu.regs()[crate::cpu::Cpu::LR], size);
    Ok(address)
}

/// Map anonymous zero-filled pages or pages from a named memory entry.
/// The offset is relative to the object, including when it is zero.
/// As in vm_remap, copies are eager and shared writes are not emulated.
/// https://github.com/apple-oss-distributions/xnu/blob/xnu-2422.115.4/osfmk/vm/vm_map.c#L2370-L2454
#[allow(clippy::too_many_arguments)]
fn vm_map(
    env: &mut Environment,
    target_task: vm_map_t,
    address_ptr: MutPtr<mach_vm_address_t>,
    size: mach_vm_size_t,
    mask: mach_vm_address_t,
    flags: i32,
    object: mach_port_t,
    offset: mach_vm_address_t,
    _copy: i32,
    cur_protection: vm_prot_t,
    max_protection: vm_prot_t,
    inheritance: vm_inherit_t,
) -> kern_return_t {
    if target_task != MACH_TASK_SELF {
        return KERN_INVALID_TASK;
    }
    let protection = cur_protection | max_protection;
    if !guest_range_is_valid(&env.mem, address_ptr.to_bits(), 4)
        || flags & !SUPPORTED_FLAGS != 0
        || protection & !VM_PROT_ALL != 0
        || inheritance > 2
    {
        return KERN_INVALID_ARGUMENT;
    }
    let Some(rounded_size) = size
        .checked_next_multiple_of(PAGE_SIZE)
        .filter(|&size| size != 0)
    else {
        return KERN_INVALID_ARGUMENT;
    };
    let requested = env.mem.read(address_ptr) & !PAGE_SIZE_ALIGN_MASK;
    if object == MACH_PORT_NULL {
        return map_anonymous(env, address_ptr, requested, rounded_size, mask, flags);
    }
    // Validate the entire source before changing the target reservation.
    let Some(entry) = env
        .libc_state
        .mach_ports
        .ports
        .get(&object)
        .and_then(|port| port.memory_entry.as_ref())
    else {
        return KERN_INVALID_ARGUMENT;
    };
    let source = match entry.source(offset, rounded_size, protection) {
        Ok(base) => base,
        Err(error) => return error,
    };
    let address = match remap_destination(env, requested, rounded_size, mask, flags) {
        Ok(address) => address,
        Err(error) => return error,
    };
    let entry = env.libc_state.mach_ports.ports[&object]
        .memory_entry
        .as_ref()
        .unwrap();
    for i in (0..rounded_size).step_by(PAGE_SIZE as usize) {
        let dst = Ptr::from_bits(address + i);
        if let Some(bytes) = entry.saved.get(&(source + i)) {
            env.mem.bytes_at_mut(dst, PAGE_SIZE).copy_from_slice(bytes);
        } else {
            env.mem
                .memmove(dst.cast_void(), Ptr::from_bits(source + i), PAGE_SIZE);
        }
    }
    env.cpu.invalidate_cache_range(address, rounded_size);
    crate::mem::note_allocation_site(env.cpu.regs()[crate::cpu::Cpu::LR], rounded_size);
    env.mem.write(address_ptr, address);
    KERN_SUCCESS
}

pub(crate) fn vm_deallocate(
    env: &mut Environment,
    target_task: vm_map_t,
    address: mach_vm_address_t,
    size: mach_vm_size_t,
) -> kern_return_t {
    if target_task != MACH_TASK_SELF {
        return KERN_INVALID_TASK;
    }
    if size == 0 {
        return KERN_SUCCESS;
    }

    // Release all pages touched by the range, including a partial final page.
    // https://github.com/apple-oss-distributions/xnu/blob/xnu-2422.115.4/osfmk/vm/vm_user.c#L295-L311
    let start = address & !PAGE_SIZE_ALIGN_MASK;
    let Some(end) = address
        .checked_add(size)
        .and_then(|n| n.checked_next_multiple_of(PAGE_SIZE))
    else {
        return KERN_INVALID_ADDRESS;
    };
    let allocations = &mut env.libc_state.mach_vm.allocations;
    let Some((&base, region)) = allocations.range_mut(..=start).next_back() else {
        return KERN_INVALID_ADDRESS;
    };
    let region_end = base.saturating_add(region.size);
    if start >= region_end {
        return KERN_INVALID_ADDRESS;
    }
    let end = end.min(region_end);
    let complete = region.release(base, start, end);
    preserve_entry_pages(&env.mem, &mut env.libc_state.mach_ports, start, end);

    if complete {
        env.mem.free(Ptr::from_bits(base));
        env.libc_state.mach_vm.allocations.remove(&base);
    }

    KERN_SUCCESS
}

/// Whether a non-empty guest range lies outside the reserved null segment and
/// entirely within the 32-bit guest address space.
pub(super) fn guest_range_is_valid(
    mem: &Mem,
    address: mach_vm_address_t,
    size: mach_vm_size_t,
) -> bool {
    if size == 0 {
        return true;
    }

    let start = u64::from(address);
    let end = start + u64::from(size);
    start != 0 && start >= u64::from(mem.null_segment_size()) && end <= (1_u64 << 32)
}

/// Implementation shared with unit tests, which can exercise guest-memory
/// behavior without constructing a full emulator environment.
fn vm_read_overwrite_in_memory(
    mem: &mut Mem,
    target_task: vm_map_t,
    address: mach_vm_address_t,
    size: mach_vm_size_t,
    data: mach_vm_address_t,
    outsize: MutPtr<mach_vm_size_t>,
) -> kern_return_t {
    if target_task != MACH_TASK_SELF {
        log!(
            "Warning: vm_read_overwrite: unsupported task port {:#x}; returning KERN_INVALID_TASK.",
            target_task
        );
        return KERN_INVALID_TASK;
    }
    if outsize.is_null() {
        log!("Warning: vm_read_overwrite: null outsize pointer; returning KERN_INVALID_ARGUMENT.");
        return KERN_INVALID_ARGUMENT;
    }
    let outsize_size = std::mem::size_of::<mach_vm_size_t>() as u32;
    if !guest_range_is_valid(mem, outsize.to_bits(), outsize_size) {
        log!(
            "Warning: vm_read_overwrite: invalid outsize pointer {:?}; returning KERN_INVALID_ADDRESS.",
            outsize
        );
        return KERN_INVALID_ADDRESS;
    }

    // Mem::memmove intentionally refuses sizes that look like a negative
    // 32-bit value; keep this Mach entry point from reporting success for a
    // copy that the memory layer would silently skip.
    if size >= 0x8000_0000 {
        log!(
            "Warning: vm_read_overwrite: unreasonable copy size {:#x}; returning KERN_INVALID_ARGUMENT.",
            size
        );
        return KERN_INVALID_ARGUMENT;
    }
    if !guest_range_is_valid(mem, address, size) || !guest_range_is_valid(mem, data, size) {
        log!(
            "Warning: vm_read_overwrite: invalid source/destination range (src={:#x}, dst={:#x}, size={:#x}); returning KERN_INVALID_ADDRESS.",
            address,
            data,
            size
        );
        return KERN_INVALID_ADDRESS;
    }

    // A process has one flat guest address space here, and vm_read_overwrite
    // reads from and writes to that same space. Use memmove semantics so
    // overlapping source/destination ranges behave correctly.
    let source: ConstPtr<u8> = Ptr::from_bits(address);
    let destination: MutPtr<u8> = Ptr::from_bits(data);
    mem.memmove(destination.cast_void(), source.cast_void(), size);
    mem.write(outsize, size);
    KERN_SUCCESS
}

/// `kern_return_t vm_read_overwrite(vm_map_t target_task, vm_address_t address,
/// vm_size_t size, vm_address_t data, vm_size_t *outsize)`
///
/// Copy bytes from the specified task into the caller-provided buffer without
/// allocating a new VM region. touchHLE has one guest address space, so only
/// `MACH_TASK_SELF` is supported.
fn vm_read_overwrite(
    env: &mut Environment,
    target_task: vm_map_t,
    address: mach_vm_address_t,
    size: mach_vm_size_t,
    data: mach_vm_address_t,
    outsize: MutPtr<mach_vm_size_t>,
) -> kern_return_t {
    vm_read_overwrite_in_memory(&mut env.mem, target_task, address, size, data, outsize)
}

/// `kern_return_t vm_remap(vm_map_t target_task, vm_address_t *target_address,
/// vm_size_t size, vm_address_t mask, int flags, vm_map_t src_task,
/// vm_address_t src_address, boolean_t copy, vm_prot_t *cur_protection,
/// vm_prot_t *max_protection, vm_inherit_t inheritance)`
///
/// Real Mach `vm_remap` maps the physical pages backing a region of one task's
/// address space into another (or the same) task, optionally sharing them.
/// Fixed mappings must occupy the requested address, including holes released
/// inside an allocation. Mono places a template code page immediately after
/// its data page and uses PC-relative loads to access that data.
/// Page contents are copied; writes shared between mappings remain unsupported.
/// https://github.com/apple-oss-distributions/xnu/blob/xnu-2050.18.24/osfmk/vm/vm_user.c
/// https://github.com/mono/mono/blob/mono-3.4.0/mono/mini/aot-runtime.c
#[allow(clippy::too_many_arguments)]
fn vm_remap(
    env: &mut Environment,
    target_task: vm_map_t,
    target_address: MutPtr<mach_vm_address_t>,
    size: mach_vm_size_t,
    mask: mach_vm_address_t,
    flags: i32,
    src_task: vm_map_t,
    src_address: mach_vm_address_t,
    copy: i32,
    cur_protection: MutPtr<vm_prot_t>,
    max_protection: MutPtr<vm_prot_t>,
    inheritance: vm_inherit_t,
) -> kern_return_t {
    if target_task != MACH_TASK_SELF || src_task != MACH_TASK_SELF {
        return KERN_INVALID_TASK;
    }
    if target_address.is_null()
        || flags & !(VM_FLAGS_ANYWHERE | VM_FLAGS_OVERWRITE) != 0
        || inheritance > 2
    {
        return KERN_INVALID_ARGUMENT;
    }
    // Mem::memmove rejects lengths with the sign bit set.
    let Some(new_size) = size
        .checked_next_multiple_of(PAGE_SIZE)
        .filter(|&size| size != 0 && size < 0x8000_0000)
    else {
        return KERN_INVALID_ARGUMENT;
    };
    let source = src_address & !PAGE_SIZE_ALIGN_MASK;
    if !guest_range_is_valid(&env.mem, source, new_size) {
        return KERN_INVALID_ADDRESS;
    }
    let requested = env.mem.read(target_address) & !PAGE_SIZE_ALIGN_MASK;
    let address = match remap_destination(env, requested, new_size, mask, flags) {
        Ok(address) => address,
        Err(error) => return error,
    };

    log_dbg!("vm_remap(src={source:#x}, size={new_size:#x}, copy={copy}) => {address:#x}");
    assert!(address & PAGE_SIZE_ALIGN_MASK == 0);

    // Copy the source region's bytes so the new mapping reads back the same
    // data. We copy the page-rounded length so the trailing partial page is
    // also valid.
    env.mem
        .memmove(Ptr::from_bits(address), Ptr::from_bits(source), new_size);
    env.cpu.invalidate_cache_range(address, new_size);

    env.mem.write(target_address, address);
    if !cur_protection.is_null() {
        env.mem.write(cur_protection, VM_PROT_ALL);
    }
    if !max_protection.is_null() {
        env.mem.write(max_protection, VM_PROT_ALL);
    }

    KERN_SUCCESS
}

/// Claim the target pages, refusing a collision instead of moving a fixed map.
fn remap_destination(
    env: &mut Environment,
    requested: mach_vm_address_t,
    size: mach_vm_size_t,
    mask: mach_vm_address_t,
    flags: i32,
) -> Result<mach_vm_address_t, kern_return_t> {
    let mem = &mut env.mem;
    let state = &mut env.libc_state.mach_vm;
    if flags & VM_FLAGS_ANYWHERE == 0 {
        let end = requested.checked_add(size).ok_or(KERN_INVALID_ADDRESS)?;
        if !guest_range_is_valid(mem, requested, size) {
            return Err(KERN_INVALID_ADDRESS);
        }
        if requested & mask != 0 {
            return Err(KERN_NO_SPACE);
        }
        if let Some((&base, region)) = state.allocations.range_mut(..=requested).next_back() {
            let overwrite = flags & VM_FLAGS_OVERWRITE != 0;
            if end <= base.saturating_add(region.size) && region.reclaim(requested, end, overwrite)
            {
                if overwrite {
                    preserve_entry_pages(mem, &mut env.libc_state.mach_ports, requested, end);
                }
                return Ok(requested);
            }
        }
        if !mem.alloc_fixed(requested, size) {
            return Err(KERN_NO_SPACE);
        }
        state.allocations.insert(
            requested,
            VmRegion {
                size,
                released: Vec::new(),
            },
        );
        return Ok(requested);
    }
    let allocated = if requested == 0 && mask == 0 {
        mem.alloc(size)
    } else {
        mem.alloc_aligned(size, mask, requested)
    };
    let address = allocated.to_bits();
    if address == 0 {
        return Err(KERN_NO_SPACE);
    }
    state.allocations.insert(
        address,
        VmRegion {
            size,
            released: Vec::new(),
        },
    );
    Ok(address)
}

fn vm_purgable_control(
    _env: &mut Environment,
    target_task: vm_map_t,
    address: mach_vm_address_t,
    control: vm_purgable_t,
    state: MutPtr<vm_purgable_t>,
) -> kern_return_t {
    assert_eq!(target_task, MACH_TASK_SELF);
    log!("TODO: vm_purgable_control({target_task:#x}, {address:#x}, {control:#x}, {state:?})");
    KERN_SUCCESS
}

/// `kern_return_t vm_protect(vm_map_t target_task, vm_address_t address,
/// vm_size_t size, boolean_t set_maximum, vm_prot_t new_protection)`
///
/// Guest memory has no per-page protection enforcement, so this is a no-op
/// that reports success (a real kernel would return KERN_INVALID_ADDRESS for
/// unmapped ranges; callers like Chrome's sandbox setup ignore the result).
fn vm_protect(
    _env: &mut Environment,
    target_task: vm_map_t,
    address: mach_vm_address_t,
    size: mach_vm_size_t,
    set_maximum: i32,
    new_protection: vm_prot_t,
) -> kern_return_t {
    if target_task != MACH_TASK_SELF {
        return KERN_INVALID_ADDRESS;
    }
    log_dbg!(
        "vm_protect({:#x}, {:#x}, set_max={}, prot={:#x}) accepted (no-op)",
        address,
        size,
        set_maximum != 0,
        new_protection
    );
    KERN_SUCCESS
}

#[repr(C)]
#[derive(Clone, Copy)]
struct vm_region_basic_info_data_t {
    protection: vm_prot_t,
    max_protection: vm_prot_t,
    inheritance: vm_inherit_t,
    reserved: u32,
    offset: u32,
}
unsafe impl SafeRead for vm_region_basic_info_data_t {}


/// `kern_return_t vm_region_recurse(vm_map_t target_task,
/// vm_address_t *address, vm_size_t *size, uint32_t *nesting_depth,
/// vm_region_recurse_info_t info, mach_msg_type_number_t *info_count)`
///
/// Reports tracked heap regions. Apps like Chrome use this to probe mappings
/// and tolerate failure, but returning success for tracked regions is closer
/// to a real kernel.
fn vm_region_recurse(
    env: &mut Environment,
    target_task: vm_map_t,
    address_ptr: MutPtr<mach_vm_address_t>,
    size_ptr: MutPtr<mach_vm_size_t>,
    nesting_depth_ptr: MutPtr<u32>,
    info_ptr: MutPtr<u8>,
    info_count_ptr: MutPtr<u32>,
) -> kern_return_t {
    if target_task != MACH_TASK_SELF || address_ptr.is_null() || size_ptr.is_null() {
        return KERN_INVALID_ADDRESS;
    }
    let address = env.mem.read(address_ptr);
    let Some(tracked) = env.libc_state.mach_vm.allocations.get(&address) else {
        log_dbg!(
            "vm_region_recurse({:#x}): untracked region; returning KERN_INVALID_ADDRESS",
            address
        );
        return KERN_INVALID_ADDRESS;
    };
    env.mem.write(size_ptr, tracked.size);
    if !nesting_depth_ptr.is_null() {
        env.mem.write(nesting_depth_ptr, 0);
    }
    if !info_ptr.is_null() && !info_count_ptr.is_null() {
        let info_count = env.mem.read(info_count_ptr);
        if info_count >= 9 {
            // vm_region_basic_info_data_t: five u32 fields in our layout
            let info: MutPtr<vm_region_basic_info_data_t> = Ptr::from_bits(info_ptr.to_bits());
            env.mem.write(
                info,
                vm_region_basic_info_data_t {
                    protection: VM_PROT_READ | VM_PROT_WRITE,
                    max_protection: VM_PROT_READ | VM_PROT_WRITE | VM_PROT_EXECUTE,
                    inheritance: 1, // VM_INHERIT_COPY
                    reserved: 0,
                    offset: 0,
                },
            );
        }
    }
    KERN_SUCCESS
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(mach_make_memory_entry_64(_, _, _, _, _, _)),
    export_c_func!(vm_allocate(_, _, _, _)),
    export_c_func!(vm_map(_, _, _, _, _, _, _, _, _, _, _)),
    export_c_func!(vm_deallocate(_, _, _)),
    export_c_func!(vm_read_overwrite(_, _, _, _, _)),
    export_c_func!(vm_remap(_, _, _, _, _, _, _, _, _, _, _)),
    export_c_func!(vm_purgable_control(_, _, _, _)),
    export_c_func!(vm_protect(_, _, _, _, _)),
    export_c_func!(vm_region_recurse(_, _, _, _, _, _)),
];

#[cfg(test)]
mod vm_read_overwrite_tests {
    use super::*;

    fn new_test_mem() -> Mem {
        let mut mem = Mem::new();
        mem.set_null_segment_size(PAGE_SIZE);
        mem
    }

    #[test]
    fn vm_read_overwrite_copies_bytes_and_reports_the_count() {
        let mut mem = new_test_mem();
        let source: MutPtr<u8> = mem.alloc(4).cast();
        let destination: MutPtr<u8> = mem.alloc(4).cast();
        let outsize: MutPtr<mach_vm_size_t> = mem.alloc(4).cast();
        mem.bytes_at_mut(source, 4).copy_from_slice(&[0x11, 0x22, 0x33, 0x44]);

        assert_eq!(
            vm_read_overwrite_in_memory(
                &mut mem,
                MACH_TASK_SELF,
                source.to_bits(),
                4,
                destination.to_bits(),
                outsize,
            ),
            KERN_SUCCESS
        );
        assert_eq!(mem.bytes_at(destination.cast_const(), 4), &[0x11, 0x22, 0x33, 0x44]);
        assert_eq!(mem.read(outsize), 4);
    }

    #[test]
    fn vm_read_overwrite_supports_overlapping_ranges() {
        let mut mem = new_test_mem();
        let buffer: MutPtr<u8> = mem.alloc(8).cast();
        let outsize: MutPtr<mach_vm_size_t> = mem.alloc(4).cast();
        mem.bytes_at_mut(buffer, 6).copy_from_slice(&[1, 2, 3, 4, 5, 6]);

        assert_eq!(
            vm_read_overwrite_in_memory(
                &mut mem,
                MACH_TASK_SELF,
                buffer.to_bits(),
                4,
                (buffer + 1).to_bits(),
                outsize,
            ),
            KERN_SUCCESS
        );
        assert_eq!(mem.bytes_at(buffer.cast_const(), 6), &[1, 1, 2, 3, 4, 6]);
        assert_eq!(mem.read(outsize), 4);
    }

    #[test]
    fn vm_read_overwrite_rejects_bad_task_and_wrapping_ranges() {
        let mut mem = new_test_mem();
        let source: MutPtr<u8> = mem.alloc(4).cast();
        let destination: MutPtr<u8> = mem.alloc(4).cast();
        let outsize: MutPtr<mach_vm_size_t> = mem.alloc(4).cast();
        mem.bytes_at_mut(source, 4).copy_from_slice(&[1, 2, 3, 4]);
        mem.bytes_at_mut(destination, 4).fill(0xAA);
        mem.write(outsize, 0x1234);

        assert_eq!(
            vm_read_overwrite_in_memory(
                &mut mem,
                MACH_TASK_SELF + 1,
                source.to_bits(),
                4,
                destination.to_bits(),
                outsize,
            ),
            KERN_INVALID_TASK
        );
        assert_eq!(mem.read(outsize), 0x1234);

        assert_eq!(
            vm_read_overwrite_in_memory(
                &mut mem,
                MACH_TASK_SELF,
                0xFFFF_FFFC,
                8,
                destination.to_bits(),
                outsize,
            ),
            KERN_INVALID_ADDRESS
        );
        assert_eq!(mem.bytes_at(destination.cast_const(), 4), &[0xAA; 4]);
        assert_eq!(mem.read(outsize), 0x1234);
    }

    #[test]
    fn vm_read_overwrite_allows_zero_length_with_null_data_pointers() {
        let mut mem = new_test_mem();
        let outsize: MutPtr<mach_vm_size_t> = mem.alloc(4).cast();
        mem.write(outsize, 1);

        assert_eq!(
            vm_read_overwrite_in_memory(&mut mem, MACH_TASK_SELF, 0, 0, 0, outsize),
            KERN_SUCCESS
        );
        assert_eq!(mem.read(outsize), 0);
    }
}
