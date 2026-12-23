/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Stub for `MobileCoreServices.framework/MobileCoreServices`.
//!
//! On iOS, MobileCoreServices is the umbrella for Uniform Type Identifier
//! types and constants (`UTType*`, `kUTType*`). It is pulled in transitively
//! by all sorts of high-level UIKit APIs — `UIDocumentInteractionController`,
//! `MFMailComposeViewController`, `UIImagePickerController` — so most apps
//! end up listing it in their Mach-O dependency table even when they never
//! call any UTType function directly.
//!
//! Without a [crate::dyld::HostDylib] entry for the path
//! `/System/Library/Frameworks/MobileCoreServices.framework/`
//! `MobileCoreServices`,
//! touchHLE prints a `Warning: app binary depends on unimplemented or missing
//! dylib …` at startup, which can spook users into reporting otherwise-fine
//! apps as broken (e.g. HyperHLE appdb report #23, Mutant Fridge).
//!
//! This compatibility layer covers the common tag/identifier conversions and
//! exports frequently referenced constants. Less common UTType mappings can be
//! added here as apps exercise them.

use crate::dyld::{ConstantExports, FunctionExports, HostConstant};
use crate::frameworks::foundation::ns_string::{from_rust_string, to_rust_string};
use crate::objc::id;
use crate::Environment;
use crate::export_c_func;

fn uti_for_tag(tag_class: &str, tag: &str) -> Option<&'static str> {
    let tag = tag.to_ascii_lowercase();
    if tag_class.contains("filename-extension") {
        Some(match tag.as_str() {
            "jpg" | "jpeg" => "public.jpeg",
            "png" => "public.png",
            "gif" => "com.compuserve.gif",
            "tif" | "tiff" => "public.tiff",
            "bmp" => "com.microsoft.bmp",
            "pdf" => "com.adobe.pdf",
            "txt" => "public.plain-text",
            "html" | "htm" => "public.html",
            "json" => "public.json",
            "xml" => "public.xml",
            "mp3" => "public.mp3",
            "mp4" => "public.mpeg-4",
            "mov" => "com.apple.quicktime-movie",
            "wav" => "com.microsoft.waveform-audio",
            "zip" => "public.zip-archive",
            _ => return None,
        })
    } else if tag_class.contains("mime-type") {
        Some(match tag.as_str() {
            "image/jpeg" => "public.jpeg",
            "image/png" => "public.png",
            "image/gif" => "com.compuserve.gif",
            "application/pdf" => "com.adobe.pdf",
            "text/plain" => "public.plain-text",
            "text/html" => "public.html",
            "application/json" => "public.json",
            "video/mp4" => "public.mpeg-4",
            "audio/mpeg" => "public.mp3",
            _ => return None,
        })
    } else {
        None
    }
}

fn UTTypeCreatePreferredIdentifierForTag(
    env: &mut Environment,
    tag_class: id,
    tag: id,
    _conforming_to: id,
) -> id {
    let tag_class = to_rust_string(env, tag_class).into_owned();
    let tag = to_rust_string(env, tag).into_owned();
    uti_for_tag(&tag_class, &tag).map_or(crate::objc::nil, |uti| {
        from_rust_string(env, uti.to_string())
    })
}

fn UTTypeCopyPreferredTagWithClass(env: &mut Environment, uti: id, tag_class: id) -> id {
    let uti = to_rust_string(env, uti).into_owned();
    let tag_class = to_rust_string(env, tag_class).into_owned();
    let tag = if tag_class.contains("filename-extension") {
        match uti.as_str() {
            "public.jpeg" => "jpg",
            "public.png" => "png",
            "com.compuserve.gif" => "gif",
            "public.tiff" => "tiff",
            "com.adobe.pdf" => "pdf",
            "public.plain-text" => "txt",
            "public.html" => "html",
            "public.json" => "json",
            "public.mpeg-4" => "mp4",
            "public.mp3" => "mp3",
            _ => return crate::objc::nil,
        }
    } else if tag_class.contains("mime-type") {
        match uti.as_str() {
            "public.jpeg" => "image/jpeg",
            "public.png" => "image/png",
            "com.compuserve.gif" => "image/gif",
            "com.adobe.pdf" => "application/pdf",
            "public.plain-text" => "text/plain",
            "public.html" => "text/html",
            "public.json" => "application/json",
            "public.mpeg-4" => "video/mp4",
            "public.mp3" => "audio/mpeg",
            _ => return crate::objc::nil,
        }
    } else {
        return crate::objc::nil;
    };
    from_rust_string(env, tag.to_string())
}

/// Direct supertypes of the UTIs this framework knows about, mirroring the
/// public type hierarchy declared in Apple's `UTType.h`
/// (`public.image` conforms to `public.data`, `public.movie` and
/// `public.audio` to `public.audiovisual-content`, and so on).
fn uti_supertypes(uti: &str) -> &'static [&'static str] {
    match uti {
        "public.png" | "public.jpeg" | "com.compuserve.gif" | "public.tiff"
        | "com.microsoft.bmp" => &["public.image"],
        "public.image" | "public.movie" | "public.audio" => &["public.audiovisual-content"],
        "public.audiovisual-content" => &["public.data"],
        "com.apple.quicktime-movie" => &["public.movie"],
        "public.mpeg-4" => &["public.movie", "public.data"],
        "public.mp3" | "com.microsoft.waveform-audio" => &["public.audio"],
        "public.html" | "public.json" | "public.xml" | "public.plain-text" => &["public.text"],
        "public.text" | "public.zip-archive" | "com.adobe.pdf" => &["public.data"],
        "public.c-source" | "public.objective-c-source" => &["public.source-code"],
        "public.source-code" => &["public.plain-text"],
        _ => &[],
    }
}

fn uti_conforms_to(uti: &str, target: &str, depth: u32) -> bool {
    if uti == target {
        return true;
    }
    if depth > 16 {
        return false;
    }
    uti_supertypes(uti)
        .iter()
        .any(|supertype| uti_conforms_to(supertype, target, depth + 1))
}

/// `Boolean UTTypeConformsTo(CFStringRef inUTI, CFStringRef inConformsToUTI)`
/// — whether a UTI conforms to another UTI, directly or through the type
/// hierarchy. Used by apps to ask e.g. "is this file a `public.image`?".
/// <https://developer.apple.com/documentation/coreservices/1444079-uttypeconformsto>
fn UTTypeConformsTo(env: &mut Environment, uti: id, conforms_to: id) -> bool {
    if uti.is_null() || conforms_to.is_null() {
        return false;
    }
    let uti = to_rust_string(env, uti).into_owned();
    let conforms_to = to_rust_string(env, conforms_to).into_owned();
    uti_conforms_to(&uti, &conforms_to, 0)
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(UTTypeCreatePreferredIdentifierForTag(_, _, _)),
    export_c_func!(UTTypeCopyPreferredTagWithClass(_, _)),
    export_c_func!(UTTypeConformsTo(_, _)),
];

// kUTTagClass* / kUTType* are CFStringRef constants exported by
// MobileCoreServices. Apps reference them in `__nl_symbol_ptr` via the
// UTType conversion API even when they never call those functions at
// runtime (e.g. UIImagePickerController media-type checks). Exporting them
// as plain CFString placeholders silences the non-lazy-symbol warning and
// keeps key-comparison-by-identity working.
pub const CONSTANTS: ConstantExports = &[
    (
        "_kUTTagClassFilenameExtension",
        HostConstant::NSString("public.filename-extension"),
    ),
    (
        "_kUTTagClassMIMEType",
        HostConstant::NSString("public.mime-type"),
    ),
    (
        "_kUTTagClassNSPboardType",
        HostConstant::NSString("com.apple.nspboard-type"),
    ),
    (
        "_kUTTagClassOSType",
        HostConstant::NSString("com.apple.ostype"),
    ),
    // The few UTType identifiers most commonly passed by name.
    ("_kUTTypeImage", HostConstant::NSString("public.image")),
    ("_kUTTypeMovie", HostConstant::NSString("public.movie")),
    ("_kUTTypeVideo", HostConstant::NSString("public.video")),
    ("_kUTTypeAudio", HostConstant::NSString("public.audio")),
    ("_kUTTypeData", HostConstant::NSString("public.data")),
    ("_kUTTypeURL", HostConstant::NSString("public.url")),
    ("_kUTTypeText", HostConstant::NSString("public.text")),
    (
        "_kUTTypePlainText",
        HostConstant::NSString("public.plain-text"),
    ),
    ("_kUTTypeJPEG", HostConstant::NSString("public.jpeg")),
    ("_kUTTypePNG", HostConstant::NSString("public.png")),
    // Additional UTType identifiers covering the common image, audio,
    // video and document formats Apple ships with the OS. Values are
    // taken from <https://developer.apple.com/documentation/uniformtypeidentifiers/uttype/system-declared-uniform-type-identifiers>.
    ("_kUTTypeGIF", HostConstant::NSString("com.compuserve.gif")),
    ("_kUTTypeTIFF", HostConstant::NSString("public.tiff")),
    ("_kUTTypeBMP", HostConstant::NSString("com.microsoft.bmp")),
    ("_kUTTypeICO", HostConstant::NSString("com.microsoft.ico")),
    (
        "_kUTTypeJPEG2000",
        HostConstant::NSString("public.jpeg-2000"),
    ),
    (
        "_kUTTypeAppleICNS",
        HostConstant::NSString("com.apple.icns"),
    ),
    (
        "_kUTTypeQuickTimeImage",
        HostConstant::NSString("com.apple.quicktime-image"),
    ),
    (
        "_kUTTypeQuickTimeMovie",
        HostConstant::NSString("com.apple.quicktime-movie"),
    ),
    ("_kUTTypeMPEG", HostConstant::NSString("public.mpeg")),
    ("_kUTTypeMPEG4", HostConstant::NSString("public.mpeg-4")),
    (
        "_kUTTypeMPEG4Audio",
        HostConstant::NSString("public.mpeg-4-audio"),
    ),
    (
        "_kUTTypeAppleProtectedMPEG4Audio",
        HostConstant::NSString("com.apple.protected-mpeg-4-audio"),
    ),
    (
        "_kUTTypeAppleProtectedMPEG4Video",
        HostConstant::NSString("com.apple.protected-mpeg-4-video"),
    ),
    ("_kUTTypeMP3", HostConstant::NSString("public.mp3")),
    ("_kUTTypeAVIMovie", HostConstant::NSString("public.avi")),
    (
        "_kUTTypeAudiovisualContent",
        HostConstant::NSString("public.audiovisual-content"),
    ),
    (
        "_kUTTypeWaveformAudio",
        HostConstant::NSString("com.microsoft.waveform-audio"),
    ),
    (
        "_kUTTypeAIFFAudio",
        HostConstant::NSString("public.aiff-audio"),
    ),
    ("_kUTTypeAUAudio", HostConstant::NSString("public.au-audio")),
    (
        "_kUTTypeMIDIAudio",
        HostConstant::NSString("public.midi-audio"),
    ),
    // Content/format/abstract types.
    ("_kUTTypeContent", HostConstant::NSString("public.content")),
    ("_kUTTypeItem", HostConstant::NSString("public.item")),
    ("_kUTTypeArchive", HostConstant::NSString("public.archive")),
    ("_kUTTypeFolder", HostConstant::NSString("public.folder")),
    (
        "_kUTTypeDirectory",
        HostConstant::NSString("public.directory"),
    ),
    (
        "_kUTTypeApplication",
        HostConstant::NSString("com.apple.application"),
    ),
    ("_kUTTypeBundle", HostConstant::NSString("com.apple.bundle")),
    (
        "_kUTTypeFramework",
        HostConstant::NSString("com.apple.framework"),
    ),
    (
        "_kUTTypeExecutable",
        HostConstant::NSString("public.executable"),
    ),
    // Document types.
    (
        "_kUTTypeUTF8PlainText",
        HostConstant::NSString("public.utf8-plain-text"),
    ),
    (
        "_kUTTypeUTF16PlainText",
        HostConstant::NSString("public.utf16-plain-text"),
    ),
    ("_kUTTypeRTF", HostConstant::NSString("public.rtf")),
    ("_kUTTypeHTML", HostConstant::NSString("public.html")),
    ("_kUTTypeXML", HostConstant::NSString("public.xml")),
    ("_kUTTypeJSON", HostConstant::NSString("public.json")),
    (
        "_kUTTypePropertyList",
        HostConstant::NSString("com.apple.property-list"),
    ),
    (
        "_kUTTypeXMLPropertyList",
        HostConstant::NSString("com.apple.xml-property-list"),
    ),
    (
        "_kUTTypeBinaryPropertyList",
        HostConstant::NSString("com.apple.binary-property-list"),
    ),
    ("_kUTTypePDF", HostConstant::NSString("com.adobe.pdf")),
    ("_kUTTypeVCard", HostConstant::NSString("public.vcard")),
    // VCS / source / build artefacts occasionally referenced by IDE-style apps.
    (
        "_kUTTypeSourceCode",
        HostConstant::NSString("public.source-code"),
    ),
    ("_kUTTypeCSource", HostConstant::NSString("public.c-source")),
    (
        "_kUTTypeObjectiveCSource",
        HostConstant::NSString("public.objective-c-source"),
    ),
    // `kUTTypeTagSpecificationKey` is the dictionary key used by
    // `UTTypeCreateAllIdentifiersForTag()` / `UTTypeCopyDeclaration()`
    // to look up the type's tag specification (filename extensions,
    // MIME types, etc.). The literal value matches Apple's headers.
    // <https://developer.apple.com/documentation/coreservices/kuttypetagspecificationkey>
    (
        "_kUTTypeTagSpecificationKey",
        HostConstant::NSString("UTTypeTagSpecification"),
    ),
];
