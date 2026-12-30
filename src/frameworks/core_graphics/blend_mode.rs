/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `CGBlendMode`
//!
//! Resources:
//! - Apple's [CGBlendMode](https://developer.apple.com/documentation/coregraphics/cgblendmode)
//!   gives the formulas of the Porter-Duff modes.
//! - The other modes are those of PDF, also described in W3C's
//!   [Compositing and Blending Level 1](https://www.w3.org/TR/compositing-1/#blending).

pub type CGBlendMode = i32;
pub const kCGBlendModeNormal: CGBlendMode = 0;
const kCGBlendModeMultiply: CGBlendMode = 1;
const kCGBlendModeScreen: CGBlendMode = 2;
const kCGBlendModeOverlay: CGBlendMode = 3;
const kCGBlendModeDarken: CGBlendMode = 4;
const kCGBlendModeLighten: CGBlendMode = 5;
const kCGBlendModeColorDodge: CGBlendMode = 6;
const kCGBlendModeColorBurn: CGBlendMode = 7;
const kCGBlendModeSoftLight: CGBlendMode = 8;
const kCGBlendModeHardLight: CGBlendMode = 9;
const kCGBlendModeDifference: CGBlendMode = 10;
const kCGBlendModeExclusion: CGBlendMode = 11;
const kCGBlendModeHue: CGBlendMode = 12;
const kCGBlendModeSaturation: CGBlendMode = 13;
const kCGBlendModeColor: CGBlendMode = 14;
const kCGBlendModeLuminosity: CGBlendMode = 15;
pub const kCGBlendModeClear: CGBlendMode = 16;
pub const kCGBlendModeCopy: CGBlendMode = 17;
const kCGBlendModeSourceIn: CGBlendMode = 18;
const kCGBlendModeSourceOut: CGBlendMode = 19;
const kCGBlendModeSourceAtop: CGBlendMode = 20;
const kCGBlendModeDestinationOver: CGBlendMode = 21;
const kCGBlendModeDestinationIn: CGBlendMode = 22;
const kCGBlendModeDestinationOut: CGBlendMode = 23;
const kCGBlendModeDestinationAtop: CGBlendMode = 24;
const kCGBlendModeXOR: CGBlendMode = 25;
const kCGBlendModePlusDarker: CGBlendMode = 26;
const kCGBlendModePlusLighter: CGBlendMode = 27;

type Rgb = [f32; 3];

/// Composite `source` onto `backdrop`. Both and the result are RGBA with
/// premultiplied alpha and in the encoding of the bitmap.
pub(super) fn composite(mode: CGBlendMode, backdrop: [f32; 4], source: [f32; 4]) -> [f32; 4] {
    let (sa, da) = (source[3], backdrop[3]);
    // Weights of the source and the backdrop.
    let (fs, fd) = match mode {
        kCGBlendModeClear => (0.0, 0.0),
        kCGBlendModeCopy => (1.0, 0.0),
        kCGBlendModeSourceIn => (da, 0.0),
        kCGBlendModeSourceOut => (1.0 - da, 0.0),
        kCGBlendModeSourceAtop => (da, 1.0 - sa),
        kCGBlendModeDestinationOver => (1.0 - da, 1.0),
        kCGBlendModeDestinationIn => (0.0, sa),
        kCGBlendModeDestinationOut => (0.0, 1.0 - sa),
        kCGBlendModeDestinationAtop => (1.0 - da, sa),
        kCGBlendModeXOR => (1.0 - da, 1.0 - sa),
        kCGBlendModePlusLighter => (1.0, 1.0),
        kCGBlendModePlusDarker => {
            let alpha = (sa + da).min(1.0);
            // The formula applies to opaque colors: 1 - ((1 - D) + (1 - S)).
            // A premultiplied color's distance from white is alpha - color.
            let darken = |i: usize| {
                (alpha - ((da - backdrop[i]) + (sa - source[i]))).clamp(0.0, alpha)
            };
            return [darken(0), darken(1), darken(2), alpha];
        }
        _ => {
            let straight = |c: [f32; 4]| -> Rgb {
                let scale = if c[3] > 0.0 { 1.0 / c[3] } else { 0.0 };
                std::array::from_fn(|i| (c[i] * scale).clamp(0.0, 1.0))
            };
            let mixed = blend(mode, straight(backdrop), straight(source));
            let color = |i: usize| {
                (1.0 - da) * source[i] + (1.0 - sa) * backdrop[i] + sa * da * mixed[i]
            };
            return [color(0), color(1), color(2), sa + da - sa * da];
        }
    };
    std::array::from_fn(|i| (source[i] * fs + backdrop[i] * fd).min(1.0))
}

/// The blend function of PDF for straight colors.
fn blend(mode: CGBlendMode, backdrop: Rgb, source: Rgb) -> Rgb {
    match mode {
        kCGBlendModeHue => {
            let color = set_saturation(source, saturation(backdrop));
            set_luminosity(color, luminosity(backdrop))
        }
        kCGBlendModeSaturation => {
            let color = set_saturation(backdrop, saturation(source));
            set_luminosity(color, luminosity(backdrop))
        }
        kCGBlendModeColor => set_luminosity(source, luminosity(backdrop)),
        kCGBlendModeLuminosity => set_luminosity(backdrop, luminosity(source)),
        _ => std::array::from_fn(|i| blend_component(mode, backdrop[i], source[i])),
    }
}

fn blend_component(mode: CGBlendMode, b: f32, s: f32) -> f32 {
    let hard_light = |b: f32, s: f32| {
        if s <= 0.5 {
            b * 2.0 * s
        } else {
            let s = 2.0 * s - 1.0;
            b + s - b * s
        }
    };
    match mode {
        kCGBlendModeMultiply => b * s,
        kCGBlendModeScreen => b + s - b * s,
        kCGBlendModeOverlay => hard_light(s, b),
        kCGBlendModeHardLight => hard_light(b, s),
        kCGBlendModeDarken => b.min(s),
        kCGBlendModeLighten => b.max(s),
        kCGBlendModeColorDodge => {
            if b == 0.0 {
                0.0
            } else if s >= 1.0 {
                1.0
            } else {
                (b / (1.0 - s)).min(1.0)
            }
        }
        kCGBlendModeColorBurn => {
            if b >= 1.0 {
                1.0
            } else if s <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - b) / s).min(1.0)
            }
        }
        kCGBlendModeSoftLight => {
            if s <= 0.5 {
                b - (1.0 - 2.0 * s) * b * (1.0 - b)
            } else {
                let d = if b <= 0.25 {
                    ((16.0 * b - 12.0) * b + 4.0) * b
                } else {
                    b.sqrt()
                };
                b + (2.0 * s - 1.0) * (d - b)
            }
        }
        kCGBlendModeDifference => (b - s).abs(),
        kCGBlendModeExclusion => b + s - 2.0 * b * s,
        _ => s,
    }
}

fn luminosity(color: Rgb) -> f32 {
    0.3 * color[0] + 0.59 * color[1] + 0.11 * color[2]
}

fn set_luminosity(color: Rgb, value: f32) -> Rgb {
    let shift = value - luminosity(color);
    let color = color.map(|c| c + shift);
    let l = luminosity(color);
    let min = color.into_iter().fold(f32::INFINITY, f32::min);
    let max = color.into_iter().fold(f32::NEG_INFINITY, f32::max);
    let mut scale = 1.0;
    if min < 0.0 {
        scale = l / (l - min);
    }
    if max > 1.0 {
        scale = f32::min(scale, (1.0 - l) / (max - l));
    }
    color.map(|c| (l + (c - l) * scale).clamp(0.0, 1.0))
}

fn saturation(color: Rgb) -> f32 {
    let min = color.into_iter().fold(f32::INFINITY, f32::min);
    let max = color.into_iter().fold(f32::NEG_INFINITY, f32::max);
    max - min
}

fn set_saturation(color: Rgb, value: f32) -> Rgb {
    let old = saturation(color);
    if old == 0.0 {
        return [0.0; 3];
    }
    let min = color.into_iter().fold(f32::INFINITY, f32::min);
    color.map(|c| (c - min) * value / old)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const HALF_BLUE: [f32; 4] = [0.0, 0.0, 0.5, 0.5];
    const NOTHING: [f32; 4] = [0.0; 4];

    #[test]
    fn porter_duff_modes_follow_apples_formulas() {
        for (mode, expected) in [
            (kCGBlendModeClear, NOTHING),
            (kCGBlendModeCopy, HALF_BLUE),
            (kCGBlendModeSourceIn, HALF_BLUE),
            (kCGBlendModeSourceOut, NOTHING),
            (kCGBlendModeSourceAtop, [0.5, 0.0, 0.5, 1.0]),
            (kCGBlendModeDestinationOver, RED),
            (kCGBlendModeDestinationIn, [0.5, 0.0, 0.0, 0.5]),
            (kCGBlendModeDestinationOut, [0.5, 0.0, 0.0, 0.5]),
            (kCGBlendModeDestinationAtop, [0.5, 0.0, 0.0, 0.5]),
            (kCGBlendModeXOR, [0.5, 0.0, 0.0, 0.5]),
            (kCGBlendModePlusLighter, [1.0, 0.0, 0.5, 1.0]),
            (kCGBlendModePlusDarker, [0.5, 0.0, 0.0, 1.0]),
        ] {
            assert_eq!(composite(mode, RED, HALF_BLUE), expected, "mode {mode}");
        }
    }

    #[test]
    fn pdf_modes_keep_the_source_over_nothing_and_blend_opaque_colors() {
        let close = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5);
        for mode in kCGBlendModeNormal..=kCGBlendModeLuminosity {
            assert!(close(composite(mode, NOTHING, HALF_BLUE), HALF_BLUE), "mode {mode}");
            assert!(close(composite(mode, RED, NOTHING), RED), "mode {mode}");
        }
        let (a, b) = ([0.5, 0.25, 1.0, 1.0], [0.5, 0.75, 0.0, 1.0]);
        assert!(close(composite(kCGBlendModeMultiply, a, b), [0.25, 0.1875, 0.0, 1.0]));
        assert!(close(composite(kCGBlendModeScreen, a, b), [0.75, 0.8125, 1.0, 1.0]));
        assert!(close(composite(kCGBlendModeDifference, a, b), [0.0, 0.5, 1.0, 1.0]));
        // A gray source takes the saturation away but keeps the luminosity.
        let gray = composite(kCGBlendModeSaturation, RED, [0.5, 0.5, 0.5, 1.0]);
        assert!(close(gray, [0.3, 0.3, 0.3, 1.0]));
    }
}
