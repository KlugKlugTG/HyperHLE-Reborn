/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `Accelerate.framework/Accelerate`
//!
//! The Accelerate framework provides high-performance math routines including
//! vDSP (Digital Signal Processing), vImage, BLAS, and LAPACK. Apps that
//! perform audio analysis (e.g. Talking Tom/Lila) use vDSP FFT routines.
//!
//! This implementation provides the vDSP FFT functions that apps commonly
//! call. The FFT is computed using a simple radix-2 Cooley-Tukey algorithm
//! which is correct but not SIMD-optimized (sufficient for emulation).

use crate::dyld::{export_c_func, FunctionExports};
use crate::mem::{guest_size_of, ConstPtr, GuestUSize, MutPtr, MutVoidPtr, Ptr, SafeRead, SafeWrite};
use crate::Environment;

use std::f32::consts::PI;

/// Opaque type representing an FFT setup object.
/// On real iOS this contains precomputed twiddle factors.
/// We store log2n so we know the FFT size.
type FFTSetup = MutVoidPtr;

/// vDSP_Length is typedef'd as `unsigned long` on ARM32 = u32
type vDSP_Length = u32;

/// FFT direction constants
#[allow(non_upper_case_globals)]
const kFFTDirection_Forward: i32 = 1;
#[allow(non_upper_case_globals, dead_code)]
const kFFTDirection_Inverse: i32 = -1;

/// FFT radix constants
#[allow(non_upper_case_globals)]
const kFFTRadix2: i32 = 0;

/// DSPSplitComplex layout in guest memory:
/// struct DSPSplitComplex { float *realp; float *imagp; };
#[repr(C, packed)]
struct GuestDSPSplitComplex {
    realp: MutPtr<f32>,
    imagp: MutPtr<f32>,
}
unsafe impl SafeRead for GuestDSPSplitComplex {}

/// `vDSP_create_fftsetup` — allocate and initialize an FFT weights array.
///
/// Apple docs: Creates an FFT setup structure for use with single-precision
/// FFT functions. The returned object is opaque; we store the log2n in it
/// so we can recover the transform length later.
///
/// Reference: Apple vDSP Reference — vDSP_create_fftsetup
fn vDSP_create_fftsetup(
    env: &mut Environment,
    log2n: vDSP_Length,
    _radix: i32, // kFFTRadix2 = 0
) -> FFTSetup {
    // Allocate a small block to store log2n (4 bytes is enough).
    let ptr = env.mem.alloc(4);
    env.mem.write(ptr.cast::<u32>(), log2n);
    log_dbg!(
        "vDSP_create_fftsetup(log2n={}, radix={}) => {:?}",
        log2n,
        _radix,
        ptr
    );
    ptr
}

/// `vDSP_destroy_fftsetup` — free an FFT setup structure.
fn vDSP_destroy_fftsetup(env: &mut Environment, setup: FFTSetup) {
    if !setup.is_null() {
        log_dbg!("vDSP_destroy_fftsetup({:?})", setup);
        env.mem.free(setup);
    }
}

/// Helper: perform in-place radix-2 FFT on split-complex data.
/// Uses Cooley-Tukey decimation-in-time algorithm.
fn do_fft_split(real: &mut [f32], imag: &mut [f32], n: usize, direction: i32) {
    assert_eq!(real.len(), n);
    assert_eq!(imag.len(), n);

    // Bit-reversal permutation
    let mut j: usize = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            real.swap(i, j);
            imag.swap(i, j);
        }
    }

    // Cooley-Tukey butterfly
    let sign: f32 = if direction == kFFTDirection_Forward {
        -1.0
    } else {
        1.0
    };

    let mut len = 2;
    while len <= n {
        let half = len / 2;
        let angle = sign * 2.0 * PI / (len as f32);
        for i in (0..n).step_by(len) {
            for k in 0..half {
                let theta = angle * (k as f32);
                let (cos_t, sin_t) = (theta.cos(), theta.sin());
                let tr = real[i + k + half] * cos_t - imag[i + k + half] * sin_t;
                let ti = real[i + k + half] * sin_t + imag[i + k + half] * cos_t;
                real[i + k + half] = real[i + k] - tr;
                imag[i + k + half] = imag[i + k] - ti;
                real[i + k] += tr;
                imag[i + k] += ti;
            }
        }
        len <<= 1;
    }
}

/// `vDSP_fft_zip` — in-place single-precision complex FFT.
///
/// Apple docs: Computes an in-place single-precision complex discrete Fourier
/// transform of the specified signal, either forward or inverse.
fn vDSP_fft_zip(
    env: &mut Environment,
    setup: FFTSetup,
    io_data: ConstPtr<GuestDSPSplitComplex>, // *mut DSPSplitComplex
    stride: vDSP_Length,
    log2n: vDSP_Length,
    direction: i32,
) {
    if setup.is_null() || io_data.is_null() {
        log!("vDSP_fft_zip: NULL setup or ioData, returning");
        return;
    }
    let n: usize = 1 << log2n;
    let split: GuestDSPSplitComplex = env.mem.read(io_data);

    // Read data from guest memory
    let mut real_vec = vec![0.0f32; n];
    let mut imag_vec = vec![0.0f32; n];
    let stride_us = stride.max(1) as usize;
    for i in 0..n {
        let offset = (i * stride_us) as GuestUSize;
        real_vec[i] = env.mem.read((split.realp + offset).cast());
        imag_vec[i] = env.mem.read((split.imagp + offset).cast());
    }

    do_fft_split(&mut real_vec, &mut imag_vec, n, direction);

    // Write results back
    for i in 0..n {
        let offset = (i * stride_us) as GuestUSize;
        env.mem.write((split.realp + offset).cast(), real_vec[i]);
        env.mem.write((split.imagp + offset).cast(), imag_vec[i]);
    }
}

/// `vDSP_fft_zrip` — in-place single-precision real FFT (packed format).
///
/// Apple docs: Computes an in-place single-precision real discrete Fourier
/// transform (using a split-complex representation where the even-indexed
/// real elements go to realp and the odd-indexed elements go to imagp).
fn vDSP_fft_zrip(
    env: &mut Environment,
    setup: FFTSetup,
    io_data: ConstPtr<GuestDSPSplitComplex>,
    stride: vDSP_Length,
    log2n: vDSP_Length,
    direction: i32,
) {
    // For real FFTs on packed split-complex, the actual complex FFT
    // length is N/2 where N = 1 << log2n. Apple's packed format stores
    // the real FFT result in N/2 complex bins. We implement this as a
    // complex FFT on the packed data directly (sufficient approximation).
    if setup.is_null() || io_data.is_null() {
        log!("vDSP_fft_zrip: NULL setup or ioData, returning");
        return;
    }
    let n_half: usize = 1 << (log2n.saturating_sub(1));
    let n = n_half.max(1);
    let split: GuestDSPSplitComplex = env.mem.read(io_data);

    let mut real_vec = vec![0.0f32; n];
    let mut imag_vec = vec![0.0f32; n];
    let stride_us = stride.max(1) as usize;
    for i in 0..n {
        let offset = (i * stride_us) as GuestUSize;
        real_vec[i] = env.mem.read((split.realp + offset).cast());
        imag_vec[i] = env.mem.read((split.imagp + offset).cast());
    }

    do_fft_split(&mut real_vec, &mut imag_vec, n, direction);

    for i in 0..n {
        let offset = (i * stride_us) as GuestUSize;
        env.mem.write((split.realp + offset).cast(), real_vec[i]);
        env.mem.write((split.imagp + offset).cast(), imag_vec[i]);
    }
}

/// `vDSP_fft_zop` — out-of-place single-precision complex FFT.
fn vDSP_fft_zop(
    env: &mut Environment,
    setup: FFTSetup,
    in_data: ConstPtr<GuestDSPSplitComplex>,
    in_stride: vDSP_Length,
    out_data: ConstPtr<GuestDSPSplitComplex>,
    out_stride: vDSP_Length,
    log2n: vDSP_Length,
    direction: i32,
) {
    if setup.is_null() || in_data.is_null() || out_data.is_null() {
        log!("vDSP_fft_zop: NULL args, returning");
        return;
    }
    let n: usize = 1 << log2n;
    let in_split: GuestDSPSplitComplex = env.mem.read(in_data);
    let out_split: GuestDSPSplitComplex = env.mem.read(out_data);

    let in_stride_us = in_stride.max(1) as usize;
    let mut real_vec = vec![0.0f32; n];
    let mut imag_vec = vec![0.0f32; n];
    for i in 0..n {
        let offset = (i * in_stride_us) as GuestUSize;
        real_vec[i] = env.mem.read((in_split.realp + offset).cast());
        imag_vec[i] = env.mem.read((in_split.imagp + offset).cast());
    }

    do_fft_split(&mut real_vec, &mut imag_vec, n, direction);

    let out_stride_us = out_stride.max(1) as usize;
    for i in 0..n {
        let offset = (i * out_stride_us) as GuestUSize;
        env.mem
            .write((out_split.realp + offset).cast(), real_vec[i]);
        env.mem
            .write((out_split.imagp + offset).cast(), imag_vec[i]);
    }
}

/// `vDSP_vsmul` — vector scalar multiply (single-precision).
/// C[i] = A[i*stride_a] * B, for i in 0..n
fn vDSP_vsmul(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride_a: vDSP_Length,
    scalar: ConstPtr<f32>,
    output: MutPtr<f32>,
    stride_c: vDSP_Length,
    n: vDSP_Length,
) {
    let s: f32 = env.mem.read(scalar);
    let sa = stride_a.max(1) as GuestUSize;
    let sc = stride_c.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let val: f32 = env.mem.read((input + i * sa).cast());
        env.mem.write((output + i * sc).cast(), val * s);
    }
}

/// `vDSP_zvmags` — squared magnitudes of complex vector.
/// C[i] = A.realp[i*stride]^2 + A.imagp[i*stride]^2
fn vDSP_zvmags(
    env: &mut Environment,
    input: ConstPtr<GuestDSPSplitComplex>,
    stride_a: vDSP_Length,
    output: MutPtr<f32>,
    stride_c: vDSP_Length,
    n: vDSP_Length,
) {
    let split: GuestDSPSplitComplex = env.mem.read(input);
    let sa = stride_a.max(1) as GuestUSize;
    let sc = stride_c.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let r: f32 = env.mem.read((split.realp + i * sa).cast());
        let im: f32 = env.mem.read((split.imagp + i * sa).cast());
        env.mem.write((output + i * sc).cast(), r * r + im * im);
    }
}

/// `vDSP_meanv` — mean of a vector (single-precision).
fn vDSP_meanv(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride: vDSP_Length,
    output: MutPtr<f32>,
    n: vDSP_Length,
) {
    if n == 0 {
        env.mem.write(output, 0.0f32);
        return;
    }
    let s = stride.max(1) as GuestUSize;
    let mut sum: f32 = 0.0;
    for i in 0..(n as GuestUSize) {
        let val: f32 = env.mem.read((input + i * s).cast());
        sum += val;
    }
    env.mem.write(output, sum / (n as f32));
}

/// `vDSP_maxv` — maximum of a vector (single-precision).
fn vDSP_maxv(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride: vDSP_Length,
    output: MutPtr<f32>,
    n: vDSP_Length,
) {
    if n == 0 {
        return;
    }
    let s = stride.max(1) as GuestUSize;
    let mut max_val: f32 = f32::NEG_INFINITY;
    for i in 0..(n as GuestUSize) {
        let val: f32 = env.mem.read((input + i * s).cast());
        if val > max_val {
            max_val = val;
        }
    }
    env.mem.write(output, max_val);
}

/// `vDSP_minv` — minimum of a vector (single-precision).
fn vDSP_minv(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride: vDSP_Length,
    output: MutPtr<f32>,
    n: vDSP_Length,
) {
    if n == 0 {
        return;
    }
    let s = stride.max(1) as GuestUSize;
    let mut min_val: f32 = f32::INFINITY;
    for i in 0..(n as GuestUSize) {
        let val: f32 = env.mem.read((input + i * s).cast());
        if val < min_val {
            min_val = val;
        }
    }
    env.mem.write(output, min_val);
}

/// Reduce the magnitudes of a strided vector to one value.
fn fold_magnitudes(
    env: &Environment,
    input: ConstPtr<f32>,
    stride: i32,
    n: vDSP_Length,
    initial: f32,
    fold: impl Fn(f32, f32) -> f32,
) -> f32 {
    (0..n).fold(initial, |value, i| {
        let sample: f32 = env.mem.read(strided(input, stride, i));
        fold(value, sample.abs())
    })
}

/// Address of element `i` of a vector whose stride may be negative.
fn strided<T, const MUT: bool>(base: Ptr<T, MUT>, stride: i32, i: u32) -> Ptr<T, MUT> {
    let offset = (i as i32)
        .wrapping_mul(stride)
        .wrapping_mul(guest_size_of::<T>() as i32);
    Ptr::from_bits(base.to_bits().wrapping_add_signed(offset))
}

/// `vDSP_maxmgv` — maximum magnitude, 0 for an empty vector. Voice-activated
/// apps use this as their microphone level.
/// <https://developer.apple.com/documentation/accelerate/vdsp_maxmgv>
fn vDSP_maxmgv(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride: i32,
    output: MutPtr<f32>,
    n: vDSP_Length,
) {
    let value = fold_magnitudes(env, input, stride, n, 0.0, f32::max);
    env.mem.write(output, value);
}

/// `vDSP_minmgv` — minimum magnitude.
fn vDSP_minmgv(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride: i32,
    output: MutPtr<f32>,
    n: vDSP_Length,
) {
    let value = fold_magnitudes(env, input, stride, n, f32::INFINITY, f32::min);
    env.mem.write(output, value);
}

/// `vDSP_meamgv` — mean magnitude.
fn vDSP_meamgv(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride: i32,
    output: MutPtr<f32>,
    n: vDSP_Length,
) {
    let sum = fold_magnitudes(env, input, stride, n, 0.0, |sum, x| sum + x);
    env.mem.write(output, sum / n as f32);
}

/// `vDSP_measqv` — mean of squares.
fn vDSP_measqv(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride: i32,
    output: MutPtr<f32>,
    n: vDSP_Length,
) {
    let sum = fold_magnitudes(env, input, stride, n, 0.0, |sum, x| sum + x * x);
    env.mem.write(output, sum / n as f32);
}

/// Convert each element of a strided vector.
fn convert_vector<T: SafeRead, U: SafeWrite>(
    env: &mut Environment,
    (input, input_stride): (ConstPtr<T>, i32),
    (output, output_stride): (MutPtr<U>, i32),
    n: vDSP_Length,
    convert: impl Fn(T) -> U,
) {
    for i in 0..n {
        let value = convert(env.mem.read(strided(input, input_stride, i)));
        env.mem.write(strided(output, output_stride, i), value);
    }
}

// The vDSP_vflt* functions convert integers to floats, vDSP_vfix* convert
// floats to integers with truncation and vDSP_vfixr* with rounding.
// https://developer.apple.com/documentation/accelerate/vdsp_vflt16
// https://developer.apple.com/documentation/accelerate/vdsp_vfix16
// https://developer.apple.com/documentation/accelerate/vdsp_vfixr16
macro_rules! vector_conversions {
    ($($name:ident: $from:ty => $to:ty, $convert:expr;)*) => {
        $(fn $name(
            env: &mut Environment,
            input: ConstPtr<$from>,
            input_stride: i32,
            output: MutPtr<$to>,
            output_stride: i32,
            n: vDSP_Length,
        ) {
            convert_vector(env, (input, input_stride), (output, output_stride), n, $convert);
        })*
    };
}
vector_conversions! {
    vDSP_vflt8: i8 => f32, |x| x as f32;
    vDSP_vfltu8: u8 => f32, |x| x as f32;
    vDSP_vflt16: i16 => f32, |x| x as f32;
    vDSP_vfltu16: u16 => f32, |x| x as f32;
    vDSP_vflt32: i32 => f32, |x| x as f32;
    vDSP_vfltu32: u32 => f32, |x| x as f32;
    vDSP_vfix8: f32 => i8, |x| x as i8;
    vDSP_vfixu8: f32 => u8, |x| x as u8;
    vDSP_vfix16: f32 => i16, |x| x as i16;
    vDSP_vfixu16: f32 => u16, |x| x as u16;
    vDSP_vfix32: f32 => i32, |x| x as i32;
    vDSP_vfixu32: f32 => u32, |x| x as u32;
    vDSP_vfixr8: f32 => i8, |x| x.round_ties_even() as i8;
    vDSP_vfixr16: f32 => i16, |x| x.round_ties_even() as i16;
    vDSP_vfixr32: f32 => i32, |x| x.round_ties_even() as i32;
}

/// `vDSP_rmsqv` — root mean square of a vector (single-precision).
fn vDSP_rmsqv(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride: vDSP_Length,
    output: MutPtr<f32>,
    n: vDSP_Length,
) {
    if n == 0 {
        env.mem.write(output, 0.0f32);
        return;
    }
    let s = stride.max(1) as GuestUSize;
    let mut sum_sq: f32 = 0.0;
    for i in 0..(n as GuestUSize) {
        let val: f32 = env.mem.read((input + i * s).cast());
        sum_sq += val * val;
    }
    env.mem.write(output, (sum_sq / (n as f32)).sqrt());
}

/// `vDSP_ctoz` — interleaved-complex to split-complex conversion.
/// Copies interleaved complex data (real, imag, real, imag, ...) into
/// separate real and imaginary arrays.
fn vDSP_ctoz(
    env: &mut Environment,
    input: ConstPtr<f32>, // interleaved complex pairs
    stride_input: vDSP_Length,
    output: ConstPtr<GuestDSPSplitComplex>,
    stride_output: vDSP_Length,
    n: vDSP_Length,
) {
    let split: GuestDSPSplitComplex = env.mem.read(output);
    let si = stride_input.max(1) as GuestUSize; // in float pairs => *2
    let so = stride_output.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let r: f32 = env.mem.read((input + i * si * 2).cast());
        let im: f32 = env.mem.read((input + i * si * 2 + 1).cast());
        env.mem.write((split.realp + i * so).cast(), r);
        env.mem.write((split.imagp + i * so).cast(), im);
    }
}

/// `vDSP_ztoc` — split-complex to interleaved-complex conversion.
fn vDSP_ztoc(
    env: &mut Environment,
    input: ConstPtr<GuestDSPSplitComplex>,
    stride_input: vDSP_Length,
    output: MutPtr<f32>, // interleaved complex pairs
    stride_output: vDSP_Length,
    n: vDSP_Length,
) {
    let split: GuestDSPSplitComplex = env.mem.read(input);
    let si = stride_input.max(1) as GuestUSize;
    let so = stride_output.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let r: f32 = env.mem.read((split.realp + i * si).cast());
        let im: f32 = env.mem.read((split.imagp + i * si).cast());
        env.mem.write((output + i * so * 2).cast(), r);
        env.mem.write((output + i * so * 2 + 1).cast(), im);
    }
}

/// `vDSP_vadd` — vector add (single-precision). C[i] = A[i] + B[i]
fn vDSP_vadd(
    env: &mut Environment,
    input_a: ConstPtr<f32>,
    stride_a: vDSP_Length,
    input_b: ConstPtr<f32>,
    stride_b: vDSP_Length,
    output: MutPtr<f32>,
    stride_c: vDSP_Length,
    n: vDSP_Length,
) {
    let sa = stride_a.max(1) as GuestUSize;
    let sb = stride_b.max(1) as GuestUSize;
    let sc = stride_c.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let a: f32 = env.mem.read((input_a + i * sa).cast());
        let b: f32 = env.mem.read((input_b + i * sb).cast());
        env.mem.write((output + i * sc).cast(), a + b);
    }
}

/// `vDSP_vmul` — vector multiply (single-precision). C[i] = A[i] * B[i]
fn vDSP_vmul(
    env: &mut Environment,
    input_a: ConstPtr<f32>,
    stride_a: vDSP_Length,
    input_b: ConstPtr<f32>,
    stride_b: vDSP_Length,
    output: MutPtr<f32>,
    stride_c: vDSP_Length,
    n: vDSP_Length,
) {
    let sa = stride_a.max(1) as GuestUSize;
    let sb = stride_b.max(1) as GuestUSize;
    let sc = stride_c.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let a: f32 = env.mem.read((input_a + i * sa).cast());
        let b: f32 = env.mem.read((input_b + i * sb).cast());
        env.mem.write((output + i * sc).cast(), a * b);
    }
}

/// `vDSP_vfill` — fill vector with scalar.
fn vDSP_vfill(
    env: &mut Environment,
    scalar: ConstPtr<f32>,
    output: MutPtr<f32>,
    stride: vDSP_Length,
    n: vDSP_Length,
) {
    let val: f32 = env.mem.read(scalar);
    let s = stride.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        env.mem.write((output + i * s).cast(), val);
    }
}

/// `vDSP_vclr` — clear (zero) a vector.
fn vDSP_vclr(env: &mut Environment, output: MutPtr<f32>, stride: vDSP_Length, n: vDSP_Length) {
    let s = stride.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        env.mem.write((output + i * s).cast(), 0.0f32);
    }
}

/// `vImage_Buffer` — vImage's universal pixel buffer descriptor.
/// Layout from `<Accelerate/vImage.h>` (32-bit ARM):
///   - `void *data`        (4B)
///   - `vImagePixelCount height` (4B; `unsigned long` == 32-bit on ARM32)
///   - `vImagePixelCount width`  (4B)
///   - `size_t rowBytes`         (4B)
#[repr(C, packed)]
#[derive(Copy, Clone, Default)]
struct VImageBuffer {
    data: u32, // guest pointer
    height: u32,
    width: u32,
    row_bytes: u32,
}
unsafe impl SafeRead for VImageBuffer {}

/// vImage error codes, per `<Accelerate/vImage_Types.h>`.
const KV_IMAGE_NO_ERROR: i32 = 0;
const KV_IMAGE_NULL_POINTER_ARGUMENT: i32 = -21772;
const KV_IMAGE_INVALID_PARAMETER: i32 = -21767;

/// `vImage_Error vImageConvert_AnyToAny(const vImageConverterRef converter,
///                                      const vImage_Buffer *srcs[],
///                                      const vImage_Buffer *dests[],
///                                      void *tempBuffer,
///                                      vImage_Flags flags)` — vImage
/// "universal" pixel-format converter. See
/// <https://developer.apple.com/documentation/accelerate/1533487-vimageconvert_anytoany>.
///
/// touchHLE does not implement `vImageConverter_CreateWithCGImageFormat`
/// (the factory that produces non-null converter refs), so any call here
/// arrives with `converter == NULL`. Apple's documentation says this is
/// `kvImageNullPointerArgument` (-21772) and apps that build vImage
/// pipelines for optional features (sRGB conversion, scaling) fall
/// back to their slow path when they observe this code.
#[allow(non_snake_case)]
fn vImageConvert_AnyToAny(
    _env: &mut Environment,
    converter: MutVoidPtr,
    srcs: ConstPtr<u32>,
    dests: ConstPtr<u32>,
    _temp_buffer: MutVoidPtr,
    _flags: u32,
) -> i32 {
    if converter.is_null() {
        return KV_IMAGE_NULL_POINTER_ARGUMENT;
    }
    if srcs.is_null() || dests.is_null() {
        return KV_IMAGE_NULL_POINTER_ARGUMENT;
    }
    KV_IMAGE_INVALID_PARAMETER
}

/// `vImage_Error vImageCopyBuffer(const vImage_Buffer *src,
///                                const vImage_Buffer *dest,
///                                size_t pixelSize, vImage_Flags flags)`
/// — copies `src` to `dest` exactly when both buffers have matching
/// dimensions. Apple's libvImage uses this internally for many
/// "AnyToAny" conversions where source and destination formats match.
#[allow(non_snake_case)]
fn vImageCopyBuffer(
    env: &mut Environment,
    src: ConstPtr<VImageBuffer>,
    dest: ConstPtr<VImageBuffer>,
    pixel_size: u32,
    _flags: u32,
) -> i32 {
    if src.is_null() || dest.is_null() {
        return KV_IMAGE_NULL_POINTER_ARGUMENT;
    }
    let s = env.mem.read(src);
    let d = env.mem.read(dest);
    let src_height = s.height;
    let src_width = s.width;
    let src_row_bytes = s.row_bytes;
    let src_data = s.data;
    let dst_height = d.height;
    let dst_width = d.width;
    let dst_row_bytes = d.row_bytes;
    let dst_data = d.data;
    if src_width != dst_width || src_height != dst_height {
        return KV_IMAGE_INVALID_PARAMETER;
    }
    let line_bytes = (src_width as u64) * (pixel_size as u64);
    let line_bytes = line_bytes
        .min(src_row_bytes as u64)
        .min(dst_row_bytes as u64) as u32;
    for y in 0..src_height {
        let src_row = src_data + y * src_row_bytes;
        let dst_row = dst_data + y * dst_row_bytes;
        let bytes: Vec<u8> = env
            .mem
            .bytes_at(crate::mem::Ptr::<u8, false>::from_bits(src_row), line_bytes)
            .to_vec();
        env.mem
            .bytes_at_mut(crate::mem::Ptr::<u8, true>::from_bits(dst_row), line_bytes)
            .copy_from_slice(&bytes);
    }
    KV_IMAGE_NO_ERROR
}

// ===========================================================================
// MARK: - vDSP additional vector operations
// ===========================================================================

/// `vDSP_dotpr` — dot product of two vectors (single-precision).
/// Apple docs: Calculates the dot product of vectors A and B.
/// C = sum(A[i*strideA] * B[i*strideB]) for i in 0..n
/// Reference: https://developer.apple.com/documentation/accelerate/1450392-vdsp_dotpr
fn vDSP_dotpr(
    env: &mut Environment,
    input_a: ConstPtr<f32>,
    stride_a: vDSP_Length,
    input_b: ConstPtr<f32>,
    stride_b: vDSP_Length,
    output: MutPtr<f32>,
    n: vDSP_Length,
) {
    let sa = stride_a.max(1) as GuestUSize;
    let sb = stride_b.max(1) as GuestUSize;
    let mut sum: f32 = 0.0;
    for i in 0..(n as GuestUSize) {
        let a: f32 = env.mem.read((input_a + i * sa).cast());
        let b: f32 = env.mem.read((input_b + i * sb).cast());
        sum += a * b;
    }
    env.mem.write(output, sum);
}

/// `vDSP_vsdiv` — vector scalar divide (single-precision).
/// C[i] = A[i*strideA] / B, for i in 0..n
/// Reference: https://developer.apple.com/documentation/accelerate/1450156-vdsp_vsdiv
fn vDSP_vsdiv(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride_a: vDSP_Length,
    scalar: ConstPtr<f32>,
    output: MutPtr<f32>,
    stride_c: vDSP_Length,
    n: vDSP_Length,
) {
    let s: f32 = env.mem.read(scalar);
    let sa = stride_a.max(1) as GuestUSize;
    let sc = stride_c.max(1) as GuestUSize;
    if s == 0.0 {
        // Division by zero: Apple's vDSP produces ±inf/NaN per IEEE 754
        for i in 0..(n as GuestUSize) {
            let val: f32 = env.mem.read((input + i * sa).cast());
            env.mem.write((output + i * sc).cast(), val / s);
        }
    } else {
        for i in 0..(n as GuestUSize) {
            let val: f32 = env.mem.read((input + i * sa).cast());
            env.mem.write((output + i * sc).cast(), val / s);
        }
    }
}

/// `vDSP_vsub` — vector subtract (single-precision).
/// **Important**: Apple's vDSP_vsub is C[i] = B[i] - A[i] (NOT A-B!)
/// Reference: https://developer.apple.com/documentation/accelerate/1450250-vdsp_vsub
fn vDSP_vsub(
    env: &mut Environment,
    input_a: ConstPtr<f32>,
    stride_a: vDSP_Length,
    input_b: ConstPtr<f32>,
    stride_b: vDSP_Length,
    output: MutPtr<f32>,
    stride_c: vDSP_Length,
    n: vDSP_Length,
) {
    let sa = stride_a.max(1) as GuestUSize;
    let sb = stride_b.max(1) as GuestUSize;
    let sc = stride_c.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let a: f32 = env.mem.read((input_a + i * sa).cast());
        let b: f32 = env.mem.read((input_b + i * sb).cast());
        env.mem.write((output + i * sc).cast(), b - a);
    }
}

/// `vDSP_vdiv` — vector divide (single-precision).
/// **Important**: the divisor comes first: C[i] = A[i] / B[i], where B is the
/// first argument and A the second.
/// Reference: https://developer.apple.com/documentation/accelerate/1450752-vdsp_vdiv
fn vDSP_vdiv(
    env: &mut Environment,
    input_b: ConstPtr<f32>,
    stride_b: vDSP_Length,
    input_a: ConstPtr<f32>,
    stride_a: vDSP_Length,
    output: MutPtr<f32>,
    stride_c: vDSP_Length,
    n: vDSP_Length,
) {
    let sa = stride_a.max(1) as GuestUSize;
    let sb = stride_b.max(1) as GuestUSize;
    let sc = stride_c.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let a: f32 = env.mem.read((input_a + i * sa).cast());
        let b: f32 = env.mem.read((input_b + i * sb).cast());
        env.mem.write((output + i * sc).cast(), a / b);
    }
}

/// `vDSP_vdist` — element-wise distance (single-precision).
/// C[i] = sqrt(A[i]^2 + B[i]^2)
/// Reference: https://developer.apple.com/documentation/accelerate/1450283-vdsp_vdist
fn vDSP_vdist(
    env: &mut Environment,
    input_a: ConstPtr<f32>,
    stride_a: vDSP_Length,
    input_b: ConstPtr<f32>,
    stride_b: vDSP_Length,
    output: MutPtr<f32>,
    stride_c: vDSP_Length,
    n: vDSP_Length,
) {
    let sa = stride_a.max(1) as GuestUSize;
    let sb = stride_b.max(1) as GuestUSize;
    let sc = stride_c.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let a: f32 = env.mem.read((input_a + i * sa).cast());
        let b: f32 = env.mem.read((input_b + i * sb).cast());
        env.mem
            .write((output + i * sc).cast(), (a * a + b * b).sqrt());
    }
}

/// `vDSP_vmax` — element-wise maximum of two vectors (single-precision).
/// C[i] = max(A[i], B[i])
/// Reference: https://developer.apple.com/documentation/accelerate/1450032-vdsp_vmax
#[allow(non_snake_case)]
fn vDSP_vmax(
    env: &mut Environment,
    input_a: ConstPtr<f32>,
    stride_a: vDSP_Length,
    input_b: ConstPtr<f32>,
    stride_b: vDSP_Length,
    output: MutPtr<f32>,
    stride_c: vDSP_Length,
    n: vDSP_Length,
) {
    let sa = stride_a.max(1) as GuestUSize;
    let sb = stride_b.max(1) as GuestUSize;
    let sc = stride_c.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let a: f32 = env.mem.read((input_a + i * sa).cast());
        let b: f32 = env.mem.read((input_b + i * sb).cast());
        env.mem.write((output + i * sc).cast(), a.max(b));
    }
}

/// `vDSP_vmin` — element-wise minimum of two vectors (single-precision).
/// C[i] = min(A[i], B[i])
/// Reference: https://developer.apple.com/documentation/accelerate/1449984-vdsp_vmin
#[allow(non_snake_case)]
fn vDSP_vmin(
    env: &mut Environment,
    input_a: ConstPtr<f32>,
    stride_a: vDSP_Length,
    input_b: ConstPtr<f32>,
    stride_b: vDSP_Length,
    output: MutPtr<f32>,
    stride_c: vDSP_Length,
    n: vDSP_Length,
) {
    let sa = stride_a.max(1) as GuestUSize;
    let sb = stride_b.max(1) as GuestUSize;
    let sc = stride_c.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let a: f32 = env.mem.read((input_a + i * sa).cast());
        let b: f32 = env.mem.read((input_b + i * sb).cast());
        env.mem.write((output + i * sc).cast(), a.min(b));
    }
}

/// `vDSP_sve` — sum of vector elements (single-precision).
/// Reference: https://developer.apple.com/documentation/accelerate/1450236-vdsp_sve
fn vDSP_sve(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride: vDSP_Length,
    output: MutPtr<f32>,
    n: vDSP_Length,
) {
    let s = stride.max(1) as GuestUSize;
    let mut sum: f32 = 0.0;
    for i in 0..(n as GuestUSize) {
        let val: f32 = env.mem.read((input + i * s).cast());
        sum += val;
    }
    env.mem.write(output, sum);
}

/// `vDSP_svesq` — sum of squares of vector elements (single-precision).
/// Reference: https://developer.apple.com/documentation/accelerate/1450462-vdsp_svesq
fn vDSP_svesq(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride: vDSP_Length,
    output: MutPtr<f32>,
    n: vDSP_Length,
) {
    let s = stride.max(1) as GuestUSize;
    let mut sum: f32 = 0.0;
    for i in 0..(n as GuestUSize) {
        let val: f32 = env.mem.read((input + i * s).cast());
        sum += val * val;
    }
    env.mem.write(output, sum);
}

/// `vDSP_normalize` — normalize a vector (subtract mean, divide by std dev).
/// Reference: https://developer.apple.com/documentation/accelerate/1450668-vdsp_normalize
fn vDSP_normalize(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride_a: vDSP_Length,
    output: MutPtr<f32>,
    stride_c: vDSP_Length,
    mean_out: MutPtr<f32>,
    std_dev_out: MutPtr<f32>,
    n: vDSP_Length,
) {
    if n == 0 {
        return;
    }
    let sa = stride_a.max(1) as GuestUSize;
    let sc = stride_c.max(1) as GuestUSize;
    let nf = n as f32;

    // Compute mean
    let mut sum: f32 = 0.0;
    for i in 0..(n as GuestUSize) {
        let val: f32 = env.mem.read((input + i * sa).cast());
        sum += val;
    }
    let mean = sum / nf;

    // Compute standard deviation
    let mut sum_sq: f32 = 0.0;
    for i in 0..(n as GuestUSize) {
        let v: f32 = env.mem.read((input + i * sa).cast());
        let d = v - mean;
        sum_sq += d * d;
    }
    let std_dev = (sum_sq / nf).sqrt();

    // Write output if not null
    if !output.is_null() && std_dev > 0.0 {
        for i in 0..(n as GuestUSize) {
            let v: f32 = env.mem.read((input + i * sa).cast());
            env.mem
                .write((output + i * sc).cast(), (v - mean) / std_dev);
        }
    }
    if !mean_out.is_null() {
        env.mem.write(mean_out, mean);
    }
    if !std_dev_out.is_null() {
        env.mem.write(std_dev_out, std_dev);
    }
}

/// `vDSP_vabs` — absolute value of vector elements (single-precision).
/// Reference: https://developer.apple.com/documentation/accelerate/1450407-vdsp_vabs
fn vDSP_vabs(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride_a: vDSP_Length,
    output: MutPtr<f32>,
    stride_c: vDSP_Length,
    n: vDSP_Length,
) {
    let sa = stride_a.max(1) as GuestUSize;
    let sc = stride_c.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let val: f32 = env.mem.read((input + i * sa).cast());
        env.mem.write((output + i * sc).cast(), val.abs());
    }
}

/// `vDSP_vneg` — negate vector elements (single-precision).
/// Reference: https://developer.apple.com/documentation/accelerate/1450042-vdsp_vneg
fn vDSP_vneg(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride_a: vDSP_Length,
    output: MutPtr<f32>,
    stride_c: vDSP_Length,
    n: vDSP_Length,
) {
    let sa = stride_a.max(1) as GuestUSize;
    let sc = stride_c.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let val: f32 = env.mem.read((input + i * sa).cast());
        env.mem.write((output + i * sc).cast(), -val);
    }
}

/// `vDSP_vsadd` — vector scalar add (single-precision).
/// C[i] = A[i] + B
/// Reference: https://developer.apple.com/documentation/accelerate/1450060-vdsp_vsadd
fn vDSP_vsadd(
    env: &mut Environment,
    input: ConstPtr<f32>,
    stride_a: vDSP_Length,
    scalar: ConstPtr<f32>,
    output: MutPtr<f32>,
    stride_c: vDSP_Length,
    n: vDSP_Length,
) {
    let s: f32 = env.mem.read(scalar);
    let sa = stride_a.max(1) as GuestUSize;
    let sc = stride_c.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let val: f32 = env.mem.read((input + i * sa).cast());
        env.mem.write((output + i * sc).cast(), val + s);
    }
}

/// `vDSP_vma` — vector multiply-add. D[i] = A[i]*B[i] + C[i]
/// Reference: https://developer.apple.com/documentation/accelerate/1450096-vdsp_vma
fn vDSP_vma(
    env: &mut Environment,
    input_a: ConstPtr<f32>,
    stride_a: vDSP_Length,
    input_b: ConstPtr<f32>,
    stride_b: vDSP_Length,
    input_c: ConstPtr<f32>,
    stride_c: vDSP_Length,
    output: MutPtr<f32>,
    stride_d: vDSP_Length,
    n: vDSP_Length,
) {
    let sa = stride_a.max(1) as GuestUSize;
    let sb = stride_b.max(1) as GuestUSize;
    let sc = stride_c.max(1) as GuestUSize;
    let sd = stride_d.max(1) as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let a: f32 = env.mem.read((input_a + i * sa).cast());
        let b: f32 = env.mem.read((input_b + i * sb).cast());
        let c: f32 = env.mem.read((input_c + i * sc).cast());
        env.mem.write((output + i * sd).cast(), a * b + c);
    }
}

/// `vDSP_vintb` — interpolate between vectors using a scalar factor.
/// D[n] = A[n] + C[0] * (B[n] - A[n]).
fn vDSP_vintb(
    env: &mut Environment,
    input_a: ConstPtr<f32>,
    stride_a: vDSP_Length,
    input_b: ConstPtr<f32>,
    stride_b: vDSP_Length,
    factor: ConstPtr<f32>,
    output: MutPtr<f32>,
    stride_d: vDSP_Length,
    n: vDSP_Length,
) {
    let sa = stride_a.max(1) as GuestUSize;
    let sb = stride_b.max(1) as GuestUSize;
    let sd = stride_d.max(1) as GuestUSize;
    let c: f32 = env.mem.read(factor.cast());
    for i in 0..(n as GuestUSize) {
        let a: f32 = env.mem.read((input_a + i * sa).cast());
        let b: f32 = env.mem.read((input_b + i * sb).cast());
        env.mem.write((output + i * sd).cast(), a + c * (b - a));
    }
}

// ===========================================================================
// MARK: - BLAS (Basic Linear Algebra Subprograms)
// ===========================================================================

/// `cblas_saxpy` — Y = alpha*X + Y (single-precision).
/// Reference: https://developer.apple.com/documentation/accelerate/1513065-cblas_saxpy
fn cblas_saxpy(
    env: &mut Environment,
    n: i32,
    alpha: f32,
    x: ConstPtr<f32>,
    inc_x: i32,
    y: MutPtr<f32>,
    inc_y: i32,
) {
    if n <= 0 {
        return;
    }
    let inc_x = inc_x as GuestUSize;
    let inc_y = inc_y as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let xi: f32 = env.mem.read((x + i * inc_x).cast());
        let yi: f32 = env.mem.read((y + i * inc_y).cast());
        env.mem.write((y + i * inc_y).cast(), yi + alpha * xi);
    }
}

/// `cblas_snrm2` — Euclidean norm of vector X (single-precision).
/// Returns sqrt(sum(X[i]^2))
/// Reference: https://developer.apple.com/documentation/accelerate/1513280-cblas_snrm2
fn cblas_snrm2(env: &mut Environment, n: i32, x: ConstPtr<f32>, inc_x: i32) -> f32 {
    if n <= 0 {
        return 0.0;
    }
    let inc_x = inc_x as GuestUSize;
    let mut sum_sq: f32 = 0.0;
    for i in 0..(n as GuestUSize) {
        let xi: f32 = env.mem.read((x + i * inc_x).cast());
        sum_sq += xi * xi;
    }
    sum_sq.sqrt()
}

/// `cblas_sscal` — X = alpha*X (single-precision).
/// Reference: https://developer.apple.com/documentation/accelerate/1513178-cblas_sscal
fn cblas_sscal(env: &mut Environment, n: i32, alpha: f32, x: MutPtr<f32>, inc_x: i32) {
    if n <= 0 {
        return;
    }
    let inc_x = inc_x as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let xi: f32 = env.mem.read((x + i * inc_x).cast());
        env.mem.write((x + i * inc_x).cast(), alpha * xi);
    }
}

/// `cblas_sdot` — dot product of X and Y (single-precision).
/// Returns sum(X[i] * Y[i])
/// Reference: https://developer.apple.com/documentation/accelerate/1513264-cblas_sdot
fn cblas_sdot(
    env: &mut Environment,
    n: i32,
    x: ConstPtr<f32>,
    inc_x: i32,
    y: ConstPtr<f32>,
    inc_y: i32,
) -> f32 {
    if n <= 0 {
        return 0.0;
    }
    let inc_x = inc_x as GuestUSize;
    let inc_y = inc_y as GuestUSize;
    let mut dot: f32 = 0.0;
    for i in 0..(n as GuestUSize) {
        let xi: f32 = env.mem.read((x + i * inc_x).cast());
        let yi: f32 = env.mem.read((y + i * inc_y).cast());
        dot += xi * yi;
    }
    dot
}

/// `cblas_scopy` — copy vector X to vector Y (single-precision).
/// Reference: https://developer.apple.com/documentation/accelerate/1513235-cblas_scopy
fn cblas_scopy(
    env: &mut Environment,
    n: i32,
    x: ConstPtr<f32>,
    inc_x: i32,
    y: MutPtr<f32>,
    inc_y: i32,
) {
    if n <= 0 {
        return;
    }
    let inc_x = inc_x as GuestUSize;
    let inc_y = inc_y as GuestUSize;
    for i in 0..(n as GuestUSize) {
        let xi: f32 = env.mem.read((x + i * inc_x).cast());
        env.mem.write((y + i * inc_y).cast(), xi);
    }
}

/// `cblas_sgemv` — matrix-vector multiply (single-precision).
/// y = alpha * op(A) * x + beta * y
/// Reference: https://developer.apple.com/documentation/accelerate/1513338-cblas_sgemv
fn cblas_sgemv(
    env: &mut Environment,
    _order: i32, // CblasRowMajor=101 or CblasColMajor=102
    trans: i32,  // CblasNoTrans=111, CblasTrans=112
    m: i32,
    n: i32,
    alpha: f32,
    a: ConstPtr<f32>,
    lda: i32,
    x: ConstPtr<f32>,
    inc_x: i32,
    beta: f32,
    y: MutPtr<f32>,
    inc_y: i32,
) {
    if m <= 0 || n <= 0 {
        return;
    }
    let no_trans = trans == 111; // CblasNoTrans
    let (rows, cols) = if no_trans { (m, n) } else { (n, m) };
    let inc_x = inc_x as GuestUSize;
    let inc_y = inc_y as GuestUSize;
    let lda = lda as GuestUSize;

    for i in 0..(rows as GuestUSize) {
        // y[i] = beta * y[i] + alpha * dot(row_i_of_A, x)
        let yi: f32 = env.mem.read((y + i * inc_y).cast());
        let mut dot: f32 = 0.0;
        for j in 0..(cols as GuestUSize) {
            let a_idx = if no_trans { i * lda + j } else { j * lda + i };
            let aij: f32 = env.mem.read((a + a_idx).cast());
            let xj: f32 = env.mem.read((x + j * inc_x).cast());
            dot += aij * xj;
        }
        env.mem
            .write((y + i * inc_y).cast(), beta * yi + alpha * dot);
    }
}

// ARM32 vDSP_Stride is a signed long; support negative strides.
fn dsp_at<T, const M: bool>(ptr: crate::mem::Ptr<T, M>, index: u32, stride: i32) -> crate::mem::Ptr<T, M> {
    crate::mem::Ptr::from_bits(ptr.to_bits().wrapping_add(index.wrapping_mul(stride as u32).wrapping_mul(4)))
}

fn vDSP_maxvi(env: &mut Environment, a: ConstPtr<f32>, ia: i32, out: MutPtr<f32>, index: MutPtr<u32>, n: u32) {
    let mut value = f32::NEG_INFINITY;
    let mut best = 0;
    for i in 0..n {
        let v = env.mem.read(dsp_at(a, i, ia));
        if v > value { value = v; best = i; }
    }
    env.mem.write(out, value);
    env.mem.write(index, best);
}

fn vDSP_vclip(env: &mut Environment, a: ConstPtr<f32>, ia: i32, low: ConstPtr<f32>, high: ConstPtr<f32>, d: MutPtr<f32>, id: i32, n: u32) {
    let lo = env.mem.read(low);
    let hi = env.mem.read(high);
    for i in 0..n {
        let x = env.mem.read(dsp_at(a, i, ia));
        env.mem.write(dsp_at(d, i, id), x.max(lo).min(hi));
    }
}

fn vDSP_polar(env: &mut Environment, a: ConstPtr<f32>, ia: i32, c: MutPtr<f32>, ic: i32, n: u32) {
    for i in 0..n {
        let p = dsp_at(a, i, ia);
        let x = env.mem.read(p);
        let y = env.mem.read(p + 1);
        let q = dsp_at(c, i, ic);
        env.mem.write(q, x.hypot(y));
        env.mem.write(q + 1, y.atan2(x));
    }
}

fn vDSP_rect(env: &mut Environment, a: ConstPtr<f32>, ia: i32, c: MutPtr<f32>, ic: i32, n: u32) {
    for i in 0..n {
        let p = dsp_at(a, i, ia);
        let radius = env.mem.read(p);
        let angle = env.mem.read(p + 1);
        let q = dsp_at(c, i, ic);
        env.mem.write(q, radius * angle.cos());
        env.mem.write(q + 1, radius * angle.sin());
    }
}

fn vDSP_vmma(env: &mut Environment, a: ConstPtr<f32>, ia: i32, b: ConstPtr<f32>, ib: i32,
    c: ConstPtr<f32>, ic: i32, d: ConstPtr<f32>, id: i32, e: MutPtr<f32>, ie: i32, n: u32) {
    for i in 0..n {
        let v = env.mem.read(dsp_at(a,i,ia)) * env.mem.read(dsp_at(b,i,ib))
            + env.mem.read(dsp_at(c,i,ic)) * env.mem.read(dsp_at(d,i,id));
        env.mem.write(dsp_at(e,i,ie), v);
    }
}

fn vDSP_mmul(env: &mut Environment, a: ConstPtr<f32>, ia: i32, b: ConstPtr<f32>, ib: i32,
    c: MutPtr<f32>, ic: i32, m: u32, n: u32, p: u32) {
    for row in 0..m {
        for col in 0..n {
            let mut sum = 0.0;
            for k in 0..p {
                sum += env.mem.read(dsp_at(a,row*p+k,ia)) * env.mem.read(dsp_at(b,k*n+col,ib));
            }
            env.mem.write(dsp_at(c,row*n+col,ic), sum);
        }
    }
}

fn vImageBuffer_Init(env: &mut Environment, out: MutPtr<VImageBuffer>, height: u32, width: u32, bits_per_pixel: u32, flags: u32) -> i32 {
    if out.is_null() || bits_per_pixel == 0 { return KV_IMAGE_INVALID_PARAMETER; }
    let Some(row) = width.checked_mul(bits_per_pixel).and_then(|v| v.checked_add(7)).map(|v| v / 8) else { return KV_IMAGE_INVALID_PARAMETER; };
    let Some(row_bytes) = row.checked_add(15).map(|v| v & !15) else { return KV_IMAGE_INVALID_PARAMETER; };
    let Some(size) = row_bytes.checked_mul(height) else { return KV_IMAGE_INVALID_PARAMETER; };
    // kvImageNoAllocate: return the recommended row bytes without allocating.
    if flags & (1 << 9) != 0 {
        env.mem.write(out, VImageBuffer { data: 0, height, width, row_bytes });
        return row_bytes as i32;
    }
    if size == 0 { return KV_IMAGE_INVALID_PARAMETER; }
    let data = env.mem.alloc(size);
    env.mem.write(out, VImageBuffer { data: data.to_bits(), height, width, row_bytes });
    KV_IMAGE_NO_ERROR
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(vDSP_maxvi(_, _, _, _, _)),
    export_c_func!(vDSP_vclip(_, _, _, _, _, _, _)),
    export_c_func!(vDSP_polar(_, _, _, _, _)),
    export_c_func!(vDSP_rect(_, _, _, _, _)),
    export_c_func!(vDSP_vmma(_, _, _, _, _, _, _, _, _, _, _)),
    export_c_func!(vDSP_mmul(_, _, _, _, _, _, _, _, _)),
    export_c_func!(vImageBuffer_Init(_, _, _, _, _)),
    export_c_func!(vDSP_create_fftsetup(_, _)),
    export_c_func!(vDSP_destroy_fftsetup(_)),
    export_c_func!(vDSP_fft_zip(_, _, _, _, _)),
    export_c_func!(vDSP_fft_zrip(_, _, _, _, _)),
    export_c_func!(vDSP_fft_zop(_, _, _, _, _, _, _)),
    export_c_func!(vDSP_ctoz(_, _, _, _, _)),
    export_c_func!(vDSP_ztoc(_, _, _, _, _)),
    export_c_func!(vDSP_vsmul(_, _, _, _, _, _)),
    export_c_func!(vDSP_zvmags(_, _, _, _, _)),
    export_c_func!(vDSP_meanv(_, _, _, _)),
    export_c_func!(vDSP_maxv(_, _, _, _)),
    export_c_func!(vDSP_minv(_, _, _, _)),
    export_c_func!(vDSP_rmsqv(_, _, _, _)),
    export_c_func!(vDSP_maxmgv(_, _, _, _)),
    export_c_func!(vDSP_minmgv(_, _, _, _)),
    export_c_func!(vDSP_meamgv(_, _, _, _)),
    export_c_func!(vDSP_measqv(_, _, _, _)),
    export_c_func!(vDSP_vflt8(_, _, _, _, _)),
    export_c_func!(vDSP_vfltu8(_, _, _, _, _)),
    export_c_func!(vDSP_vflt16(_, _, _, _, _)),
    export_c_func!(vDSP_vfltu16(_, _, _, _, _)),
    export_c_func!(vDSP_vflt32(_, _, _, _, _)),
    export_c_func!(vDSP_vfltu32(_, _, _, _, _)),
    export_c_func!(vDSP_vfix8(_, _, _, _, _)),
    export_c_func!(vDSP_vfixu8(_, _, _, _, _)),
    export_c_func!(vDSP_vfix16(_, _, _, _, _)),
    export_c_func!(vDSP_vfixu16(_, _, _, _, _)),
    export_c_func!(vDSP_vfix32(_, _, _, _, _)),
    export_c_func!(vDSP_vfixu32(_, _, _, _, _)),
    export_c_func!(vDSP_vfixr8(_, _, _, _, _)),
    export_c_func!(vDSP_vfixr16(_, _, _, _, _)),
    export_c_func!(vDSP_vfixr32(_, _, _, _, _)),
    export_c_func!(vDSP_vadd(_, _, _, _, _, _, _)),
    export_c_func!(vDSP_vmul(_, _, _, _, _, _, _)),
    export_c_func!(vDSP_vfill(_, _, _, _)),
    export_c_func!(vDSP_vclr(_, _, _)),
    export_c_func!(vImageConvert_AnyToAny(_, _, _, _, _)),
    export_c_func!(vImageCopyBuffer(_, _, _, _)),
    // vDSP vector operations
    export_c_func!(vDSP_dotpr(_, _, _, _, _, _)),
    export_c_func!(vDSP_vsdiv(_, _, _, _, _, _)),
    export_c_func!(vDSP_vsub(_, _, _, _, _, _, _)),
    export_c_func!(vDSP_vdiv(_, _, _, _, _, _, _)),
    export_c_func!(vDSP_vdist(_, _, _, _, _, _, _)),
    export_c_func!(vDSP_vmax(_, _, _, _, _, _, _)),
    export_c_func!(vDSP_vmin(_, _, _, _, _, _, _)),
    export_c_func!(vDSP_sve(_, _, _, _)),
    export_c_func!(vDSP_svesq(_, _, _, _)),
    export_c_func!(vDSP_normalize(_, _, _, _, _, _, _)),
    export_c_func!(vDSP_vabs(_, _, _, _, _)),
    export_c_func!(vDSP_vneg(_, _, _, _, _)),
    export_c_func!(vDSP_vsadd(_, _, _, _, _, _)),
    export_c_func!(vDSP_vma(_, _, _, _, _, _, _, _, _)),
    export_c_func!(vDSP_vintb(_, _, _, _, _, _, _, _)),
    // BLAS functions
    export_c_func!(cblas_saxpy(_, _, _, _, _, _)),
    export_c_func!(cblas_snrm2(_, _, _)),
    export_c_func!(cblas_sscal(_, _, _, _)),
    export_c_func!(cblas_sdot(_, _, _, _, _)),
    export_c_func!(cblas_scopy(_, _, _, _, _)),
    export_c_func!(cblas_sgemv(_, _, _, _, _, _, _, _, _, _, _, _)),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microphone_level_and_sample_conversions() {
        let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
        let options = crate::options::Options {
            headless: true,
            popup_errors: false,
            ..Default::default()
        };
        let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
        let env = &mut Environment::new_without_app(options, icon).unwrap();
        let samples: MutPtr<i16> = env.mem.alloc(8).cast();
        for (i, sample) in [100i16, -3000, 2000, 5].into_iter().enumerate() {
            env.mem.write(samples + i as u32, sample);
        }
        let floats: MutPtr<f32> = env.mem.alloc(16).cast();
        vDSP_vflt16(env, samples.cast_const(), 1, floats, 1, 4);

        let level: MutPtr<f32> = env.mem.alloc(4).cast();
        vDSP_maxmgv(env, floats.cast_const(), 1, level, 4);
        assert_eq!(env.mem.read(level), 3000.0);
        vDSP_maxmgv(env, floats.cast_const(), 2, level, 2);
        assert_eq!(env.mem.read(level), 2000.0);
        vDSP_maxmgv(env, (floats + 3).cast_const(), -1, level, 2);
        assert_eq!(env.mem.read(level), 2000.0);
        vDSP_maxmgv(env, floats.cast_const(), 1, level, 0);
        assert_eq!(env.mem.read(level), 0.0);

        env.mem.write(floats, -1.75);
        env.mem.write(floats + 1, 1.0e9);
        vDSP_vfix16(env, floats.cast_const(), 1, samples, 1, 2);
        assert_eq!(env.mem.read(samples), -1);
        assert_eq!(env.mem.read(samples + 1), i16::MAX);
        vDSP_vfixr16(env, floats.cast_const(), 1, samples, 1, 1);
        assert_eq!(env.mem.read(samples), -2);
    }
}
