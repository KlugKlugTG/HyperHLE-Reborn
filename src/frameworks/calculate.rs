/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Private Calculate.framework expression evaluator.
//! https://github.com/MarkVillacampa/undocumented-goodness/blob/master/Calculate/CalculatePrivate.h
//! https://github.com/llsc12/PrivateFrameworks/blob/main/Sources/Calculate/Calculate.swift

use crate::dyld::{export_c_func, HostDylib};
use crate::mem::{ConstPtr, MutPtr};
use crate::Environment;

pub const DYLIB: HostDylib = HostDylib {
    path: "/System/Library/PrivateFrameworks/Calculate.framework/Calculate",
    aliases: &["/System/Library/PrivateFrameworks/Calculate.framework/Versions/A/Calculate"],
    class_exports: &[],
    constant_exports: &[],
    function_exports: &[&[export_c_func!(CalculatePerformExpression(_, _, _, _))]],
};

struct Parser<'a> {
    rest: &'a str,
}

impl Parser<'_> {
    fn take(&mut self, token: &str) -> bool {
        self.rest = self.rest.trim_start();
        if let Some(rest) = self.rest.strip_prefix(token) {
            self.rest = rest;
            true
        } else {
            false
        }
    }

    fn number(&mut self) -> Option<f64> {
        let start = self.rest;
        self.rest = self.rest.trim_start_matches(|c: char| c.is_ascii_digit());
        if let Some(rest) = self.rest.strip_prefix('.') {
            self.rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        }
        if let Some(rest) = self.rest.strip_prefix(['e', 'E']) {
            let digits = rest.strip_prefix(['-', '+']).unwrap_or(rest);
            self.rest = digits.trim_start_matches(|c: char| c.is_ascii_digit());
        }
        start[..start.len() - self.rest.len()].parse().ok()
    }

    fn expression(&mut self, min_precedence: u8, depth: u8) -> Option<f64> {
        if depth >= 48 {
            return None;
        }
        let mut value = if self.take("-") {
            -self.expression(3, depth + 1)?
        } else if self.take("+") {
            self.expression(3, depth + 1)?
        } else if self.take("(") {
            let result = self.expression(0, depth + 1)?;
            self.take(")").then_some(result)?
        } else if self.rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            let start = self.rest;
            self.rest = start.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
            let name = &start[..start.len() - self.rest.len()];
            match name {
                "pi" => std::f64::consts::PI,
                "e" => std::f64::consts::E,
                _ => {
                    if !self.take("(") {
                        return None;
                    }
                    let x = self.expression(0, depth + 1)?;
                    let result = match name {
                        "sin" => x.sin(),
                        "cos" => x.cos(),
                        "tan" => x.tan(),
                        "asin" => x.asin(),
                        "acos" => x.acos(),
                        "atan" => x.atan(),
                        "sinh" => x.sinh(),
                        "cosh" => x.cosh(),
                        "tanh" => x.tanh(),
                        "asinh" => x.asinh(),
                        "acosh" => x.acosh(),
                        "atanh" => x.atanh(),
                        "sqrt" => x.sqrt(),
                        "abs" => x.abs(),
                        "exp" => x.exp(),
                        "ln" => x.ln(),
                        "log" | "log10" => x.log10(),
                        "log2" => x.log2(),
                        "deg" => x.to_degrees(),
                        "rad" => x.to_radians(),
                        "factorial" => factorial(x)?,
                        "pow" if self.take(",") => x.powf(self.expression(0, depth + 1)?),
                        _ => return None,
                    };
                    self.take(")").then_some(result)?
                }
            }
        } else {
            self.number()?
        };
        loop {
            if self.take("!") {
                value = factorial(value)?;
                continue;
            }
            if self.take("%") {
                value /= 100.0;
                continue;
            }
            let op = match self.rest.as_bytes().first().copied() {
                Some(op @ (b'+' | b'-' | b'*' | b'/' | b'^')) => op,
                _ => break,
            };
            let precedence = match op {
                b'+' | b'-' => 1,
                b'*' | b'/' => 2,
                _ => 3,
            };
            if precedence < min_precedence {
                break;
            }
            self.rest = &self.rest[1..];
            let rhs = self.expression(precedence + u8::from(op != b'^'), depth + 1)?;
            value = match op {
                b'+' => value + rhs,
                b'-' => value - rhs,
                b'*' => value * rhs,
                b'/' => value / rhs,
                _ => value.powf(rhs),
            };
        }
        value.is_finite().then_some(value)
    }
}

fn factorial(x: f64) -> Option<f64> {
    if x.fract() != 0.0 || !(0.0..=170.0).contains(&x) {
        return None;
    }
    Some((2..=x as u32).fold(1.0, |a, b| a * b as f64))
}

fn evaluate(input: &str, digits: i32) -> Option<String> {
    let mut parser = Parser { rest: input };
    let value = parser.expression(0, 0)?;
    if !parser.rest.trim().is_empty() {
        return None;
    }
    // Round to significant figures, suppressing binary representation noise.
    let precision = if digits > 0 { digits.min(15) - 1 } else { 14 } as usize;
    let rounded = format!("{value:.precision$e}").parse::<f64>().ok()?;
    if rounded == 0.0 {
        return Some("0".into());
    }
    if !(1e-12..1e16).contains(&rounded.abs()) {
        Some(format!("{rounded:e}"))
    } else {
        Some(rounded.to_string())
    }
}

fn CalculatePerformExpression(
    env: &mut Environment,
    expression: ConstPtr<u8>,
    digits: i32,
    _flags: i32,
    answer: MutPtr<u8>,
) -> i32 {
    if expression.is_null() || answer.is_null() {
        return 0;
    }
    let Ok(text) = env.mem.cstr_at_utf8(expression) else {
        return 0;
    };
    let Some(result) = evaluate(&text, digits) else {
        log_dbg!("Could not evaluate Calculate expression {:?}", text);
        env.mem.write(answer, 0);
        return 0;
    };
    let len = result.len() as u32;
    env.mem
        .bytes_at_mut(answer, len)
        .copy_from_slice(result.as_bytes());
    env.mem.write(answer + len, 0);
    1
}

#[test]
fn expression_precedence_and_precision() {
    for (expr, expected) in [
        ("2 + 3 * 4", "14"),
        ("(2+3)*4", "20"),
        ("2^3^2", "512"),
        ("-2^2", "-4"),
        ("0.1+0.2", "0.3"),
        ("sqrt(4)+3!", "8"),
        ("2e-3 / 4", "0.0005"),
        ("50%", "0.5"),
        ("1/3", "0.333333333"),
    ] {
        assert_eq!(evaluate(expr, 9).as_deref(), Some(expected), "{expr}");
    }
    for expr in ["", "1/0", "1 +", "(4", "sqrt(-4)", "1.0.2", "1xyz"] {
        assert_eq!(evaluate(expr, 9), None);
    }
}
