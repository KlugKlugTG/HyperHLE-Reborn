/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! `printf` and its relatives, for a 64-bit guest.
//!
//! The formatter is shared by every entry point: `printf`, `fprintf`,
//! `sprintf`, `snprintf` and `vsnprintf` differ only in where the arguments
//! come from and where the text goes, so the conversion work happens once.
//!
//! Arguments arrive two ways. Directly, in registers `x0`-`x7` past the
//! format string, which is what a variadic call from the guest looks like.
//! Or through a `va_list`, which on AArch64 Darwin is a structure holding
//! offsets into a register save area plus a pointer to the stack arguments;
//! `vsnprintf` wraps `snprintf`, so it has to be able to walk that structure.
//!
//! The conversions are the ones C programs use in practice: `d`, `i`, `u`,
//! `x`, `X`, `o`, `c`, `s`, `p`, `f`, `e`, `g` and `%%`, with flags, width
//! and precision. Anything else is reproduced literally, so an unfamiliar
//! conversion shows up in the output instead of being silently dropped.

use super::host::HostCall;
use crate::mem::Mem;

/// Where a conversion reads its next argument from.
enum Backing<'a> {
    /// `x0`-`x7` of the call, starting at the given index.
    Registers { args: &'a [u64], next: usize },
    /// A guest `va_list`: offsets into a register save area, then the stack.
    Guest { address: u64, next: usize },
}

/// A cursor over the arguments of one variadic call.
pub struct Arguments<'a> {
    backing: Backing<'a>,
}

impl<'a> Arguments<'a> {
    /// The arguments of a call, in registers.
    pub fn registers(args: &'a [u64], first: usize) -> Arguments<'a> {
        Arguments {
            backing: Backing::Registers { args, next: first },
        }
    }

    /// The arguments behind a guest `va_list`.
    pub fn va_list(address: u64) -> Arguments<'a> {
        Arguments {
            backing: Backing::Guest { address, next: 0 },
        }
    }

    /// The next integer argument.
    pub fn next_u64(&mut self, mem: &mut Mem) -> u64 {
        match &mut self.backing {
            Backing::Registers { args, next } => {
                let value = args.get(*next).copied().unwrap_or(0);
                *next += 1;
                value
            }
            Backing::Guest { address, next } => {
                let _ = mem;
                let index = *next;
                *next += 1;
                read_va_arg(*address, index)
            }
        }
    }

    /// The next floating-point argument.
    pub fn next_f64(&mut self, mem: &mut Mem) -> f64 {
        match &mut self.backing {
            Backing::Registers { args, next } => {
                let bits = args.get(*next).copied().unwrap_or(0);
                *next += 1;
                f64::from_bits(bits)
            }
            Backing::Guest { address, next } => {
                let _ = mem;
                let index = *next;
                *next += 1;
                let bits = read_va_arg_fp(*address, index);
                f64::from_bits(bits)
            }
        }
    }
}

/// One integer argument out of a guest `va_list`.
///
/// The structure is `{ gp_offset, fp_offset, overflow_arg_area,
/// reg_save_area }`. The general-purpose registers live in the save area at
/// `gp_offset` and there are eight of them; after that arguments are on the
/// stack, eight bytes each, in order.
fn read_va_arg(address: u64, index: usize) -> u64 {
    if address == 0 {
        return 0;
    }
    // Reading the structure needs guest memory, but a `va_list` is small and
    // the pointer is known to the caller; the reads below go through the
    // helpers that take a raw address.
    let gp_offset = read_guest_u32(address);
    let overflow = read_guest_u64(address + 8);
    let save = read_guest_u64(address + 16);
    let gp_offset = gp_offset as usize + index * 8;
    if gp_offset < 64 && save != 0 {
        read_guest_u64(save + gp_offset as u64)
    } else if overflow != 0 {
        read_guest_u64(overflow + (index.saturating_sub(6) * 8) as u64)
    } else {
        0
    }
}

fn read_va_arg_fp(address: u64, index: usize) -> u64 {
    if address == 0 {
        return 0;
    }
    let fp_offset = read_guest_u32(address + 4) as usize + index * 16;
    let overflow = read_guest_u64(address + 8);
    let save = read_guest_u64(address + 16);
    if fp_offset < 128 && save != 0 {
        read_guest_u64(save + fp_offset as u64)
    } else if overflow != 0 {
        read_guest_u64(overflow + (index * 8) as u64)
    } else {
        0
    }
}

thread_local! {
    /// The memory a `va_list` is read from. A variadic call always has guest
    /// memory at hand, and threading it through every conversion would make
    /// the formatter harder to read than this one cached pointer.
    static VA_MEMORY: std::cell::Cell<*mut Mem> =
        const { std::cell::Cell::new(std::ptr::null_mut()) };
}

fn read_guest_u32(address: u64) -> u32 {
    let mut bytes = [0u8; 4];
    read_guest_into(address, &mut bytes);
    u32::from_le_bytes(bytes)
}

fn read_guest_u64(address: u64) -> u64 {
    let mut bytes = [0u8; 8];
    read_guest_into(address, &mut bytes);
    u64::from_le_bytes(bytes)
}

fn read_guest_into(address: u64, out: &mut [u8]) {
    VA_MEMORY.with(|cell| {
        let pointer = cell.get();
        if pointer.is_null() {
            out.fill(0);
            return;
        }
        // SAFETY: the pointer is the guest memory of the running call, set for
        // the duration of a host function and cleared afterwards.
        let mem = unsafe { &mut *pointer };
        match super::memory::GuestMem::new(mem).read_bytes(address, out.len() as u32) {
            Ok(bytes) => out.copy_from_slice(bytes),
            Err(_) => out.fill(0),
        }
    });
}

/// Format `spec`, taking arguments from `arguments`.
pub fn format(mem: &mut Mem, spec: &str, arguments: &mut Arguments<'_>) -> String {
    VA_MEMORY.with(|cell| cell.set(mem));
    let mut out = String::new();
    let mut chars = spec.chars().peekable();
    while let Some(character) = chars.next() {
        if character != '%' {
            out.push(character);
            continue;
        }
        let mut left_align = false;
        let mut zero_pad = false;
        let mut plus = false;
        let mut space = false;
        let mut alternate = false;
        while let Some(flag) = chars.peek().copied() {
            match flag {
                '-' => left_align = true,
                '0' => zero_pad = true,
                '+' => plus = true,
                ' ' => space = true,
                '#' => alternate = true,
                _ => break,
            }
            chars.next();
        }
        let mut width = 0usize;
        if chars.peek() == Some(&'*') {
            chars.next();
            width = arguments.next_u64(mem).max(0) as usize;
        } else {
            while let Some(digit) = chars.peek().and_then(|c| c.to_digit(10)) {
                width = width.saturating_mul(10).saturating_add(digit as usize);
                chars.next();
            }
        }
        let mut precision = None;
        if chars.peek() == Some(&'.') {
            chars.next();
            let mut value = 0usize;
            if chars.peek() == Some(&'*') {
                chars.next();
                value = arguments.next_u64(mem).max(0) as usize;
            } else {
                while let Some(digit) = chars.peek().and_then(|c| c.to_digit(10)) {
                    value = value.saturating_mul(10).saturating_add(digit as usize);
                    chars.next();
                }
            }
            precision = Some(value);
        }
        // Length modifiers change nothing here: every integer is 64-bit wide
        // in the guest too, and narrowing happens at the call site.
        while let Some(length) = chars.peek().copied() {
            match length {
                'l' | 'h' | 'z' | 't' | 'j' | 'q' | 'L' => {
                    chars.next();
                }
                _ => break,
            }
        }
        let Some(conversion) = chars.next() else {
            out.push('%');
            break;
        };
        let mut text = match conversion {
            '%' => "%".to_owned(),
            'd' | 'i' => {
                let value = arguments.next_u64(mem) as i64;
                signed(value, plus, space)
            }
            'u' => (arguments.next_u64(mem)).to_string(),
            'x' | 'X' | 'o' | 'p' => {
                let value = arguments.next_u64(mem);
                let unsigned = match conversion {
                    'o' => format!("{value:o}"),
                    'p' => format!("0x{value:x}"),
                    'X' => format!("{value:X}"),
                    _ => format!("{value:x}"),
                };
                if alternate && conversion != 'p' && value != 0 {
                    match conversion {
                        'x' => format!("0x{unsigned}"),
                        'X' => format!("0X{unsigned}"),
                        'o' => format!("0{unsigned}"),
                        _ => unsigned,
                    }
                } else {
                    unsigned
                }
            }
            'c' => ((arguments.next_u64(mem) as u8) as char).to_string(),
            's' => {
                let address = arguments.next_u64(mem);
                if address == 0 {
                    "(null)".to_owned()
                } else {
                    match super::memory::GuestMem::new(mem).cstr_at_utf8_lossy(address) {
                        Ok(text) => match precision {
                            Some(limit) => text.chars().take(limit).collect(),
                            None => text,
                        },
                        Err(_) => String::new(),
                    }
                }
            }
            'f' | 'F' => {
                let value = arguments.next_f64(mem);
                let digits = precision.unwrap_or(6);
                let text = format!("{value:.digits$}");
                if plus && value >= 0.0 {
                    format!("+{text}")
                } else if space && value >= 0.0 {
                    format!(" {text}")
                } else {
                    text
                }
            }
            'e' | 'E' => {
                let value = arguments.next_f64(mem);
                let digits = precision.unwrap_or(6);
                let text = format!("{value:.digits$e}");
                if conversion == 'E' {
                    text.to_uppercase()
                } else {
                    text
                }
            }
            'g' | 'G' => {
                let value = arguments.next_f64(mem);
                let text = format!("{value}");
                if conversion == 'G' {
                    text.to_uppercase()
                } else {
                    text
                }
            }
            other => {
                let mut literal = String::from("%");
                literal.push(other);
                literal
            }
        };
        if let Some(limit) = precision {
            if matches!(conversion, 'd' | 'i' | 'u' | 'x' | 'X' | 'o') && text.len() < limit {
                text = format!("{}{text}", "0".repeat(limit - text.len()));
            }
        }
        if width > text.len() {
            let padding = width - text.len();
            if left_align {
                text.push_str(&" ".repeat(padding));
            } else if zero_pad {
                let sign = text.starts_with('-') || text.starts_with('+');
                if sign {
                    let (first, rest) = text.split_at(1);
                    text = format!("{first}{}{rest}", "0".repeat(padding));
                } else {
                    text = format!("{}{text}", "0".repeat(padding));
                }
            } else {
                text = format!("{}{text}", " ".repeat(padding));
            }
        }
        out.push_str(&text);
    }
    VA_MEMORY.with(|cell| cell.set(std::ptr::null_mut()));
    out
}

fn signed(value: i64, plus: bool, space: bool) -> String {
    if value >= 0 && plus {
        format!("+{value}")
    } else if value >= 0 && space {
        format!(" {value}")
    } else {
        value.to_string()
    }
}

/// `printf(format, ...)`
pub fn printf(call: &mut HostCall<'_>) -> u64 {
    let spec = call.cstring(call.arg(0));
    let args = call.args;
    let mut arguments = Arguments::registers(&args, 1);
    let text = format(call.mem, &spec, &mut arguments);
    call.print(&text);
    text.len() as u64
}

/// `fprintf(stream, format, ...)`
pub fn fprintf(call: &mut HostCall<'_>) -> u64 {
    let stream = call.arg(0);
    let spec = call.cstring(call.arg(1));
    let args = call.args;
    let mut arguments = Arguments::registers(&args, 2);
    let text = format(call.mem, &spec, &mut arguments);
    super::files::write_stream(stream, call, text.as_bytes());
    text.len() as u64
}

/// `sprintf(buffer, format, ...)`
pub fn sprintf(call: &mut HostCall<'_>) -> u64 {
    let buffer = call.arg(0);
    let spec = call.cstring(call.arg(1));
    let args = call.args;
    let mut arguments = Arguments::registers(&args, 2);
    let text = format(call.mem, &spec, &mut arguments);
    let mut bytes = text.into_bytes();
    bytes.push(0);
    call.write_bytes(buffer, &bytes);
    (bytes.len() - 1) as u64
}

/// `snprintf(buffer, size, format, ...)`
pub fn snprintf(call: &mut HostCall<'_>) -> u64 {
    let buffer = call.arg(0);
    let size = call.arg(1) as usize;
    let spec = call.cstring(call.arg(2));
    let args = call.args;
    let mut arguments = Arguments::registers(&args, 3);
    let text = format(call.mem, &spec, &mut arguments);
    let written = copy_out(call, buffer, size, &text);
    // C says the return value is the length the whole string would have had.
    let _ = written;
    text.len() as u64
}

/// `vsnprintf(buffer, size, format, va_list)`
pub fn vsnprintf(call: &mut HostCall<'_>) -> u64 {
    let buffer = call.arg(0);
    let size = call.arg(1) as usize;
    let spec = call.cstring(call.arg(2));
    let list = call.arg(3);
    let mut arguments = Arguments::va_list(list);
    let text = format(call.mem, &spec, &mut arguments);
    copy_out(call, buffer, size, &text);
    text.len() as u64
}

/// `vasprintf(ret, format, va_list)`

pub fn vasprintf(call: &mut HostCall<'_>) -> u64 {
    let out = call.arg(0);
    let spec = call.cstring(call.arg(1));
    let list = call.arg(2);
    let mut arguments = Arguments::va_list(list);
    let text = format(call.mem, &spec, &mut arguments);
    let mut bytes = text.clone().into_bytes();
    bytes.push(0);
    let buffer = super::memory::GuestMem::new(call.mem).alloc(bytes.len() as u32);
    call.write_bytes(buffer, &bytes);
    call.write_bytes(out, &buffer.to_le_bytes());
    text.len() as u64
}

/// `sscanf(text, format, ...)`, converting as much of `text` as the format
/// describes.
///
/// The guest format is walked one directive at a time, and each conversion
/// writes through the pointer the same argument would have been read from by
/// `printf`. Assignment stops at the first mismatch, and the number that
/// succeeded is returned, which is what a caller tests.
pub fn sscanf(call: &mut HostCall<'_>) -> u64 {
    let text = call.cstring(call.arg(0));
    let spec = call.cstring(call.arg(1));
    let args = call.args;
    let mut arguments = Arguments::registers(&args, 2);
    let input: Vec<char> = text.chars().collect();
    let directives: Vec<char> = spec.chars().collect();
    let mut at = 0;
    let mut assigned = 0u64;
    let mut index = 0;

    while index < directives.len() {
        let directive = directives[index];
        index += 1;
        if directive != '%' {
            if directive.is_whitespace() {
                while at < input.len() && input[at].is_whitespace() {
                    at += 1;
                }
                continue;
            }
            if input.get(at) != Some(&directive) {
                return assigned;
            }
            at += 1;
            continue;
        }
        if directives.get(index) == Some(&'%') {
            index += 1;
            if input.get(at) != Some(&'%') {
                return assigned;
            }
            at += 1;
            continue;
        }
        let mut suppressed = false;
        if directives.get(index) == Some(&'*') {
            suppressed = true;
            index += 1;
        }
        let mut width = String::new();
        while index < directives.len() && directives[index].is_ascii_digit() {
            width.push(directives[index]);
            index += 1;
        }
        let width: Option<usize> = width.parse().ok();
        let mut length = String::new();
        while index < directives.len()
            && matches!(directives[index], 'h' | 'l' | 'L' | 'q' | 'j' | 'z' | 't')
        {
            length.push(directives[index]);
            index += 1;
        }
        let Some(conversion) = directives.get(index).copied() else {
            return assigned;
        };
        index += 1;

        let numeric = matches!(
            conversion,
            'd' | 'i' | 'u' | 'x' | 'X' | 'o' | 'f' | 'e' | 'g' | 'a' | 'E' | 'G'
        );
        if numeric || conversion == 's' {
            while at < input.len() && input[at].is_whitespace() {
                at += 1;
            }
        }
        let limit = width.unwrap_or(usize::MAX);

        match conversion {
            'd' | 'i' | 'u' | 'x' | 'X' | 'o' => {
                let radix = match conversion {
                    'x' | 'X' => 16,
                    'o' => 8,
                    'i' => 0,
                    _ => 10,
                };
                let begin = at;
                if at < input.len() && (input[at] == '-' || input[at] == '+') {
                    at += 1;
                }
                while at < input.len() && at - begin < limit {
                    let character = input[at];
                    let acceptable = if radix == 16 || radix == 0 {
                        character.is_ascii_hexdigit()
                    } else if radix == 8 {
                        ('0'..='7').contains(&character)
                    } else {
                        character.is_ascii_digit()
                    };
                    if !acceptable {
                        break;
                    }
                    at += 1;
                }
                let digits: String = input[begin..at].iter().collect();
                let parsed = if radix == 0 {
                    let negative = digits.starts_with('-');
                    let body = digits.trim_start_matches(['-', '+']);
                    let (radix, body) = if let Some(rest) =
                        body.strip_prefix("0x").or_else(|| body.strip_prefix("0X"))
                    {
                        (16, rest)
                    } else if body.len() > 1 && body.starts_with('0') {
                        (8, &body[1..])
                    } else {
                        (10, body)
                    };
                    i64::from_str_radix(body, radix)
                        .map(|value| if negative { -value } else { value })
                } else {
                    let body = digits.trim_start_matches('+');
                    i64::from_str_radix(body, radix)
                };
                let Ok(value) = parsed else {
                    return assigned;
                };
                if !suppressed {
                    let pointer = arguments.next_u64(call.mem);
                    let bytes = if length.contains('l') || length.contains('q') {
                        value.to_le_bytes().to_vec()
                    } else if length.contains('h') {
                        (value as i16).to_le_bytes().to_vec()
                    } else {
                        (value as i32).to_le_bytes().to_vec()
                    };
                    if call.write_bytes(pointer, &bytes) {
                        assigned += 1;
                    }
                }
            }
            'f' | 'e' | 'g' | 'a' | 'E' | 'G' => {
                let begin = at;
                while at < input.len() && at - begin < limit {
                    let character = input[at];
                    let acceptable = character.is_ascii_digit()
                        || matches!(character, '-' | '+' | '.' | 'e' | 'E');
                    if !acceptable {
                        break;
                    }
                    at += 1;
                }
                let digits: String = input[begin..at].iter().collect();
                let Ok(value) = digits.parse::<f64>() else {
                    return assigned;
                };
                if !suppressed {
                    let pointer = arguments.next_u64(call.mem);
                    let bytes = if length.contains('l') {
                        value.to_le_bytes().to_vec()
                    } else {
                        (value as f32).to_le_bytes().to_vec()
                    };
                    if call.write_bytes(pointer, &bytes) {
                        assigned += 1;
                    }
                }
            }
            's' => {
                let begin = at;
                while at < input.len() && at - begin < limit && !input[at].is_whitespace() {
                    at += 1;
                }
                if at == begin {
                    return assigned;
                }
                if !suppressed {
                    let mut bytes: Vec<u8> =
                        input[begin..at].iter().collect::<String>().into_bytes();
                    bytes.push(0);
                    let pointer = arguments.next_u64(call.mem);
                    if call.write_bytes(pointer, &bytes) {
                        assigned += 1;
                    }
                }
            }
            'c' => {
                let count = width.unwrap_or(1);
                if at + count > input.len() {
                    return assigned;
                }
                if !suppressed {
                    let token: String = input[at..at + count].iter().collect();
                    let pointer = arguments.next_u64(call.mem);
                    if call.write_bytes(pointer, token.as_bytes()) {
                        assigned += 1;
                    }
                }
                at += count;
            }
            'n' => {
                let pointer = arguments.next_u64(call.mem);
                let seen = at as i32;
                call.write_bytes(pointer, &seen.to_le_bytes());
                continue;
            }
            '[' => {
                let mut negated = false;
                if directives.get(index) == Some(&'^') {
                    negated = true;
                    index += 1;
                }
                let mut set = String::new();
                while index < directives.len() && directives[index] != ']' {
                    set.push(directives[index]);
                    index += 1;
                }
                index += 1;
                let begin = at;
                while at < input.len() && at - begin < limit {
                    let member = set.contains(input[at]);
                    if member == negated {
                        break;
                    }
                    at += 1;
                }
                if at == begin {
                    return assigned;
                }
                if !suppressed {
                    let mut bytes: Vec<u8> =
                        input[begin..at].iter().collect::<String>().into_bytes();
                    bytes.push(0);
                    let pointer = arguments.next_u64(call.mem);
                    if call.write_bytes(pointer, &bytes) {
                        assigned += 1;
                    }
                }
            }
            _ => return assigned,
        }
    }
    assigned
}

fn copy_out(call: &mut HostCall<'_>, buffer: u64, size: usize, text: &str) -> usize {
    if size == 0 || buffer == 0 {
        return 0;
    }
    let mut bytes = text.as_bytes().to_vec();
    bytes.truncate(size - 1);
    let length = bytes.len();
    bytes.push(0);
    call.write_bytes(buffer, &bytes);
    length
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::Mem;

    fn render(spec: &str, args: &[u64]) -> String {
        let mut mem = Mem::new();
        let mut arguments = Arguments::registers(args, 0);
        format(&mut mem, spec, &mut arguments)
    }

    #[test]
    fn integers_and_strings() {
        assert_eq!(render("%d", &[42]), "42");
        assert_eq!(render("%d", &[(-7i64) as u64]), "-7");
        assert_eq!(render("%x", &[255]), "ff");
        assert_eq!(render("%5d", &[42]), "   42");
        assert_eq!(render("%-5d|", &[42]), "42   |");
        assert_eq!(render("%05d", &[42]), "00042");
        assert_eq!(render("%+d", &[42]), "+42");
        assert_eq!(render("%%", &[]), "%");
    }

    #[test]
    fn precision_and_unknown_conversions() {
        assert_eq!(render("%.3d", &[7]), "007");
        assert_eq!(render("%q", &[]), "%q");
    }

    #[test]
    fn a_float_is_formatted() {
        let bits = 1.5f64.to_bits();
        assert_eq!(render("%.2f", &[bits]), "1.50");
    }
}
