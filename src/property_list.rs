/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Shared property-list decoding for bundle metadata and Foundation.
use plist::{Error, Value};
use quick_xml::{events::Event, Reader};
use std::io::Cursor;

pub(crate) fn read(data: &[u8]) -> Result<Value, String> {
    // plist's ASCII reader tokenizes <de ad> as two strings. Parse old-style
    // documents containing data before that lossy conversion.
    let input = data.trim_ascii();
    let standalone_data = input
        .strip_prefix(b"<")
        .and_then(|rest| rest.strip_suffix(b">"))
        .is_some_and(|body| {
            body.iter()
                .all(|c| c.is_ascii_whitespace() || c.is_ascii_hexdigit())
        });
    if standalone_data
        || (matches!(input.first(), Some(b'{' | b'(' | b'/')) && input.contains(&b'<'))
    {
        let mut parser = OpenStep(input);
        let value = parser.value(0).ok_or("Malformed OpenStep property list")?;
        if !parser.skip_space()?.is_empty() {
            return Err("Trailing OpenStep property list data".into());
        }
        return Ok(value);
    }
    Value::from_reader(Cursor::new(data))
        .or_else(|error| read_xml_prefix(data).ok_or(error))
        .map_err(|err| err.to_string())
}

// https://github.com/apple-oss-distributions/CF/blob/main/CFOldStylePList.c
struct OpenStep<'a>(&'a [u8]);

impl<'a> OpenStep<'a> {
    fn skip_space(&mut self) -> Result<&'a [u8], &'static str> {
        loop {
            self.0 = self.0.trim_ascii_start();
            if self.0.starts_with(b"//") {
                let end = self.0.iter().position(|c| matches!(c, b'\r' | b'\n'));
                self.0 = &self.0[end.unwrap_or(self.0.len())..];
            } else if let Some(rest) = self.0.strip_prefix(b"/*") {
                let end = rest
                    .windows(2)
                    .position(|w| w == b"*/")
                    .ok_or("Unclosed comment")?;
                self.0 = &rest[end + 2..];
            } else {
                return Ok(self.0);
            }
        }
    }

    fn take(&mut self, c: u8) -> bool {
        if let Some(rest) = self.0.strip_prefix(&[c]) {
            self.0 = rest;
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > 128 {
            return None;
        }
        let token = self.skip_space().ok()?;
        match *token.first()? {
            b'<' => {
                let end = token.iter().position(|&c| c == b'>')?;
                let mut hex = &token[1..end];
                let mut bytes = Vec::new();
                while !hex.trim_ascii_start().is_empty() {
                    hex = hex.trim_ascii_start();
                    let pair = std::str::from_utf8(hex.get(..2)?).ok()?;
                    if !pair.bytes().all(|c| c.is_ascii_hexdigit()) {
                        return None;
                    }
                    bytes.push(u8::from_str_radix(pair, 16).ok()?);
                    hex = &hex[2..];
                }
                self.0 = &token[end + 1..];
                Some(Value::Data(bytes))
            }
            b'(' => {
                self.0 = &token[1..];
                let mut array = Vec::new();
                self.skip_space().ok()?;
                while !self.take(b')') {
                    array.push(self.value(depth + 1)?);
                    self.skip_space().ok()?;
                    if !self.take(b',') {
                        self.take(b')').then_some(())?;
                        break;
                    }
                    self.skip_space().ok()?;
                }
                Some(Value::Array(array))
            }
            b'{' => {
                self.0 = &token[1..];
                let mut dict = plist::Dictionary::new();
                self.skip_space().ok()?;
                while !self.take(b'}') {
                    let key = self.value(depth + 1)?.into_string()?;
                    self.skip_space().ok()?;
                    self.take(b'=').then_some(())?;
                    dict.insert(key, self.value(depth + 1)?);
                    self.skip_space().ok()?;
                    if !self.take(b';') {
                        self.take(b'}').then_some(())?;
                        break;
                    }
                    self.skip_space().ok()?;
                }
                Some(Value::Dictionary(dict))
            }
            quote @ (b'"' | b'\'') => {
                let mut i = 1;
                while *token.get(i)? != quote {
                    i += if token[i] == b'\\' { 2 } else { 1 };
                }
                self.0 = &token[i + 1..];
                Value::from_reader_ascii(&token[..=i]).ok()
            }
            _ => {
                let end = token
                    .iter()
                    .position(|c| c.is_ascii_whitespace() || b"=;,(){}".contains(c))?;
                if end == 0 {
                    return None;
                }
                self.0 = &token[end..];
                Some(Value::String(
                    std::str::from_utf8(&token[..end]).ok()?.into(),
                ))
            }
        }
    }
}

pub(crate) fn read_xml(data: &[u8]) -> Result<Value, Error> {
    Value::from_reader_xml(data).or_else(|error| read_xml_prefix(data).ok_or(error))
}

/// Apple's parseXMLPropertyList returns after parsing the first XML element.
/// Some bundles contain extra text after that element. On failure, retry the
/// complete element with the same plist decoder, so invalid contents inside
/// the element still fail. Match XML tokens to handle comments and nesting.
/// https://github.com/apple-oss-distributions/CF/blob/main/CFPropertyList.c#L2194-L2225
fn read_xml_prefix(data: &[u8]) -> Option<Value> {
    let mut reader = Reader::from_reader(data);
    loop {
        match reader.read_event().ok()? {
            Event::Start(tag) => {
                reader.read_to_end(tag.name()).ok()?;
                break;
            }
            Event::Empty(_) => break,
            Event::Decl(_) | Event::DocType(_) | Event::PI(_) | Event::Comment(_) => {}
            Event::Text(text) if text.as_ref().iter().all(u8::is_ascii_whitespace) => {}
            _ => return None,
        }
    }
    let end = usize::try_from(reader.buffer_position()).ok()?;
    if end >= data.len() {
        return None;
    }
    Value::from_reader_xml(&data[..end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openstep_data_is_distinct_from_quoted_text() {
        let list = read(br#"(/* comment */ <De ad>, "<de ad>", <>)"#).unwrap();
        let values = list.as_array().unwrap();
        assert_eq!(values[0], Value::Data(vec![0xde, 0xad]));
        assert_eq!(values[1].as_string(), Some("<de ad>"));
        assert_eq!(values[2], Value::Data(Vec::new()));
        assert!(read(b"(<F>)").is_err());
        assert!(read(b"(<zz>)").is_err());
    }

    #[test]
    fn accepts_trailing_data_after_complete_xml_root() {
        let data = b"<?xml version='1.0'?><plist><dict><!-- </plist> --><key>k</key>\
                     <string>v</string></dict></plist>\nextra <invalid";
        for value in [read(data), read_xml(data)] {
            assert_eq!(
                value.unwrap().as_dictionary().unwrap()["k"].as_string(),
                Some("v")
            );
        }
    }

    #[test]
    fn rejects_invalid_contents_before_end_of_xml_root() {
        for data in [
            &b"<plist><dict><key>k</key></dict></plist>extra"[..],
            b"<plist><array></dict></plist>extra",
            b"<plist><array></array>extra",
        ] {
            assert!(read(data).is_err());
            assert!(read_xml(data).is_err());
        }
    }
}
