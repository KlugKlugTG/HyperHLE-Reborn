#!/usr/bin/env python3
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Build a minimal arm64 Mach-O executable for the HyperHLE arm64 runtime.

The emulator's arm64 support cannot run an iOS app yet: there is no dyld, no
Objective-C runtime and no frameworks for 64-bit guests. What it *can* do is
load a standalone arm64 Mach-O, place it in memory, and run it, which is the
first thing worth testing and the thing every later piece is built on.

This script produces exactly such a file: an `MH_EXECUTE` image with `__TEXT`
and `__DATA`, an `LC_MAIN` entry point, and a hand-assembled `main` that calls
`write(1, "hello from arm64\\n", 18)` and then `exit(0)` through the Darwin
AArch64 system call convention (call number in `x16`, `svc #0x80`).

Usage:

    dev-scripts/make-arm64-test-image.py /tmp/hello-arm64
    cargo run --features aarch64 -- --arm64-image /tmp/hello-arm64

The layout is deliberately the one a real iOS binary uses: `__TEXT` at
`0x1_0000_0000`, 16 KiB segment alignment, `__DATA` after it. The runtime has
to slide the image into its own 4 GiB window, so this doubles as a test of the
rebasing path.

Mach-O reference: <mach-o/loader.h>, and Apple's "Mach-O Programming Topics".
AArch64 instruction encodings: ARM Architecture Reference Manual, C4.
"""

import argparse
import struct
import sys

# Pages: iOS arm64 binaries are built with 16 KiB pages, and dyld requires
# each segment's virtual address to be congruent with its file offset modulo
# that page size.
IOS_PAGE_SIZE = 0x4000

VM_PROT_READ = 1
VM_PROT_WRITE = 2
VM_PROT_EXECUTE = 4

MH_MAGIC_64 = 0xFEEDFACF
CPU_TYPE_ARM64 = 0x0100000C
CPU_SUBTYPE_ARM64_ALL = 0
MH_EXECUTE = 2

LC_SEGMENT_64 = 0x19
LC_MAIN = 0x80000028
LC_DYLD_INFO_ONLY = 0x80000022

MH_NOUNDEFS = 0x1

PREFFERED_TEXT_ADDRESS = 0x1_0000_0000


def movz(rd, imm16):
    """MOVZ Xd, #imm16, LSL #0"""
    assert 0 <= imm16 <= 0xFFFF
    return 0xD2800000 | (imm16 << 5) | rd


def adrp(rd, page_delta_pages):
    """ADRP Xd, #(pc_page + delta)"""
    imm = page_delta_pages & 0x1FFFFF
    immlo = imm & 0x3
    immhi = (imm >> 2) & 0x7FFFF
    return 0x90000000 | (immlo << 29) | (immhi << 5) | rd


def add_imm12(rd, rn, imm12):
    """ADD Xd, Xn, #imm12"""
    assert 0 <= imm12 <= 0xFFF
    return 0x91000000 | (imm12 << 10) | (rn << 5) | rd


def svc(imm16=0x80):
    """SVC #imm16"""
    return 0xD4000001 | (imm16 << 5)


def program(code_address, message_address, message_length):
    """Assemble `main`.

    Darwin AArch64 system calls put the call number in `x16` and always use
    `svc #0x80`, unlike AArch32 where the number is in `r12`. See XNU's
    `bsd/dev/arm64/systemcalls.c`.
    """
    assert (code_address >> 12) == (message_address >> 12), (
        "this program assumes the string shares a page with the code"
    )
    page_delta = (message_address >> 12) - (code_address >> 12)
    offset_in_page = message_address & 0xFFF
    words = [
        movz(16, 4),                       # x16 = SYS_write
        movz(0, 1),                        # x0 = STDOUT_FILENO
        adrp(1, page_delta),               # x1 = page(message)
        add_imm12(1, 1, offset_in_page),   # x1 = message
        movz(2, message_length),           # x2 = length
        svc(),                             # write(1, message, length)
        movz(16, 1),                       # x16 = SYS_exit
        movz(0, 0),                        # x0 = EXIT_SUCCESS
        svc(),                             # exit(0)
    ]
    return b"".join(struct.pack("<I", word) for word in words)


def segment_command(name, vmaddr, vmsize, fileoff, filesize, initprot, sections):
    """Encode one LC_SEGMENT_64 (and its sections)."""
    sectname_size = 16
    section_size = 80
    cmdsize = 72 + section_size * len(sections)
    encoded = struct.pack(
        "<II16sQQQQiiII",
        LC_SEGMENT_64,
        cmdsize,
        name.encode().ljust(16, b"\0"),
        vmaddr,
        vmsize,
        fileoff,
        filesize,
        initprot,
        initprot,
        len(sections),
        0,
    )
    for sectname, segname, addr, size, offset, flags in sections:
        encoded += struct.pack(
            "<16s16sQQIIIIIIII",
            sectname.encode().ljust(16, b"\0"),
            segname.encode().ljust(16, b"\0"),
            addr,
            size,
            offset,
            4,  # align, log2
            0,  # reloff
            0,  # nreloc
            flags,
            0,  # reserved1
            0,  # reserved2
            0,  # reserved3
        )
    return encoded


def build(message=b"hello from arm64\n"):
    header_size = 32
    # Two segments with one section each, plus LC_MAIN and LC_DYLD_INFO_ONLY.
    commands_size = (72 + 80) * 2 + 24 + 48
    code_offset = 0x1000
    assert header_size + commands_size <= code_offset

    message_offset = code_offset + 0x100
    text_file_size = IOS_PAGE_SIZE
    data_offset = IOS_PAGE_SIZE

    code_address = PREFFERED_TEXT_ADDRESS + code_offset
    message_address = PREFFERED_TEXT_ADDRESS + message_offset
    code = program(code_address, message_address, len(message))

    text = bytearray(text_file_size)
    text[code_offset : code_offset + len(code)] = code
    text[message_offset : message_offset + len(message)] = message

    # __DATA exists so the loader's multi-segment path and its zero-fill path
    # are both exercised: only the first 16 bytes are file-backed.
    data = bytearray(IOS_PAGE_SIZE)
    data[0:16] = b"hyperhle-arm64!!"

    # __PAGEZERO is what makes a NULL dereference fault on a real device. The
    # loader must skip it rather than try to map 4 GiB.
    pagezero = segment_command(
        "__PAGEZERO", 0, PREFFERED_TEXT_ADDRESS, 0, 0, 0, []
    )
    text_command = segment_command(
        "__TEXT",
        PREFFERED_TEXT_ADDRESS,
        IOS_PAGE_SIZE,
        0,
        IOS_PAGE_SIZE,
        VM_PROT_READ | VM_PROT_EXECUTE,
        [
            (
                "__text",
                "__TEXT",
                code_address,
                len(code),
                code_offset,
                0x80000400,  # S_ATTR_PURE_INSTRUCTIONS | S_ATTR_SOME_INSTRUCTIONS
            ),
            ("__cstring", "__TEXT", message_address, len(message), message_offset, 2),
        ],
    )
    data_segment_address = PREFFERED_TEXT_ADDRESS + IOS_PAGE_SIZE
    data_command = segment_command(
        "__DATA",
        data_segment_address,
        IOS_PAGE_SIZE,
        data_offset,
        IOS_PAGE_SIZE,
        VM_PROT_READ | VM_PROT_WRITE,
        [("__data", "__DATA", data_segment_address, 16, data_offset, 0)],
    )
    main_command = struct.pack(
        "<IIQQ", LC_MAIN, 24, code_offset, 0
    )
    # An all-zero LC_DYLD_INFO_ONLY is valid and means "nothing to rebase or
    # bind", which is true for a position-independent image with no pointers.
    dyld_info_command = struct.pack("<II10I", LC_DYLD_INFO_ONLY, 48, *([0] * 10))

    commands = pagezero + text_command + data_command + main_command + dyld_info_command

    header = struct.pack(
        "<IiiIIIII",
        MH_MAGIC_64,
        CPU_TYPE_ARM64,
        CPU_SUBTYPE_ARM64_ALL,
        MH_EXECUTE,
        4,  # ncmds
        len(commands),
        MH_NOUNDEFS,
        0,
    )
    assert len(header) == header_size

    image = bytearray(header + commands)
    image.extend(b"\0" * (code_offset - len(image)))
    image[0:code_offset] = image[0:code_offset]
    image.extend(text[code_offset:])
    assert len(image) == IOS_PAGE_SIZE
    image.extend(data)
    return bytes(image)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "output", help="path to write the Mach-O executable to"
    )
    parser.add_argument(
        "--message",
        default="hello from arm64\n",
        help="text the test program prints (default: %(default)r)",
    )
    args = parser.parse_args()
    message = args.message.encode()
    if len(message) > 0xFFF:
        sys.exit("the message must fit in one page")
    blob = build(message)
    with open(args.output, "wb") as output:
        output.write(blob)
    print(f"wrote {len(blob)} bytes to {args.output}")
    print(f"  __TEXT at {PREFFERED_TEXT_ADDRESS:#x}, entry at "
          f"{PREFFERED_TEXT_ADDRESS + 0x1000:#x}")


if __name__ == "__main__":
    main()
