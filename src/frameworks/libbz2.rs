use crate::dyld::{export_c_func, FunctionExports, HostDylib};
use crate::mem::{ConstPtr, MutPtr};
use crate::Environment;
use bzip2::Decompress;
use std::collections::HashMap;

const BZ_OK: i32 = 0;
const BZ_RUN_OK: i32 = 1;
const BZ_FLUSH_OK: i32 = 2;
const BZ_FINISH_OK: i32 = 3;
const BZ_STREAM_END: i32 = 4;
const BZ_PARAM_ERROR: i32 = -2;
const BZ_MEM_ERROR: i32 = -3;
const BZ_DATA_ERROR: i32 = -4;
const BZ_UNEXPECTED_EOF: i32 = -7;
const BZ_OUTBUFF_FULL: i32 = -8;

#[derive(Default)]
pub(super) struct State {
    decompressors: HashMap<u32, Decompress>,
}

#[allow(non_snake_case)]
pub fn BZ2_bzDecompressInit(
    env: &mut Environment,
    strm_ptr: u32,
    _verbosity: i32,
    small: i32,
) -> i32 {
    if strm_ptr == 0 {
        return BZ_PARAM_ERROR;
    }

    let map = &mut env.framework_state.libbz2.decompressors;
    map.insert(strm_ptr, Decompress::new(small != 0));
    for offset in [8, 12, 24, 28] {
        env.mem.write(MutPtr::<u32>::from_bits(strm_ptr + offset), 0);
    }

    BZ_OK
}

#[allow(non_snake_case)]
pub fn BZ2_bzDecompress(env: &mut Environment, strm_ptr: u32) -> i32 {
    if strm_ptr == 0 {
        return BZ_PARAM_ERROR;
    }

    let map = &mut env.framework_state.libbz2.decompressors;
    let decompressor = match map.get_mut(&strm_ptr) {
        Some(d) => d,
        None => return BZ_PARAM_ERROR,
    };

    let next_in_ptr: u32 = env.mem.read(ConstPtr::<u32>::from_bits(strm_ptr));
    let avail_in: u32 = env.mem.read(ConstPtr::<u32>::from_bits(strm_ptr + 4));
    let next_out_ptr: u32 = env.mem.read(ConstPtr::<u32>::from_bits(strm_ptr + 16));
    let avail_out: u32 = env.mem.read(ConstPtr::<u32>::from_bits(strm_ptr + 20));

    // Release the input borrow before taking a mutable output slice.
    let in_buf = env
        .mem
        .bytes_at(ConstPtr::<u8>::from_bits(next_in_ptr), avail_in)
        .to_vec();

    let out_buf = env
        .mem
        .bytes_at_mut(MutPtr::<u8>::from_bits(next_out_ptr), avail_out);

    let before_in = decompressor.total_in();
    let before_out = decompressor.total_out();

    let status = match decompressor.decompress(&in_buf, out_buf) {
        Ok(bzip2::Status::Ok) => BZ_OK,
        Ok(bzip2::Status::RunOk) => BZ_RUN_OK,
        Ok(bzip2::Status::FlushOk) => BZ_FLUSH_OK,
        Ok(bzip2::Status::FinishOk) => BZ_FINISH_OK,
        Ok(bzip2::Status::StreamEnd) => BZ_STREAM_END,
        Ok(bzip2::Status::MemNeeded) => return BZ_MEM_ERROR,
        Err(_) => return BZ_DATA_ERROR,
    };

    let consumed_in = (decompressor.total_in() - before_in) as u32;
    let produced_out = (decompressor.total_out() - before_out) as u32;

    env.mem.write(
        MutPtr::<u32>::from_bits(strm_ptr),
        next_in_ptr + consumed_in,
    );
    env.mem.write(
        MutPtr::<u32>::from_bits(strm_ptr + 4),
        avail_in - consumed_in,
    );
    env.mem.write(
        MutPtr::<u32>::from_bits(strm_ptr + 16),
        next_out_ptr + produced_out,
    );
    env.mem.write(
        MutPtr::<u32>::from_bits(strm_ptr + 20),
        avail_out - produced_out,
    );

    for (offset, total) in [(8, decompressor.total_in()), (24, decompressor.total_out())] {
        env.mem.write(MutPtr::<u32>::from_bits(strm_ptr + offset), total as u32);
        env.mem.write(MutPtr::<u32>::from_bits(strm_ptr + offset + 4), (total >> 32) as u32);
    }

    status
}

#[allow(non_snake_case)]
pub fn BZ2_bzDecompressEnd(env: &mut Environment, strm_ptr: u32) -> i32 {
    let map = &mut env.framework_state.libbz2.decompressors;
    if map.remove(&strm_ptr).is_some() {
        BZ_OK
    } else {
        BZ_PARAM_ERROR
    }
}

#[allow(non_snake_case)]
pub fn BZ2_bzBuffToBuffDecompress(
    env: &mut Environment,
    dest: u32,
    dest_len_ptr: u32,
    source: u32,
    source_len: u32,
    small: i32,
    _verbosity: i32,
) -> i32 {
    if dest == 0 || dest_len_ptr == 0 || source == 0 || !(0..=1).contains(&small) {
        return BZ_PARAM_ERROR;
    }
    let dest_len: u32 = env.mem.read(ConstPtr::<u32>::from_bits(dest_len_ptr));

    // Release the input borrow before taking a mutable output slice.
    let in_buf = env
        .mem
        .bytes_at(ConstPtr::<u8>::from_bits(source), source_len)
        .to_vec();
    let out_buf = env
        .mem
        .bytes_at_mut(MutPtr::<u8>::from_bits(dest), dest_len);

    let mut decompressor = Decompress::new(small != 0);
    loop {
        let in_pos = (decompressor.total_in() as usize).min(in_buf.len());
        let out_pos = (decompressor.total_out() as usize).min(out_buf.len());
        let before_in = decompressor.total_in();
        let before_out = decompressor.total_out();

        match decompressor.decompress(&in_buf[in_pos..], &mut out_buf[out_pos..]) {
            Ok(bzip2::Status::StreamEnd) => {
                let produced = decompressor.total_out() as u32;
                env.mem
                    .write(MutPtr::<u32>::from_bits(dest_len_ptr), produced);
                return BZ_OK;
            }
            Ok(bzip2::Status::MemNeeded) => return BZ_MEM_ERROR,
            Ok(bzip2::Status::Ok) => {
                if decompressor.total_out() >= u64::from(dest_len) {
                    return BZ_OUTBUFF_FULL;
                }
                if decompressor.total_in() == before_in && decompressor.total_out() == before_out {
                    return BZ_UNEXPECTED_EOF;
                }
            }
            _ => return BZ_DATA_ERROR,
        }
    }
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(BZ2_bzDecompressInit(_, _, _)),
    export_c_func!(BZ2_bzDecompress(_)),
    export_c_func!(BZ2_bzDecompressEnd(_)),
    export_c_func!(BZ2_bzBuffToBuffDecompress(_, _, _, _, _, _)),
];

pub const DYLIB: HostDylib = HostDylib {
    path: "/usr/lib/libbz2.1.0.dylib",
    aliases: &["/usr/lib/libbz2.dylib"],
    class_exports: &[],
    constant_exports: &[],
    function_exports: &[FUNCTIONS],
};
