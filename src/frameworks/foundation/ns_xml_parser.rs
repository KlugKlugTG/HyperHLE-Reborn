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

    // ── Phase 1: Collect events with lenient parsing ──────────────────
    let mut reader = Reader::from_reader(bytes);

    // KEY FIX: Disable strict end-tag matching. Many iOS game XML files
    // have mismatched tags (e.g. <Object> closed with </Resources>).
    // Apple's NSXMLParser is also lenient about this in practice.
    reader.config_mut().check_end_names = false;
    // Trim whitespace in closing tag names for extra robustness.
    reader.config_mut().trim_markup_names_in_closing_tags = true;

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

    let mut scopes: Vec<Vec<(String, String)>> = Vec::new();
    let mut delivery_aborted = false;
    for event in &events {
        if env.objc.borrow::<NSXMLParserHostObject>(this).aborted {
            delivery_aborted = true;
            break;
        }
        match event {
            Event::Empty(e) => {
                start_element(env, this, delegate, e, &mut scopes);
                end_element(env, this, delegate, e.name().as_ref(), &mut scopes);
            }
            Event::Text(e) => {
                if let Some(text) = safe_decode_text(e) {
                    if !text.is_empty() && text != "\0" {
                        let sel_chars: SEL = env.objc.register_host_selector(
                            "parser:foundCharacters:".to_string(),
                            &mut env.mem,
                        );
                        if delegate != nil && msg![env; delegate respondsToSelector:sel_chars] {
                            let chars = from_rust_string(env, text);
                            let chars = autorelease(env, chars);
                            () = msg![env; delegate parser:this foundCharacters:chars];
                        }
                    }
                }
            }
            Event::Start(e) => {
                start_element(env, this, delegate, e, &mut scopes);
            }
            Event::End(e) => {
                end_element(env, this, delegate, e.name().as_ref(), &mut scopes);
            }
            Event::CData(e) => {
                if let Ok(text) = e.decode() {
                    let text = text.to_string();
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
            }
            Event::Comment(e) => {
                if let Ok(comment) = e.decode() {
                    let comment = comment.to_string();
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
            }
            _ => {}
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

/// What the delegate is told about an element's name. Without
/// `shouldProcessNamespaces` a name keeps its prefix, and there is neither a
/// namespace nor a qualified name.
/// <https://github.com/swiftlang/swift-corelibs-foundation/blob/main/Sources/FoundationXML/XMLParser.swift>
#[derive(Debug, PartialEq, Eq)]
struct ElementName {
    element: String,
    namespace: Option<String>,
    qualified: Option<String>,
}

fn element_name(
    qualified: &str,
    process_namespaces: bool,
    scopes: &[Vec<(String, String)>],
) -> ElementName {
    if !process_namespaces {
        return ElementName {
            element: qualified.to_string(),
            namespace: None,
            qualified: None,
        };
    }
    let (prefix, local) = qualified.split_once(':').unwrap_or(("", qualified));
    let uri = scopes
        .iter()
        .rev()
        .flat_map(|scope| scope.iter().rev())
        .find(|(known, _)| known == prefix)
        .map(|(_, uri)| uri.clone());
    ElementName {
        element: local.to_string(),
        namespace: Some(uri.unwrap_or_default()),
        qualified: Some(qualified.to_string()),
    }
}

/// The prefix that an attribute declares: `Some("")` for `xmlns`.
fn declared_prefix(attribute: &str) -> Option<&str> {
    match attribute.strip_prefix("xmlns") {
        Some("") => Some(""),
        Some(rest) => rest.strip_prefix(':'),
        None => None,
    }
}

fn optional_string(env: &mut Environment, string: Option<String>) -> id {
    match string {
        Some(string) => {
            let string = from_rust_string(env, string);
            autorelease(env, string)
        }
        None => nil,
    }
}

fn start_element(
    env: &mut Environment,
    parser: id,
    delegate: id,
    event: &BytesStart,
    scopes: &mut Vec<Vec<(String, String)>>,
) {
    let host = env.objc.borrow::<NSXMLParserHostObject>(parser);
    let process = host.should_process_namespaces;
    let report = host.should_report_namespace_prefixes;

    let (declared, attributes): (Vec<_>, Vec<_>) = read_attributes(event)
        .into_iter()
        .partition(|(name, _)| declared_prefix(name).is_some());
    let scope: Vec<(String, String)> = declared
        .iter()
        .map(|(name, uri)| (declared_prefix(name).unwrap().to_string(), uri.clone()))
        .collect();
    if report {
        let sel: SEL = env.objc.register_host_selector(
            "parser:didStartMappingPrefix:toURI:".to_string(),
            &mut env.mem,
        );
        if delegate != nil && msg![env; delegate respondsToSelector:sel] {
            for (prefix, uri) in &scope {
                let prefix = optional_string(env, Some(prefix.clone()));
                let uri = optional_string(env, Some(uri.clone()));
                () = msg![env; delegate parser:parser didStartMappingPrefix:prefix toURI:uri];
            }
        }
    }
    scopes.push(scope);

    let sel: SEL = env.objc.register_host_selector(
        "parser:didStartElement:namespaceURI:qualifiedName:attributes:".to_string(),
        &mut env.mem,
    );
    if delegate == nil || !msg![env; delegate respondsToSelector:sel] {
        return;
    }
    let qualified = String::from_utf8_lossy(event.name().as_ref()).into_owned();
    let name = element_name(&qualified, process, scopes);
    let element = optional_string(env, Some(name.element));
    let namespace = optional_string(env, name.namespace);
    let qualified = optional_string(env, name.qualified);

    let dict: id = msg_class![env; NSMutableDictionary dictionary];
    let declared = if process { Vec::new() } else { declared };
    for (key, value) in declared.into_iter().chain(attributes) {
        let key = from_rust_string(env, key);
        let value = from_rust_string(env, value);
        () = msg![env; dict setObject:value forKey:key];
        release(env, key);
        release(env, value);
    }
    () = msg![env; delegate parser:parser
                   didStartElement:element
                      namespaceURI:namespace
                     qualifiedName:qualified
                        attributes:dict];
}

fn end_element(
    env: &mut Environment,
    parser: id,
    delegate: id,
    name: &[u8],
    scopes: &mut Vec<Vec<(String, String)>>,
) {
    let host = env.objc.borrow::<NSXMLParserHostObject>(parser);
    let process = host.should_process_namespaces;
    let report = host.should_report_namespace_prefixes;

    let sel: SEL = env.objc.register_host_selector(
        "parser:didEndElement:namespaceURI:qualifiedName:".to_string(),
        &mut env.mem,
    );
    if delegate != nil && msg![env; delegate respondsToSelector:sel] {
        let name = element_name(&String::from_utf8_lossy(name), process, scopes);
        let element = optional_string(env, Some(name.element));
        let namespace = optional_string(env, name.namespace);
        let qualified = optional_string(env, name.qualified);
        () = msg![env; delegate parser:parser
                         didEndElement:element
                          namespaceURI:namespace
                         qualifiedName:qualified];
    }

    let scope = scopes.pop().unwrap_or_default();
    if !report {
        return;
    }
    let sel: SEL = env.objc.register_host_selector(
        "parser:didEndMappingPrefix:".to_string(),
        &mut env.mem,
    );
    if delegate != nil && msg![env; delegate respondsToSelector:sel] {
        for (prefix, _) in scope {
            let prefix = optional_string(env, Some(prefix));
            () = msg![env; delegate parser:parser didEndMappingPrefix:prefix];
        }
    }
}

/// Safely decode text from a Text event, returning None on failure.
fn safe_decode_text(e: &quick_xml::events::BytesText<'_>) -> Option<String> {
    e.decode().ok().map(|cow| cow.to_string())
}

/// An element's attributes by their full names, without any that cannot be
/// read.
fn read_attributes(event: &BytesStart) -> Vec<(String, String)> {
    let mut attributes = Vec::new();
    for attribute in event.attributes() {
        let Ok(attribute) = attribute else {
            log_dbg!("XML: skipping malformed attribute");
            continue;
        };
        let name = String::from_utf8_lossy(attribute.key.as_ref()).into_owned();
        let value = match attribute.unescape_value() {
            Ok(value) => value.into_owned(),
            Err(_) => String::from_utf8_lossy(attribute.value.as_ref()).into_owned(),
        };
        attributes.push((name, value));
    }
    attributes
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_keep_their_prefix_unless_namespaces_are_processed() {
        let Ok(Event::Empty(event)) =
            Reader::from_str(r##"<use xlink:href="#Block" xmlns:a="b" x="1"/>"##).read_event()
        else {
            panic!();
        };
        let attributes = read_attributes(&event);
        assert_eq!(attributes[0], ("xlink:href".into(), "#Block".into()));
        assert_eq!(attributes[2], ("x".into(), "1".into()));
        assert_eq!(declared_prefix(&attributes[1].0), Some("a"));
        assert_eq!(declared_prefix("xmlns"), Some(""));
        assert_eq!(declared_prefix("xmlnsa"), None);
        assert_eq!(declared_prefix("xlink:href"), None);

        let scopes = vec![
            vec![(String::new(), "outer".into()), ("a".into(), "one".into())],
            vec![("a".into(), "two".into())],
        ];
        let plain = element_name("a:item", false, &scopes);
        assert_eq!(plain.element, "a:item");
        assert_eq!((plain.namespace, plain.qualified), (None, None));
        let split = element_name("a:item", true, &scopes);
        assert_eq!(split.element, "item");
        assert_eq!(split.namespace.as_deref(), Some("two"));
        assert_eq!(split.qualified.as_deref(), Some("a:item"));
        let default = element_name("item", true, &scopes);
        assert_eq!(default.namespace.as_deref(), Some("outer"));
        let unknown = element_name("b:item", true, &scopes);
        assert_eq!(unknown.namespace.as_deref(), Some(""));
    }
}
