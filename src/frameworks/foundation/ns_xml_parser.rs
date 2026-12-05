/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! NSXMLParser.

use super::ns_string::from_rust_string;
use super::NSUInteger;
use crate::environment::Environment;
use crate::mem::ConstVoidPtr;
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release, retain,
    ClassExports, HostObject, NSZonePtr, SEL,
};
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;

/// Maximum consecutive errors before giving up on recovery.
const MAX_CONSECUTIVE_ERRORS: usize = 50;

#[derive(Default)]
struct NSXMLParserHostObject {
    data: id,
    delegate: id,
    error: id, // NSError*
    should_resolve_external_entities: bool,
    should_process_namespaces: bool,
    should_report_namespace_prefixes: bool,
    /// Set by `-abortParsing`; checked between events so a delegate can stop
    /// a long document without unwinding through quick-xml.
    aborted: bool,
}
impl HostObject for NSXMLParserHostObject {}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSXMLParser: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(NSXMLParserHostObject {
        data: nil,
        delegate: nil,
        error: nil,
        should_resolve_external_entities: false,
        should_process_namespaces: false,
        should_report_namespace_prefixes: false,
        aborted: false,
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithContentsOfURL:(id)url { // NSURL *
    let data: id = msg_class![env; NSData dataWithContentsOfURL:url];
    msg![env; this initWithData:data]
}

- (id)initWithData:(id)data { // NSData *
    if data == nil {
        release(env, this);
        return nil;
    }
    retain(env, data);
    env.objc.borrow_mut::<NSXMLParserHostObject>(this).data = data;
    this
}

- (())setDelegate:(id)delegate {
    env.objc.borrow_mut::<NSXMLParserHostObject>(this).delegate = delegate;
}
- (id)delegate {
    env.objc.borrow::<NSXMLParserHostObject>(this).delegate
}

- (())setShouldResolveExternalEntities:(bool)should_resolve {
        env.objc.borrow_mut::<NSXMLParserHostObject>(this).should_resolve_external_entities = should_resolve;
}
- (())setShouldProcessNamespaces:(bool)should {
    env.objc
        .borrow_mut::<NSXMLParserHostObject>(this)
        .should_process_namespaces = should;
}
- (bool)shouldProcessNamespaces {
    env.objc
        .borrow::<NSXMLParserHostObject>(this)
        .should_process_namespaces
}

- (())setShouldReportNamespacePrefixes:(bool)should {
    env.objc
        .borrow_mut::<NSXMLParserHostObject>(this)
        .should_report_namespace_prefixes = should;
}
- (bool)shouldReportNamespacePrefixes {
    env.objc
        .borrow::<NSXMLParserHostObject>(this)
        .should_report_namespace_prefixes
}

- (id)parserError {
    env.objc.borrow::<NSXMLParserHostObject>(this).error
}

- (bool)parse {
    // Every parse starts with a clean abort flag: a previous delegate may
    // have aborted an earlier run, and Apple lets the same parser be reused.
    env.objc
        .borrow_mut::<NSXMLParserHostObject>(this)
        .aborted = false;

    let data = env.objc.borrow::<NSXMLParserHostObject>(this).data;

    if data == nil {
        log!("NSXMLParser: data is nil, cannot parse!");
        let error = make_parse_error(env, 0, "Data is nil".to_string());
        env.objc.borrow_mut::<NSXMLParserHostObject>(this).error = error;
        return false;
    }

    let bytes: ConstVoidPtr = msg![env; data bytes];
    let length: NSUInteger = msg![env; data length];

    if length == 0 {
        let error = make_parse_error(env, 0, "Data is empty".to_string());
        env.objc.borrow_mut::<NSXMLParserHostObject>(this).error = error;
        return false;
    }

    log_dbg!("Parsing XML data ({} bytes)...", length);
    let bytes: &[u8] = env.mem.bytes_at_mut(bytes.cast().cast_mut(), length);
    let decoded_xml = decode_xml_bytes_lenient(bytes);

    // ── Phase 1: Collect events with lenient parsing ──────────────────
    let mut reader = Reader::from_str(&decoded_xml);

    // KEY FIX: Disable strict end-tag matching. Many iOS game XML files
    // have mismatched tags (e.g. <Object> closed with </Resources>).
    // Apple's NSXMLParser is also lenient about this in practice.
    reader.config_mut().check_end_names = false;
    // Trim whitespace in closing tag names for extra robustness.
    reader.config_mut().trim_markup_names_in_closing_tags = true;
    // Allow unescaped '&' in sloppy game XML files instead of failing.
    reader.config_mut().allow_dangling_amp = true;

    let mut events: Vec<Event<'_>> = Vec::new();
    let mut had_error = false;
    let mut error_position: i32 = 0;
    let mut error_message: String = String::new();
    let mut consecutive_errors: usize = 0;

    loop {
        // `-abortParsing` is documented as stopping the parser at the next
        // opportunity. Check between events so we do not materialise the
        // rest of a large document after the delegate asked us to stop.
        if env.objc.borrow::<NSXMLParserHostObject>(this).aborted {
            had_error = true;
            error_position = reader.error_position() as i32;
            error_message = String::from("Parser aborted by delegate");
            break;
        }
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(e) => {
                events.push(e.into_owned());
                consecutive_errors = 0;
            }
            Err(e) => {
                let pos = reader.error_position();
                log!(
                    "XML Parse Error at position {}: {:?} (attempting recovery, event count so far: {})",
                    pos,
                    e,
                    events.len()
                );

                // Remember the first error for reporting
                if !had_error {
                    had_error = true;
                    error_position = pos as i32;
                    error_message = format!("{:?}", e);
                }

                consecutive_errors += 1;
                if consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                    log!(
                        "XML Parse: {} consecutive errors, stopping recovery at position {}",
                        consecutive_errors,
                        pos
                    );
                    break;
                }

                // For MismatchedEndTag and similar structural errors,
                // quick_xml has already consumed the problematic token,
                // so continuing is safe. For other errors (e.g. invalid
                // bytes), the reader may re-try the same position, which
                // is why we limit consecutive errors above.
                continue;
            }
        }
    }

    log_dbg!(
        "XML event collection complete: {} events, had_error={}",
        events.len(),
        had_error
    );

    if env.objc.borrow::<NSXMLParserHostObject>(this).aborted {
        let error = make_aborted_error(env);
        env.objc.borrow_mut::<NSXMLParserHostObject>(this).error = error;
        let delegate = env.objc.borrow::<NSXMLParserHostObject>(this).delegate;

        let sel_err: SEL = env.objc.register_host_selector(
            "parser:parseErrorOccurred:".to_string(),
            &mut env.mem,
        );
        if delegate != nil && msg![env; delegate respondsToSelector:sel_err] {
            let err = env.objc.borrow::<NSXMLParserHostObject>(this).error;
            () = msg![env; delegate parser:this parseErrorOccurred:err];
        }
        return false;
    }

    // ── Phase 2: Deliver events to delegate ───────────────────────────
    let delegate = env.objc.borrow::<NSXMLParserHostObject>(this).delegate;

    let sel_did_start: SEL = env.objc.register_host_selector(
        "parserDidStartDocument:".to_string(),
        &mut env.mem,
    );
    if delegate != nil && msg![env; delegate respondsToSelector:sel_did_start] {
        () = msg![env; delegate parserDidStartDocument:this];
    }

    let mut delivery_aborted = false;
    let mut pending_text = String::new();
    for event in &events {
        if env.objc.borrow::<NSXMLParserHostObject>(this).aborted {
            delivery_aborted = true;
            break;
        }
        match event {
            Event::Text(e) => {
                let text = e.as_ref();
                if !text.is_empty() && text != "\0" {
                    pending_text.push_str(text);
                }
                continue;
            }
            Event::GeneralRef(e) => {
                pending_text.push_str(&resolve_general_ref(e));
                continue;
            }
            _ => {
                if !pending_text.is_empty() {
                    let text = std::mem::take(&mut pending_text);
                    let sel_chars: SEL = env.objc.register_host_selector(
                        "parser:foundCharacters:".to_string(),
                        &mut env.mem,
                    );
                    if delegate != nil && msg![env; delegate respondsToSelector:sel_chars] {
                        let chars = from_rust_string(env, text);
                        let chars = autorelease(env, chars);
                        () = msg![env; delegate parser:this foundCharacters:chars];
                    }
                    if env.objc.borrow::<NSXMLParserHostObject>(this).aborted {
                        delivery_aborted = true;
                        break;
                    }
                }
            }
        }
        match event {
            Event::Empty(e) => {
                let name = e.local_name().as_ref().to_owned();
                let name_id: id = from_rust_string(env, name);
                let name_id = autorelease(env, name_id);

                let sel_start: SEL = env.objc.register_host_selector(
                    "parser:didStartElement:namespaceURI:qualifiedName:attributes:".to_string(),
                    &mut env.mem,
                );
                if delegate != nil && msg![env; delegate respondsToSelector:sel_start] {
                    let dict = build_attributes_dict(env, e);
                    () = msg![env; delegate parser:this
                                   didStartElement:name_id
                                      namespaceURI:nil
                                     qualifiedName:name_id
                                        attributes:dict];
                }

                let sel_end: SEL = env.objc.register_host_selector(
                    "parser:didEndElement:namespaceURI:qualifiedName:".to_string(),
                    &mut env.mem,
                );
                if delegate != nil && msg![env; delegate respondsToSelector:sel_end] {
                    () = msg![env; delegate parser:this
                                     didEndElement:name_id
                                      namespaceURI:nil
                                     qualifiedName:name_id];
                }
            }
            Event::Start(e) => {
                let name = e.local_name().as_ref().to_owned();
                let name_id: id = from_rust_string(env, name);
                let name_id = autorelease(env, name_id);

                let sel_start: SEL = env.objc.register_host_selector(
                    "parser:didStartElement:namespaceURI:qualifiedName:attributes:".to_string(),
                    &mut env.mem,
                );
                if delegate != nil && msg![env; delegate respondsToSelector:sel_start] {
                    let dict = build_attributes_dict(env, e);
                    () = msg![env; delegate parser:this
                                   didStartElement:name_id
                                      namespaceURI:nil
                                     qualifiedName:name_id
                                        attributes:dict];
                }
            }
            Event::End(e) => {
                let name = e.local_name().as_ref().to_owned();
                let name_id: id = from_rust_string(env, name);
                let name_id = autorelease(env, name_id);

                let sel_end: SEL = env.objc.register_host_selector(
                    "parser:didEndElement:namespaceURI:qualifiedName:".to_string(),
                    &mut env.mem,
                );
                if delegate != nil && msg![env; delegate respondsToSelector:sel_end] {
                    () = msg![env; delegate parser:this
                                     didEndElement:name_id
                                      namespaceURI:nil
                                     qualifiedName:name_id];
                }
            }
            Event::CData(e) => {
                let text = e.as_ref().to_owned();
                if !text.is_empty() {
                    let sel_chars: SEL = env.objc.register_host_selector(
                        "parser:foundCharacters:".to_string(),
                        &mut env.mem,
                    );
                    if delegate != nil && msg![env; delegate respondsToSelector:sel_chars] {
                        let text_id = from_rust_string(env, text);
                        let text_id = autorelease(env, text_id);
                        () = msg![env; delegate parser:this foundCharacters:text_id];
                    }
                }
            }
            Event::Comment(e) => {
                let comment = e.as_ref().to_owned();
                let sel_comment: SEL = env.objc.register_host_selector(
                    "parser:foundComment:".to_string(),
                    &mut env.mem,
                );
                if delegate != nil && msg![env; delegate respondsToSelector:sel_comment] {
                    let comment_id = from_rust_string(env, comment);
                    let comment_id = autorelease(env, comment_id);
                    () = msg![env; delegate parser:this foundComment:comment_id];
                }
            }
            _ => {}
        }
    }

    if !delivery_aborted && !pending_text.is_empty() {
        let sel_chars: SEL = env.objc.register_host_selector(
            "parser:foundCharacters:".to_string(),
            &mut env.mem,
        );
        if delegate != nil && msg![env; delegate respondsToSelector:sel_chars] {
            let chars = from_rust_string(env, pending_text);
            let chars = autorelease(env, chars);
            () = msg![env; delegate parser:this foundCharacters:chars];
        }
        if env.objc.borrow::<NSXMLParserHostObject>(this).aborted {
            delivery_aborted = true;
        }
    }

    if delivery_aborted {
        let error = make_aborted_error(env);
        env.objc.borrow_mut::<NSXMLParserHostObject>(this).error = error;
        let sel_err: SEL = env.objc.register_host_selector(
            "parser:parseErrorOccurred:".to_string(),
            &mut env.mem,
        );
        if delegate != nil && msg![env; delegate respondsToSelector:sel_err] {
            let err = env.objc.borrow::<NSXMLParserHostObject>(this).error;
            () = msg![env; delegate parser:this parseErrorOccurred:err];
        }
        return false;
    }

    // ── Phase 3: Finalize ─────────────────────────────────────────────
    let sel_did_end: SEL = env.objc.register_host_selector(
        "parserDidEndDocument:".to_string(),
        &mut env.mem,
    );
    if delegate != nil && msg![env; delegate respondsToSelector:sel_did_end] {
        () = msg![env; delegate parserDidEndDocument:this];
    }

    // If there was an error, report it to the delegate but still return
    // true if we managed to collect events. This matches the behaviour
    // where the game gets its data AND is informed about the problem.
    if had_error {
        let error = make_parse_error(env, error_position, error_message);
        env.objc.borrow_mut::<NSXMLParserHostObject>(this).error = error;

        let sel_err: SEL = env.objc.register_host_selector(
            "parser:parseErrorOccurred:".to_string(),
            &mut env.mem,
        );
        if delegate != nil && msg![env; delegate respondsToSelector:sel_err] {
            let err = env.objc.borrow::<NSXMLParserHostObject>(this).error;
            () = msg![env; delegate parser:this parseErrorOccurred:err];
        }

        // Return true if we collected events — the game can use partial data.
        // Return false only if we collected nothing at all.
        if events.is_empty() {
            return false;
        }
    }

    true
}

- (())abortParsing {
    // <https://developer.apple.com/documentation/foundation/nsxmlparser/1408131-abortparsing>
    env.objc
        .borrow_mut::<NSXMLParserHostObject>(this)
        .aborted = true;
}

- (bool)shouldResolveExternalEntities {
        env.objc.borrow::<NSXMLParserHostObject>(this).should_resolve_external_entities
}

- (())dealloc {
    let &NSXMLParserHostObject { data, error, .. } = env.objc.borrow(this);
    release(env, data);
    release(env, error);
    env.objc.dealloc_object(this, &mut env.mem);
}

@end

};

// =========================================================================
// MARK: - Helper functions
// =========================================================================

pub(crate) fn resolve_general_ref(r: &quick_xml::events::BytesRef<'_>) -> String {
    if let Ok(Some(ch)) = r.resolve_char_ref() {
        return ch.to_string();
    }
    if let Some(s) = quick_xml::escape::resolve_xml_entity(r.as_ref()) {
        return s.to_owned();
    }
    format!("&{};", r.as_ref())
}

pub(crate) fn decode_xml_bytes_lenient(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;

    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        if let Ok(s) = std::str::from_utf8(rest) {
            return Cow::Borrowed(s);
        }
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        let units = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]));
        return Cow::Owned(
            char::decode_utf16(units)
                .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
        );
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        let units = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]));
        return Cow::Owned(
            char::decode_utf16(units)
                .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
        );
    } else if let Ok(s) = std::str::from_utf8(bytes) {
        return Cow::Borrowed(s);
    }

    // Heuristic for BOM-less UTF-16LE / UTF-16BE (`<\0?\0` or `\0<\0?`)
    if bytes.len() >= 4 && bytes[0] == b'<' && bytes[1] == 0 {
        let units = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]));
        return Cow::Owned(
            char::decode_utf16(units)
                .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
        );
    }
    if bytes.len() >= 4 && bytes[0] == 0 && bytes[1] == b'<' {
        let units = bytes
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]));
        return Cow::Owned(
            char::decode_utf16(units)
                .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
        );
    }

    // Check XML prolog for `encoding="..."` (e.g. ISO-8859-1, Windows-1252, Shift_JIS)
    let header_end = bytes.len().min(256);
    if let Some(enc_label) = extract_xml_encoding_label(&bytes[..header_end]) {
        if let Some(encoding) = encoding_rs::Encoding::for_label(enc_label) {
            let (cow, _, _) = encoding.decode(bytes);
            return Cow::Owned(cow.into_owned());
        }
    }

    // Fallback: Windows-1252 is a superset of ISO-8859-1 / Latin-1 and maps every
    // single byte 0x80..=0xFF to a valid Unicode scalar without U+FFFD loss!
    let (cow, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
    Cow::Owned(cow.into_owned())
}

fn extract_xml_encoding_label(header: &[u8]) -> Option<&[u8]> {
    let end = header.windows(2).position(|w| w == b"?>")?;
    let prolog = &header[..end];
    let pos = prolog
        .windows(8)
        .position(|w| w.eq_ignore_ascii_case(b"encoding"))?;
    let mut rest = &prolog[pos + 8..];
    while let Some((&b, tail)) = rest.split_first() {
        if b.is_ascii_whitespace() {
            rest = tail;
        } else {
            break;
        }
    }
    let (&eq, mut rest) = rest.split_first()?;
    if eq != b'=' {
        return None;
    }
    while let Some((&b, tail)) = rest.split_first() {
        if b.is_ascii_whitespace() {
            rest = tail;
        } else {
            break;
        }
    }
    let (&quote, rest) = rest.split_first()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let close = rest.iter().position(|&b| b == quote)?;
    Some(&rest[..close])
}

/// Build an NSDictionary from XML element attributes, gracefully skipping
/// any attributes that fail to parse (bad UTF-8, unescape errors, etc.).
fn build_attributes_dict(env: &mut Environment, e: &BytesStart) -> id {
    let dict: id = msg_class![env; NSMutableDictionary new];

    for attr_result in e.attributes() {
        let attr = match attr_result {
            Ok(a) => a,
            Err(_) => {
                log_dbg!("XML: skipping malformed attribute");
                continue;
            }
        };

        let key_str = attr.key.local_name().as_ref().to_owned();
        let val_str = match quick_xml::escape::unescape(attr.value.as_ref()) {
            Ok(v) => v.into_owned(),
            Err(_) => {
                // Preserve values containing unresolved entities.
                attr.value.into_owned()
            }
        };

        let key = from_rust_string(env, key_str);
        let val = from_rust_string(env, val_str);
        () = msg![env; dict setObject:val forKey:key];
        release(env, key);
        release(env, val);
    }

    autorelease(env, dict)
}

/// `NSXMLParserDelegateAborted` is one of NSXMLParserError's documented
/// codes (512); `-abortParsing` must make `-parse` report this error.
/// <https://developer.apple.com/documentation/foundation/nsxmlparsererror>
fn make_aborted_error(env: &mut Environment) -> id {
    make_parse_error(env, 512, String::from("Parser aborted"))
}

fn make_parse_error(env: &mut Environment, code: i32, message: String) -> id {
    let domain = from_rust_string(env, "NSXMLParserErrorDomain".to_string());
    let domain = autorelease(env, domain);

    let desc_key = from_rust_string(env, "NSLocalizedDescription".to_string());
    let desc_key = autorelease(env, desc_key);
    let desc_val = from_rust_string(env, message);
    let desc_val = autorelease(env, desc_val);

    let user_info: id = msg_class![env; NSMutableDictionary new];
    let user_info = autorelease(env, user_info);
    () = msg![env; user_info setObject:desc_val forKey:desc_key];

    let error: id = msg_class![env; NSError errorWithDomain:domain
                                                        code:code
                                                    userInfo:user_info];
    retain(env, error);
    error
}
