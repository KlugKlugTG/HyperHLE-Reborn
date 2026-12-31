/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//!
//! `UINib` and loading of nib files.
//!
//! Resources:
//! - Apple's [Resource Programming Guide](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/LoadingResources/CocoaNibs/CocoaNibs.html) is very helpful.
//!
//! - GitHub user 0xced's [reverse-engineering of UIClassSwapper](https://gist.github.com/0xced/45daf79b62ad6a20be1c).

use crate::dyld::{ConstantExports, HostConstant};
use crate::frameworks::foundation::ns_string::{get_static_str, to_rust_string};
use crate::frameworks::core_graphics::{CGRect, CGSize};
use crate::frameworks::foundation::{ns_string, NSInteger, NSUInteger};
use crate::frameworks::uikit::ui_geometry::UIEdgeInsets;
use crate::frameworks::uikit::ui_view::ui_control::UIControlEvents;
use crate::fs::GuestPathBuf;
use crate::mem::ConstVoidPtr;
use crate::objc::{
    autorelease, id, impl_HostObject_with_superclass, msg, msg_class, msg_send, msg_super, nil,
    objc_classes, release, retain, Class, ClassExports, HostObject, SEL,
};
use crate::Environment;

// Per Apple's UINib loading documentation, the `options` dictionary passed to
// `-[UINib instantiateWithOwner:options:]` recognises a single documented key:
// `UINibExternalObjects`. Older binaries (FaceFighter and a handful of other
// iPhone OS 3.x apps) instead import the private `UINibProxiedObjectsKey`
// constant; if it's missing the dyld stub silently resolves to NULL and the
// app crashes when looking up its proxied objects. Expose the constant as a
// host NSString so dyld can fix up the non-lazy import.
pub const UINibProxiedObjectsKey: &str = "UINibProxiedObjectsKey";
pub const UINibExternalObjects: &str = "UINibExternalObjects";

pub const CONSTANTS: ConstantExports = &[
    (
        "_UINibProxiedObjectsKey",
        HostConstant::NSString(UINibProxiedObjectsKey),
    ),
    (
        "_UINibExternalObjects",
        HostConstant::NSString(UINibExternalObjects),
    ),
];

/// How a nib stores a property, see [set_archived_properties].
#[derive(Clone, Copy)]
pub enum Archived {
    Bool,
    /// The key says the opposite of the property.
    InvertedBool,
    Integer,
    Float,
    Object,
    Size,
    Insets,
}

/// Set those properties of a decoded object that the nib has a value for. A
/// value that equals the default isn't archived. The settings are the key, the
/// setter and the type.
///
/// The keys can be seen in the nibs of games, and in
/// <https://github.com/darlinghq/darling/blob/master/src/private-frameworks/UIKitCore/src/UIKitNibDecoding.m>
pub fn set_archived_properties(
    env: &mut Environment,
    object: id,
    coder: id,
    settings: &[(&'static str, &str, Archived)],
) {
    for &(key, setter, archived) in settings {
        let key = get_static_str(env, key);
        if !msg![env; coder containsValueForKey:key] {
            continue;
        }
        let setter: SEL = env.objc.lookup_selector_or_register(setter, &mut env.mem);
        if !env.objc.object_has_method(&env.mem, object, setter) {
            log!("TODO: {} of archived {:?}", setter.as_str(&env.mem), object);
            continue;
        }
        match archived {
            Archived::Bool | Archived::InvertedBool => {
                let value: bool = msg![env; coder decodeBoolForKey:key];
                let value = value != matches!(archived, Archived::InvertedBool);
                () = msg_send(env, (object, setter, value));
            }
            Archived::Integer => {
                let value: NSInteger = msg![env; coder decodeIntegerForKey:key];
                () = msg_send(env, (object, setter, value));
            }
            Archived::Float => {
                let value: f32 = msg![env; coder decodeFloatForKey:key];
                () = msg_send(env, (object, setter, value));
            }
            Archived::Object => {
                let value: id = msg![env; coder decodeObjectForKey:key];
                () = msg_send(env, (object, setter, value));
            }
            Archived::Size => {
                let value: CGSize = msg![env; coder decodeCGSizeForKey:key];
                () = msg_send(env, (object, setter, value));
            }
            Archived::Insets => {
                // Like a rectangle: top, left, bottom, right
                let value: CGRect = msg![env; coder decodeCGRectForKey:key];
                let value = UIEdgeInsets {
                    top: value.origin.x,
                    left: value.origin.y,
                    bottom: value.size.width,
                    right: value.size.height,
                };
                () = msg_send(env, (object, setter, value));
            }
        }
    }
}

#[derive(Default)]
struct UINibHostObject {
    /// `NSString*`
    nib_name: id,
    /// `NSBundle*`
    bundle: id,
    /// File's Owner (weak, non-retaining)
    file_owner: id,
    /// External objects table (NSDictionary<NSString*, id>*), set during
    /// `-instantiateWithOwner:options:` when the caller passes
    /// `UINibExternalObjects` / `UINibProxiedObjectsKey`. Non-retained:
    /// the caller owns the dictionary for the duration of the call.
    external_objects: id,
    /// Runtime replacements for archive proxies. These were supplied by the
    /// caller, so they must not appear in the array of instantiated objects.
    proxy_objects: Vec<id>,
}
impl HostObject for UINibHostObject {}

#[derive(Default)]
struct UIRuntimeConnectionHostObject {
    destination: id,
    label: id,
    source: id,
}
impl HostObject for UIRuntimeConnectionHostObject {}

#[derive(Default)]
struct UIRuntimeEventConnectionHostObject {
    superclass: UIRuntimeConnectionHostObject,
    event_mask: UIControlEvents,
}
impl_HostObject_with_superclass!(UIRuntimeEventConnectionHostObject);

#[derive(Default)]
struct OutletCollection {
    superclass: UIRuntimeConnectionHostObject,
    append: bool,
    collection_class: Class,
}
impl_HostObject_with_superclass!(OutletCollection);

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UINib: NSObject

+ (id)nibWithNibName:(id)nib_name bundle:(id)bundle {
    let main_bundle = msg_class![env; NSBundle mainBundle];
    let bundle: id = if bundle == nil {
        main_bundle
    } else {
        bundle
    };
    retain(env, nib_name);
    retain(env, bundle);
    let host_object = Box::new(UINibHostObject {
        nib_name,
        bundle,
        file_owner: nil,
        external_objects: nil,
        proxy_objects: Vec::new(),
    });

    let new = env.objc.alloc_object(this, host_object, &mut env.mem);
    autorelease(env, new)
}

- (())dealloc {
    let &UINibHostObject {
        nib_name,
        bundle,
        ..
    } = env.objc.borrow(this);

    release(env, nib_name);
    release(env, bundle);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)instantiateWithOwner:(id)owner options:(id)options {
    if owner == nil {
            log!("HyperHLE Warning: UINib instantiateWithOwner:nil; continuing with nil File's Owner");
        }

    // Apple's UINib loading documentation: the only documented `options`
    // key is `UINibExternalObjects`; many older binaries also use the
    // private `UINibProxiedObjectsKey`. Both map proxy identifiers to
    // real objects so that `UIProxyObject` references in the nib resolve
    // to host-supplied placeholders (e.g. for storyboard view loading).
    let mut external_objects: id = nil;
    if options != nil {
        let key_proxied = get_static_str(env, UINibProxiedObjectsKey);
        external_objects = msg![env; options objectForKey:key_proxied];
        if external_objects == nil {
            let key_external = get_static_str(env, UINibExternalObjects);
            external_objects = msg![env; options objectForKey:key_external];
        }
    }

    let bundle = env.objc.borrow::<UINibHostObject>(this).bundle;
    let nib_name = env.objc.borrow::<UINibHostObject>(this).nib_name;
    let type_: id = get_static_str(env, "nib");

    let mut path: id = msg![env; bundle pathForResource:nib_name ofType:type_];

    // Фолбэк 1: Имя уже может содержать расширение, ищем без указания типа
    if path == nil {
        path = msg![env; bundle pathForResource:nib_name ofType:nil];
    }

    if path == nil {
        log!("Warning: UINib instantiateWithOwner: nib file {:?} not found", to_rust_string(env, nib_name));
        return nil;
    }

    let nib_path = to_rust_string(env, path).to_string();
    assert!(env.objc.borrow::<UINibHostObject>(this).file_owner == nil);
    {
        let host = env.objc.borrow_mut::<UINibHostObject>(this);
        host.file_owner = owner;
        host.external_objects = external_objects;
        host.proxy_objects.clear();
    }

    let top_level_objects = if let Ok(unarchiver) = load_nib_file(env, this, GuestPathBuf::from(nib_path)) {
        let top_level_objects_key = get_static_str(env, "UINibTopLevelObjectsKey");
        let objects = msg![env; unarchiver decodeObjectForKey:top_level_objects_key];

        // Compiled NIBArchive arrays also contain File's Owner and First
        // Responder proxies. UIKit returns the objects instantiated by the
        // nib, not the caller's owner or external placeholder replacements.
        // https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/LoadingResources/CocoaNibs/CocoaNibs.html
        let result = if objects != nil {
            let proxies = env.objc.borrow::<UINibHostObject>(this).proxy_objects.clone();
            let result: id = msg_class![env; NSMutableArray new];
            let count: NSUInteger = msg![env; objects count];
            for index in 0..count {
                let object: id = msg![env; objects objectAtIndex:index];
                if object != nil && !proxies.contains(&object) {
                    () = msg![env; result addObject:object];
                }
            }
            autorelease(env, result)
        } else {
            nil
        };
        release(env, unarchiver);
        result
    } else {
        nil
    };

    {
        let host = env.objc.borrow_mut::<UINibHostObject>(this);
        host.file_owner = nil;
        host.external_objects = nil;
        host.proxy_objects.clear();
    }
    top_level_objects
}

@end

@implementation UIProxyObject: NSObject

- (id)initWithCoder:(id)coder {
    let id_key = get_static_str(env, "UIProxiedObjectIdentifier");
    let id_nss: id = msg![env; coder decodeObjectForKey:id_key];
    let id = to_rust_string(env, id_nss).into_owned();

    // Try the external objects table first. This is how storyboards (and
    // anything passing `UINibExternalObjects`/`UINibProxiedObjectsKey` to
    // `-[UINib instantiateWithOwner:options:]`) supply real instances for
    // arbitrary proxy identifiers — most notably `UIStoryboardPlaceholder`.
    let delegate: id = msg![env; coder delegate];
    if delegate != nil {
        let external = env.objc.borrow::<UINibHostObject>(delegate).external_objects;
        if external != nil {
            let replacement: id = msg![env; external objectForKey:id_nss];
            if replacement != nil {
                env.objc.borrow_mut::<UINibHostObject>(delegate).proxy_objects.push(replacement);
                release(env, this);
                return retain(env, replacement);
            }
        }
    }

    if id == "IBFilesOwner" || id.starts_with("UpstreamPlaceholder-") {
        // `UpstreamPlaceholder-*` identifiers are emitted by Xcode's
        // storyboard compiler for connections that reach *out* of a
        // scene nib into its enclosing context — typically the view
        // controller that owns the view nib being loaded. The runtime
        // passes that controller as the nib's file's owner, so the
        // upstream placeholder and `IBFilesOwner` resolve to the same
        // object.
        if delegate != nil {
            let file_owner = env.objc.borrow::<UINibHostObject>(delegate).file_owner;
            if file_owner != nil {
                env.objc.borrow_mut::<UINibHostObject>(delegate).proxy_objects.push(file_owner);
                release(env, this);
                return retain(env, file_owner);
            }
        }

        log!("HyperHLE Warning: {} requested but file_owner is nil! Returning dummy.", id);
        let ns_object_class = env.objc.get_known_class("NSObject", &mut env.mem);
        let dummy: id = msg![env; ns_object_class alloc];
        if delegate != nil {
            env.objc.borrow_mut::<UINibHostObject>(delegate).proxy_objects.push(dummy);
        }
        release(env, this);
        msg![env; dummy init]
    } else if id == "IBFirstResponder" {
        release(env, this);
        nil
    } else {
        if delegate != nil {
            env.objc.borrow_mut::<UINibHostObject>(delegate).proxy_objects.push(this);
        }
        log!("TODO: UIProxyObject replacement for {}, instance {:?} left unreplaced", id, this);
        this
    }
}

@end

@implementation UIClassSwapper: NSObject

- (id)initWithCoder:(id)coder {
    let name_key = get_static_str(env, "UIClassName");
    let name_nss: id = msg![env; coder decodeObjectForKey:name_key];
    let name = to_rust_string(env, name_nss);

    let orig_key = get_static_str(env, "UIOriginalClassName");
    let orig_nss: id = msg![env; coder decodeObjectForKey:orig_key];
    let orig = to_rust_string(env, orig_nss);

    log!("[DEBUG NIB] UIClassSwapper loading class: {} (original: {})", name, orig);

    // Use try_get_known_class so the lookup returns None instead of
    // panicking if the app references a custom class (e.g. FirstViewController
    // in Inotia3) that has no host implementation and isn't registered in the
    // app binary. We then fall back to the NIB's original class.
    let selected_class = {
        let problematic_views = ["FBLoginButton"];
        let mut c = if problematic_views.iter().any(|&prob| name == prob) {
            log!("[DEBUG NIB] Warning: Substituting {} with generic UIView", name);
            None
        } else {
            env.objc.try_get_known_class(&name, &mut env.mem)
        };

        if c.is_none() {
            log!("[DEBUG NIB] Warning: Custom class {} not found. Falling back to original: {}", name, orig);
            c = env.objc.try_get_known_class(&orig, &mut env.mem);
        }

        if c.is_none() {
            log!("[DEBUG NIB] Warning: Original class {} not found either. Falling back to UIView.", orig);
            c = env.objc.try_get_known_class("UIView", &mut env.mem);
        }

        c.unwrap_or_else(|| {
            log!("[DEBUG NIB] CRITICAL: Fallback class not found! Falling back to NSObject.");
            env.objc.get_known_class("NSObject", &mut env.mem)
        })
    };

    let object: id = msg![env; selected_class alloc];

    // ВАЖНО: Всегда используем initWithCoder:, кроме тех случаев, когда это
    // чисто кастомный плейсхолдер Interface Builder
    // Инициализация системных UIViewController через 'init' оставляет их
    // сломанными и ведет к NULL-PAGE READ.
    let object: id = if orig == "UICustomObject" {
        msg![env; object init]
    } else {
        msg![env; object initWithCoder:coder]
    };

    release(env, this);
    object
}

@end

@implementation UIRuntimeConnection: NSObject

+ (id)alloc {
    let host_object = Box::<UIRuntimeConnectionHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithCoder:(id)coder {
    let destination_key = get_static_str(env, "UIDestination");
    let destination: id = msg![env; coder decodeObjectForKey: destination_key];

    let label_key = get_static_str(env, "UILabel");
    let label: id = msg![env; coder decodeObjectForKey: label_key];

    let source_key = get_static_str(env, "UISource");
    let source: id = msg![env; coder decodeObjectForKey: source_key];

    retain(env, destination);
    retain(env, source);
    retain(env, label);

    let host_obj = env.objc.borrow_mut::<UIRuntimeConnectionHostObject>(this);
    host_obj.destination = destination;
    host_obj.label = label;
    host_obj.source = source;
    this
}

- (())dealloc {
    let &UIRuntimeConnectionHostObject { destination, label, source } = env.objc.borrow(this);
    release(env, destination);
    release(env, label);
    release(env, source);
    env.objc.dealloc_object(this, &mut env.mem)
}

@end

@implementation UIRuntimeEventConnection: UIRuntimeConnection

+ (id)alloc {
    let host_object = Box::<UIRuntimeEventConnectionHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (())connect {
    let &UIRuntimeConnectionHostObject { destination, label, source } = env.objc.borrow(this);
    let &UIRuntimeEventConnectionHostObject { superclass: _, event_mask } = env.objc.borrow(this);

    if source != nil && label != nil {
        let selector = to_rust_string(env, label).into_owned();
        // `lookup_selector` only finds selectors that the binary or some
        // already-loaded host class has registered. Storyboard-only
        // selectors (e.g. an `IBAction` that is reached purely through a
        // nib connection and never appears as a literal `@selector(...)`
        // in the binary's selref section) are not guaranteed to be
        // pre-registered, so fall back to allocating a new SEL on the
        // fly. The selector string is owned by the connection's label
        // NSString, but `register_host_selector` makes its own C copy.
        let action = env
            .objc
            .lookup_selector(&selector)
            .unwrap_or_else(|| env.objc.register_host_selector(selector.clone(), &mut env.mem));
        let class = env.objc.get_known_class("UIGestureRecognizer", &mut env.mem);
        if msg![env; source isKindOfClass:class] {
            () = msg![env; source addTarget:destination action:action];
        } else {
            () = msg![env; source addTarget:destination action:action forControlEvents:event_mask];
        }
    } else {
        log!(
            "Warning: UIRuntimeEventConnection skipping connect — source={:?} destination={:?} label={:?}",
            source,
            destination,
            label,
        );
    }
}

- (id)initWithCoder:(id)coder {
    let this: id = msg_super![env; this initWithCoder: coder];
    let event_mask_key = get_static_str(env, "UIEventMask");
    let event_mask: i32 = msg![env; coder decodeIntForKey: event_mask_key];

    let host_obj = env.objc.borrow_mut::<UIRuntimeEventConnectionHostObject>(this);
    host_obj.event_mask = event_mask as UIControlEvents;
    this
}

@end

@implementation UIRuntimeOutletConnection: UIRuntimeConnection

- (())connect {
    let &UIRuntimeConnectionHostObject { destination, label, source } = env.objc.borrow(this);

    if source != nil && destination != nil && label != nil {
        // ЯВНО УКАЗЫВАЕМ ТИП Class, чтобы компилятор не ругался
        let source_class: Class = msg![env; source class];
        let ns_object_class = env.objc.get_known_class("NSObject", &mut env.mem);

        // Предотвращаем краш KVC (Key-Value Coding), если source — это просто
        // заглушка NSObject
        if source_class == ns_object_class {
            let label_str = to_rust_string(env, label);
            log!("HyperHLE NIB: Skipping outlet '{}' connection because source is an unhandled NSObject", label_str);
            return;
        }

        () = msg![env; source setValue:destination forKey:label];
    }
}

@end

// https://github.com/darlinghq/darling/blob/master/src/private-frameworks/UIKitCore/src/UINibArchiveClasses.m
@implementation UIRuntimeOutletCollectionConnection: UIRuntimeConnection

+ (id)alloc {
    env.objc.alloc_object(this, Box::<OutletCollection>::default(), &mut env.mem)
}

- (id)initWithCoder:(id)coder {
    let this: id = msg_super![env; this initWithCoder:coder];
    let key = get_static_str(env, "addsContentToExistingCollection");
    let has_flag: bool = msg![env; coder containsValueForKey:key];
    let append = !has_flag || msg![env; coder decodeBoolForKey:key];
    let key = get_static_str(env, "runtimeCollectionClassName");
    let name: id = msg![env; coder decodeObjectForKey:key];
    let collection_class = if name == nil {
        nil
    } else {
        let name = to_rust_string(env, name);
        env.objc.try_get_known_class(&name, &mut env.mem).unwrap_or(nil)
    };
    let host = env.objc.borrow_mut::<OutletCollection>(this);
    host.append = append;
    host.collection_class = collection_class;
    this
}

- (())connect {
    let &OutletCollection { superclass: UIRuntimeConnectionHostObject {
        destination, label, source
    }, append, collection_class } = env.objc.borrow(this);
    if source == nil || destination == nil || label == nil { return; }

    // A connection may supply one outlet or the entire array at once.
    // Always call the setter. Getters such as UIView.gestureRecognizers
    // return immutable snapshots, and the setter also attaches each item.
    let array_class: Class = msg_class![env; NSArray class];
    let set_class: Class = msg_class![env; NSSet class];
    let values: id = msg_class![env; NSMutableArray new];
    if append {
        let existing: id = msg![env; source valueForKey:label];
        if msg![env; existing isKindOfClass:array_class] {
            () = msg![env; values addObjectsFromArray:existing];
        } else if msg![env; existing isKindOfClass:set_class] {
            let objects: id = msg![env; existing allObjects];
            () = msg![env; values addObjectsFromArray:objects];
        }
    }
    if msg![env; destination isKindOfClass:array_class] {
        () = msg![env; values addObjectsFromArray:destination];
    } else {
        () = msg![env; values addObject:destination];
    }
    let collection: id = if collection_class != nil
        && env.objc.class_is_subclass_of(collection_class, set_class)
    {
        msg![env; collection_class setWithArray:values]
    } else {
        values
    };
    () = msg![env; source setValue:collection forKey:label];
    release(env, values);
}

@end

};

fn load_nib_file(env: &mut Environment, ui_nib: id, path: GuestPathBuf) -> Result<id, ()> {
    let path_str = ns_string::from_rust_string(env, path.as_str().to_string());
    let mut ns_data: id = msg_class![env; NSData dataWithContentsOfFile:path_str];

    // Если NSData вернул nil (скорее всего путь указывает на директорию),
    // ищем внутри скомпилированный файл keyedobjects.nib
    if ns_data == nil {
        let keyed_path = format!("{}/keyedobjects.nib", path.as_str());
        let keyed_path_str = ns_string::from_rust_string(env, keyed_path);
        ns_data = msg_class![env; NSData dataWithContentsOfFile:keyed_path_str];
    }

    // Современный формат, используемый storyboards и xibs из iOS 8+: внутри
    // NIB-каталога лежит файл `objects-8.0+.nib`. Попробуем его раньше
    // старого `objects.nib`, потому что новые проекты часто содержат и тот
    // и другой, и формат 8.0+ предпочтительнее.
    if ns_data == nil {
        let modern_path = format!("{}/objects-8.0+.nib", path.as_str());
        let modern_path_str = ns_string::from_rust_string(env, modern_path);
        ns_data = msg_class![env; NSData dataWithContentsOfFile:modern_path_str];
    }

    // Готовая «рантайм»-копия (используется ibtool при компиляции
    // storyboardc — обычно идентичная objects-8.0+.nib).
    if ns_data == nil {
        let runtime_path = format!("{}/runtime.nib", path.as_str());
        let runtime_path_str = ns_string::from_rust_string(env, runtime_path);
        ns_data = msg_class![env; NSData dataWithContentsOfFile:runtime_path_str];
    }

    // Запасной старый формат - objects.nib
    if ns_data == nil {
        let objects_path = format!("{}/objects.nib", path.as_str());
        let objects_path_str = ns_string::from_rust_string(env, objects_path);
        ns_data = msg_class![env; NSData dataWithContentsOfFile:objects_path_str];
    }

    if ns_data == nil {
        log!("Warning: couldn't load nib file {:?}", path);
        return Err(());
    };

    let len: NSUInteger = msg![env; ns_data length];
    // Если длина файла достаточна, значит указатель bytes гарантированно
    // существует
    if len < 10 {
        return Err(());
    }

    let bytes: ConstVoidPtr = msg![env; ns_data bytes];

    // ... дальше без изменений, начиная с let unarchiver = ...

    let unarchiver = if env.mem.bytes_at(bytes.cast(), 10) == b"NIBArchive" {
        let decoder: id = msg_class![env; _touchHLE_NIBArchiveDecoder alloc];
        msg![env; decoder _touchHLE_initForReadingWithData:ns_data]
    } else {
        let unarchiver = msg_class![env; NSKeyedUnarchiver alloc];
        msg![env; unarchiver initForReadingWithData:ns_data]
    };

    () = msg![env; unarchiver setDelegate:ui_nib];

    let objects_key = get_static_str(env, "UINibObjectsKey");
    let objects: id = msg![env; unarchiver decodeObjectForKey:objects_key];

    if objects != nil {
        retain(env, objects); // Защита от преждевременного удаления
    }

    let conns_key = get_static_str(env, "UINibConnectionsKey");
    let conns: id = msg![env; unarchiver decodeObjectForKey:conns_key];
    if conns != nil {
        let conns_count: NSUInteger = msg![env; conns count];
        for i in 0..conns_count {
            let conn: id = msg![env; conns objectAtIndex:i];
            if conn != nil {
                () = msg![env; conn connect];
            }
        }
    }

    if objects != nil {
        // UIKit awakens only objects instantiated from the nib. Existing
        // File's Owner/external replacements must keep their initialized
        // state when they load a view or a reusable table-cell nib.
        // https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/LoadingResources/CocoaNibs/CocoaNibs.html
        let proxies = env
            .objc
            .borrow::<UINibHostObject>(ui_nib)
            .proxy_objects
            .clone();
        let count: NSUInteger = msg![env; objects count];
        for index in 0..count {
            let object: id = msg![env; objects objectAtIndex:index];
            // First Responder placeholders can decode to nil, including in
            // the middle of this archive array. Do not stop at a placeholder.
            if object != nil && !proxies.contains(&object) {
                () = msg![env; object awakeFromNib];
            }
        }
    }

    let visibles_key = get_static_str(env, "UINibVisibleWindowsKey");
    let visibles: id = msg![env; unarchiver decodeObjectForKey:visibles_key];
    if visibles != nil {
        let visibles_count: NSUInteger = msg![env; visibles count];
        for i in 0..visibles_count {
            let visible: id = msg![env; visibles objectAtIndex:i];
            if visible != nil {
                // Making an archived launch window visible also makes it key.
                // Otherwise apps querying UIApplication.keyWindow at launch
                // get nil even though the window is in the compositor tree.
                // https://github.com/ipasimulator/WinObjC/blob/45d57d87212071fdd8405b5ced4ddef1bfb12eda/Frameworks/UIKit/UINib.mm
                () = msg![env; visible makeKeyAndVisible];
            }
        }
    }

    Ok(unarchiver)
}

// https://developer.apple.com/documentation/uikit/uiview/gesturerecognizers
// https://developer.apple.com/documentation/uikit/uigesturerecognizer/addtarget(_:action:)
#[test]
fn archived_gestures_receive_touches_after_nib_loading() {
    use super::ui_gesture_recognizer::{touches_began, touches_ended};
    use plist::{Uid, Value};

    fn dict<const N: usize>(fields: [(&str, Value); N]) -> Value {
        Value::Dictionary(fields.into_iter().collect())
    }
    let uid = |index| Value::Uid(Uid::new(index));
    let class = |name: &str| dict([("$classname", name.into())]);

    // The view archives a tap directly and adds a pan via an outlet
    // collection. The event connects the tap to the view's own method.
    let objects = vec![
        "$null".into(),
        dict([("$class", uid(10)), ("UIFrame", uid(2)), ("UIGestureRecognizers", uid(3))]),
        "{{0, 0}, {100, 100}}".into(),
        dict([("$class", uid(11)), ("NS.objects", Value::Array(vec![uid(4)]))]),
        dict([("$class", uid(12))]),
        dict([("$class", uid(13)), ("UIMinimumNumberOfTouches", 2.into())]),
        dict([
            ("$class", uid(14)),
            ("UISource", uid(1)),
            ("UIDestination", uid(16)),
            ("addsContentToExistingCollection", true.into()),
            ("UILabel", uid(7)),
        ]),
        "gestureRecognizers".into(),
        dict([
            ("$class", uid(15)),
            ("UISource", uid(4)),
            ("UIDestination", uid(1)),
            ("UILabel", uid(9)),
        ]),
        "removeFromSuperview".into(),
        class("UIView"),
        class("NSArray"),
        class("UITapGestureRecognizer"),
        class("UIPanGestureRecognizer"),
        class("UIRuntimeOutletCollectionConnection"),
        class("UIRuntimeEventConnection"),
        dict([("$class", uid(11)), ("NS.objects", Value::Array(vec![uid(5)]))]),
    ];
    let archive = dict([
        ("$archiver", "NSKeyedArchiver".into()),
        ("$version", 100000.into()),
        ("$objects", Value::Array(objects)),
        ("$top", dict([("view", uid(1)), ("outlet", uid(6)), ("event", uid(8))])),
    ]);
    let mut bytes = Vec::new();
    archive.to_writer_binary(&mut bytes).unwrap();

    let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
    let options = crate::options::Options {
        headless: true,
        popup_errors: false,
        ..Default::default()
    };
    let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
    let env = &mut Environment::new_without_app(options, icon).unwrap();
    let pool: id = msg_class![env; NSAutoreleasePool new];
    let len = bytes.len() as NSUInteger;
    let buffer = env.mem.alloc(len);
    env.mem.bytes_at_mut(buffer.cast(), len).copy_from_slice(&bytes);
    let data: id = msg_class![env; NSData dataWithBytesNoCopy:buffer length:len];
    let coder: id = msg_class![env; NSKeyedUnarchiver alloc];
    let coder: id = msg![env; coder initForReadingWithData:data];
    let key = get_static_str(env, "view");
    let view: id = msg![env; coder decodeObjectForKey:key];
    for name in ["outlet", "event"] {
        let key = get_static_str(env, name);
        let connection: id = msg![env; coder decodeObjectForKey:key];
        () = msg![env; connection connect];
    }
    let parent: id = msg_class![env; UIView new];
    () = msg![env; parent addSubview:view];
    release(env, coder);
    release(env, pool);

    // After the archive is gone only the view owns its recognizers.
    let pool: id = msg_class![env; NSAutoreleasePool new];
    let gestures: id = msg![env; view gestureRecognizers];
    let count: NSUInteger = msg![env; gestures count];
    assert_eq!(count, 2);
    let pan: id = msg![env; gestures objectAtIndex:1u32];
    let minimum: NSUInteger = msg![env; pan minimumNumberOfTouches];
    assert_eq!(minimum, 2);
    let touch: id = msg_class![env; UITouch new];
    let touches: id = msg_class![env; NSSet setWithObject:touch];
    retain(env, view);
    let before: id = msg![env; view superview];
    assert_eq!(before, parent);
    touches_began(env, view, touches);
    touches_ended(env, view, touches);
    let after: id = msg![env; view superview];
    assert_eq!(after, nil);
    release(env, view);
    release(env, touch);
    release(env, parent);
    release(env, pool);
}
