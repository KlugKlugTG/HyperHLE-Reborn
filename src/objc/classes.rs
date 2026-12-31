/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Handling of Objective-C classes and metaclasses.
//!
//! Note that metaclasses are just a special case of classes.
//!
//! Resources:
//! - [[objc explain]: Classes and metaclasses](http://www.sealiesoftware.com/blog/archive/2009/04/14/objc_explain_Classes_and_metaclasses.html), especially [the PDF diagram](http://www.sealiesoftware.com/blog/class%20diagram.pdf)

use super::{
    id, ivar_list_t, method_list_t, nil, objc_object, AnyHostObject, HostIMP, HostObject, ObjC,
    IMP, SEL,
};
use crate::bundle;
use crate::fastmap::FxHashMap;
use crate::mach_o::MachO;
use crate::mem::{
    guest_size_of, ConstPtr, ConstVoidPtr, GuestUSize, Mem, MutPtr, MutVoidPtr, Ptr, SafeRead,
};
use std::collections::{HashMap, VecDeque};

/// Generic pointer to an Objective-C class or metaclass.
///
/// The name is standard Objective-C.
///
/// Apple's runtime has a `objc_classes` definition similar to `objc_object`.
/// We could do the same thing here, but it doesn't seem worth it, as we can't
/// get the same unidirectional type safety.
pub type Class = id;

#[derive(Copy, Clone)]
pub(super) struct IvarInfo {
    pub(super) offset: ConstPtr<GuestUSize>,
    pub(super) alignment: u32,
    pub(super) metadata: ConstVoidPtr,
}

/// Our internal representation of a class, e.g. this is where `objc_msgSend`
/// will look up method implementations.
///
/// Note: `superclass` can be `nil`!
#[derive(Default)]
pub(super) struct ClassHostObject {
    pub(super) name: String,
    pub(super) is_metaclass: bool,
    pub(super) superclass: Class,
    pub(super) methods: FxHashMap<SEL, IMP>,
    pub(super) guest_method_signatures: FxHashMap<SEL, ConstPtr<u8>>,
    /// Maps ivar names to metadata used by Objective-C runtime ivar APIs.
    pub(super) ivars: HashMap<String, IvarInfo>,
    /// Scalar encodings/sizes for read-only trainer field identification.
    pub(super) scalar_ivars: HashMap<String, (u8, u32)>,
    /// Maps declared @property name to the guest-memory pointer of its
    /// `property_t` entry (as read from the binary's property list).
    /// This is what `class_getProperty` queries.
    pub(super) properties: HashMap<String, ConstVoidPtr>,
    /// Protocols directly adopted by the class or one of its categories.
    pub(super) protocols: Vec<id>,
    /// Whether this class comes from the app binary, so that `protocols` is
    /// complete. touchHLE doesn't model which protocols host classes adopt.
    pub(super) is_from_bin: bool,
    /// Whether the app's own methods of this class are disabled, see
    /// [substitute_classes]. Messages only its app implements behave as if
    /// sent to [nil], but those to its framework superclasses work.
    pub(super) is_inert: bool,
    /// Offset into the allocated memory for the object where the ivars of
    /// instances of this class or metaclass (respectively: normal objects or
    /// classes) should live. This is always >= the value in the superclass.
    pub(super) instance_start: GuestUSize,
    /// Size of the allocated memory for instances of this class or metaclass.
    /// This is always >= the value in the superclass.
    pub(super) instance_size: GuestUSize,
    /// Dynamic pairs are unpublished while their ivars are being constructed.
    pub(super) is_constructing: bool,
    pub(super) is_dynamic: bool,
    /// Runtime-owned ivar metadata and strings, freed with a dynamic class.
    pub(super) dynamic_allocations: Vec<MutVoidPtr>,
}
impl HostObject for ClassHostObject {}

/// Placeholder object for classes and metaclasses referenced by the app that
/// we don't have an implementation for.
///
/// This lets us delay errors about missing implementations until the first
/// time the app actually uses them (e.g. when a message is sent).
pub(super) struct UnimplementedClass {
    pub(super) name: String,
    pub(super) is_metaclass: bool,
}
impl HostObject for UnimplementedClass {}

/// Substitute object for classes and metaclasses from the guest app that we do
/// not want to support (see [substitute_classes]).
///
/// Messages sent to this class will behave as if messaging [nil].
pub(super) struct FakeClass {
    pub(super) name: String,
    pub(super) is_metaclass: bool,
}
impl HostObject for FakeClass {}

/// The layout of a class in an app binary.
///
/// The name, field names and field layout are based on what Ghidra outputs.
#[repr(C, packed)]
#[allow(dead_code)]
struct class_t {
    isa: Class, // note that this matches objc_object
    superclass: Class,
    _cache: ConstVoidPtr,
    _vtable: ConstVoidPtr,
    data_bits: u32,
}
unsafe impl SafeRead for class_t {}

impl class_t {
    /// The low two bits describe Swift ABI variants on 32-bit iOS.
    /// Apple's class_data_bits_t::data() masks them with FAST_DATA_MASK.
    /// https://github.com/apple-oss-distributions/objc4/blob/objc4-779.1/runtime/objc-runtime-new.h
    fn data(&self) -> ConstPtr<class_rw_t> {
        Ptr::from_bits(self.data_bits & 0xffff_fffc)
    }
}

/// The layout of the main class data in an app binary.
///
/// The name, field names and field layout are based on what Ghidra's output.
#[repr(C, packed)]
#[allow(dead_code)]
struct class_rw_t {
    _flags: u32,
    instance_start: GuestUSize,
    instance_size: GuestUSize,
    _reserved: u32,
    name: ConstPtr<u8>,
    base_methods: ConstPtr<method_list_t>,
    base_protocols: ConstVoidPtr,
    ivars: ConstPtr<ivar_list_t>,
    _weak_ivar_layout: u32,
    _base_properties: ConstVoidPtr, // property list (TODO)
}
unsafe impl SafeRead for class_rw_t {}

/// The layout of a category in an app binary.
///
/// The name, field names and field layout are based on what Ghidra outputs.
#[repr(C, packed)]
struct category_t {
    name: ConstPtr<u8>,
    class: Class,
    instance_methods: ConstPtr<method_list_t>,
    class_methods: ConstPtr<method_list_t>,
    protocols: ConstVoidPtr,
    _property_list: ConstVoidPtr, // property list (TODO)
}
unsafe impl SafeRead for category_t {}

fn protocol_list_entries(mem: &Mem, protocol_list: ConstVoidPtr) -> Vec<id> {
    if protocol_list.is_null() {
        return Vec::new();
    }
    let list: ConstPtr<u32> = protocol_list.cast();
    let count = mem.read(list).min(256);
    (0..count)
        .map(|index| Ptr::from_bits(mem.read(list + 1 + index)))
        .filter(|protocol: &id| !protocol.is_null())
        .collect()
}

/// A template for a class defined with [objc_classes].
///
/// Host implementations of libraries can use these to expose classes to the
/// application. The runtime will create the actual class ([ClassHostObject]
/// etc) from the template on-demand. See also [ClassExports].
pub struct ClassTemplate {
    pub name: &'static str,
    pub superclass: Option<&'static str>,
    pub class_methods: &'static [(&'static str, &'static dyn HostIMP)],
    pub instance_methods: &'static [(&'static str, &'static dyn HostIMP)],
}

/// Type for lists of classes exported by host implementations of frameworks.
///
/// Each module that wants to expose functions to guest code should export a
/// constant using this type. See [objc_classes] for an example.
///
/// All the constants like this can then be collected into a
/// [crate::dyld::HostDylib].
///
/// The strings are the class names.
///
/// See also [crate::dyld::ConstantExports] and [crate::dyld::FunctionExports].
pub type ClassExports = &'static [(&'static str, ClassTemplate)];

#[doc(hidden)]
#[macro_export]
macro_rules! _objc_superclass {
    (: $name:ident) => {
        Some(stringify!($name))
    };
    () => {
        None
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! _objc_method {
    (
        $env:ident,
        $this:ident,
        $_cmd:ident,
        $cmd_name:ident,
        $retty:ty,
        $block:block
        $(, $ty:ty, $arg:ident)*
        $(, ...$va_arg:ident: $va_type:ty)?
    ) => {
        // The closure must be explicitly casted because a bare closure defaults
        // to a different type than a pure fn pointer, which is the type that
        // HostIMP and CallFromGuest are implemented on.
        &((|
            #[allow(unused_variables)]
            $env: &mut $crate::Environment,
            #[allow(unused_variables)]
            $this: $crate::objc::id,
            #[allow(unused_variables)]
            $_cmd: $crate::objc::SEL,
            $($arg: $ty,)*
            $(#[allow(unused_mut)] mut $va_arg: $va_type,)?
        | -> $retty {
            const _OBJC_CURRENT_SELECTOR: &str = stringify!($cmd_name);
            $block
        }) as fn(
            &mut $crate::Environment,
            $crate::objc::id,
            $crate::objc::SEL,
            $($ty,)*
            $($va_type,)?
        ) -> $retty)
    }
}

/// Macro for creating a list of [ClassTemplate]s (i.e. [ClassExports]).
/// It imitates the Objective-C class definition syntax.
#[macro_export]
macro_rules! objc_classes {
    {
        ($env:ident, $this:ident, $_cmd:ident);
        $(
            @implementation $class_name:ident $(: $superclass_name:ident)?
            $( + ($cm_type:ty) $cm_name:ident $(:($cm_type1:ty) $cm_arg1:ident $($($cm_namen:ident)?:($cm_typen:ty) $cm_argn:ident)*)?
                              $(, ...$cm_va_arg:ident)?
                 $cm_block:block )*
            $( - ($im_type:ty) $im_name:ident $(:($im_type1:ty)
$im_arg1:ident $($($im_namen:ident)?:($im_typen:ty) $im_argn:ident)*)?
                              $(, ...$im_va_arg:ident)?
                 $im_block:block )*
            @end
        )+
    } => {
        &[
            $({
                const _OBJC_CURRENT_CLASS: &str = stringify!($class_name);
                (_OBJC_CURRENT_CLASS, $crate::objc::ClassTemplate {
                    name: _OBJC_CURRENT_CLASS,
                    superclass: $crate::_objc_superclass!($(: $superclass_name)?),
                    class_methods: &[
                        $(
                            (
                                $crate::objc::selector!(
                                    $(($cm_type1);)?
                                    $cm_name
                                    $($(, $($cm_namen)?)*)?
                                ),
                                $crate::_objc_method!(
                                    $env,
                                    $this,
                                    $_cmd,
                                    $cm_name,
                                    $cm_type,
                                    { $cm_block }
                                    $(, $cm_type1, $cm_arg1 $(, $cm_typen, $cm_argn)*)?
                                    $(, ...$cm_va_arg: $crate::abi::DotDotDot)?
                                )
                            )
                        ),*
                    ],
                    instance_methods: &[
                        $(
                            (
                                $crate::objc::selector!(
                                    $(($im_type1);)?
                                    $im_name
                                    $($(, $($im_namen)?)*)?
                                ),
                                $crate::_objc_method!(
                                    $env,
                                    $this,
                                    $_cmd,
                                    $im_name,
                                    $im_type,
                                    { $im_block }
                                    $(, $im_type1, $im_arg1 $(, $im_typen, $im_argn)*)?
                                    $(, ...$im_va_arg: $crate::abi::DotDotDot)?
                                )
                            )
                        ),*
                    ],
                })
            }),+
        ]
    }
}
pub use crate::objc_classes;
// #[macro_export] is weird...

impl ClassHostObject {
    fn from_template(
        template: &ClassTemplate,
        is_metaclass: bool,
        superclass: Class,
        objc: &ObjC,
    ) -> Self {
        // For our host implementations we store all data in host objects, so
        // there are no ivars and the size is always just the isa pointer.
        // This is true for both classes and normal objects.
        let size = guest_size_of::<objc_object>();
        ClassHostObject {
            name: template.name.to_string(),
            is_metaclass,
            superclass,
            methods: HashMap::from_iter(
                (if is_metaclass {
                    template.class_methods
                } else {
                    template.instance_methods
                })
                .iter()
                .map(|&(name, host_imp)| {
                    // The selector should already have been registered by
                    // [ObjC::register_host_selectors], so we can panic
                    // if it hasn't been.
                    (objc.selectors[name], IMP::Host(host_imp))
                }),
            ),
            guest_method_signatures: HashMap::default(),
            // maybe this should be 0 for NSObject? does it matter?
            instance_start: size,
            instance_size: size,
            ivars: HashMap::default(),
            scalar_ivars: Default::default(),
            properties: HashMap::default(),
            protocols: Vec::new(),
            is_from_bin: false,
            is_inert: false,
            is_constructing: false,
            is_dynamic: false,
            dynamic_allocations: Vec::new(),
        }
    }

    fn from_bin(class: Class, is_metaclass: bool, mem: &Mem, objc: &mut ObjC) -> Self {
        let class_struct: class_t = mem.read(class.cast());
        let superclass = class_struct.superclass;
        let class_rw_t {
            instance_start,
            instance_size,
            name,
            base_methods,
            base_protocols,
            ivars,
            _base_properties,
            ..
        } = mem.read(class_struct.data());
        // Apple's Objective-C 2.0 runtime stores `class_rw_t.name` as a
        // pointer to a NUL-terminated UTF-8 C string in `__objc_classname`
        // (see <objc/runtime.h> and `class_getName`). Some real-world
        // binaries — especially FairPlay-encrypted IPAs that were only
        // partially decrypted by tools like Clutch, or Mach-O files whose
        // `__TEXT` segment was clobbered — end up with `name` pointing at
        // bytes that aren't valid UTF-8. Previously we panicked with
        // `cstr_at_utf8().unwrap()`; mirror the real runtime instead, which
        // logs the corruption and falls back to a synthetic name derived
        // from the class pointer so the rest of the runtime stays usable.
        let name = match mem.cstr_at_utf8(name) {
            Ok(s) => s.to_string(),
            Err(_) => {
                log!(
                    "Warning: ClassHostObject::from_bin: class at {:?} has an unreadable (non-UTF-8) name at {:?}; using a synthetic placeholder.",
                    class,
                    name,
                );
                format!("_touchHLE_UnreadableClass_{:08x}", class.to_bits())
            }
        };

        let mut host_object = ClassHostObject {
            name,
            is_metaclass,
            superclass,
            methods: FxHashMap::default(),
            guest_method_signatures: FxHashMap::default(),
            instance_start,
            instance_size,
            ivars: HashMap::new(),
            scalar_ivars: Default::default(),
            properties: HashMap::new(),
            protocols: protocol_list_entries(mem, base_protocols),
            is_from_bin: true,
            is_inert: false,
            is_constructing: false,
            is_dynamic: false,
            dynamic_allocations: Vec::new(),
        };
        if !base_methods.is_null() {
            host_object.add_methods_from_bin(base_methods, mem, objc);
        }

        if !ivars.is_null() {
            host_object.add_ivars_from_bin(ivars, mem);
        }

        if !_base_properties.is_null() {
            host_object.add_properties_from_bin(_base_properties, mem);
        }

        host_object
    }

    // See methods.rs for binary method parsing

    fn make_inert(&mut self) {
        self.methods.clear();
        self.guest_method_signatures.clear();
        self.is_inert = true;
    }
}

/// Whether a class seems to be from one of various third-party advertising or
/// social network SDKs, and is replaced by a [FakeClass].
fn is_third_party_sdk_class(name: &str) -> bool {
    name.starts_with("AdMob")
    || name.starts_with("AltAds")
    || name.starts_with("Mobclix")
    // Note: the Facebook SDK namespace ("FB…") is deliberately *not*
    // substituted here. Classes handled by this function come from the
    // app's own binary, so a bundled Facebook SDK (e.g. the 3.x SDK inside
    // Subway Surfers 1.11.0) has real, working code. Faking it turns
    // `+[FBSession activeSession]` into nil, the app's `FacebookSession`
    // wrapper then dereferences it, Unity throws, and mono ends up in its
    // internal `g_assert_not_reached` trap. Classes that are only *looked
    // up* and never shipped with the app are still faked by `link_class`.
    || name.starts_with("Flurry")
    // Only the classes of the library itself. Games have classes of their
    // own, like `OpenFeintLeaderboardDelegate`, that call it.
    // <https://github.com/marmalade/openfeint>
    || matches!(name, "OpenFeint" | "OpenFeintGameCenter")
    || name.starts_with("Tapjoy")
    || name.starts_with("UA")
    || name.starts_with("GAD")
    || name.starts_with("RevMob")
    || name.starts_with("iSimulate")
    || name.starts_with("ALSdk") // AppLovin SDK
    || name.starts_with("ALAd")  // AppLovin ads
    || name.starts_with("ALEvent") // AppLovin events
    || name.starts_with("ALIncentivized") // AppLovin incentivized ads
    || name.starts_with("ALTargeting") // AppLovin targeting
    || name.starts_with("ALPrivacy")
    // AppLovin privacy settings
    || name.starts_with("Everyplay")
    // Everyplay gameplay video-recording SDK. Its capture proxy hooks the
    // GL context and installs a CCGLView frame-completion handler that
    // re-renders every frame through APPLE fence sync objects. Under
    // touchHLE that handler spins forever inside -[CCGLView presentFrame],
    // so the game never gets past its first frame. Recording is optional,
    // so faking the whole Everyplay class namespace (messages behave as if
    // sent to nil) disables capture and lets the game run.
}

/// Decide whether a certain class/metaclass pair from the guest app should use
/// fake class host objects and return the substitutions if so.
fn substitute_classes(
    bundle: &bundle::Bundle,
    mem: &Mem,
    class: Class,
    metaclass: Class,
) -> Option<(Box<FakeClass>, Box<FakeClass>)> {
    let class_struct: class_t = mem.read(class.cast());
    let class_rw_t { name, .. } = mem.read(class_struct.data());
    // If the class name bytes aren't valid UTF-8 the metadata is almost
    // certainly corrupt / still-encrypted (see comment in
    // `ClassHostObject::from_bin`). Don't try to fake-substitute such a
    // class — let the normal loader path log a warning and create a stub
    // host object instead of panicking here.
    let Ok(name) = mem.cstr_at_utf8(name) else {
        return None;
    };
    if !is_third_party_sdk_class(name)
    // <-- ДОБАВЛЕНО ЗДЕСЬ
    {
        // TODO : try to remove when sqlite3 is supported.
        if (bundle.bundle_identifier() == "com.chillingo.defenderchronicles")
            && (name == "OFHighScoreService")
        {
            log!("Applying game-specific hack for Defender Chronicles: skipping OpenFeint online high score system.");
        } else {
            return None;
        }
    }

    {
        let class_struct: class_t = mem.read(metaclass.cast());
        let class_rw_t {
            name: metaclass_name,
            ..
        } = mem.read(class_struct.data());
        // Same defensive handling as the class-name read above. In Apple's
        // runtime, `class_getName(cls) == class_getName(object_getClass(cls))`,
        // but a corrupt binary can violate that invariant; an `assert!`
        // here would crash the whole emulator over what is really just
        // malformed input. Skip the substitution instead.
        let Ok(metaclass_name) = mem.cstr_at_utf8(metaclass_name) else {
            return None;
        };
        if name != metaclass_name {
            log!(
                "Warning: substitute_classes: class name {:?} != metaclass name {:?}; skipping substitution.",
                name,
                metaclass_name,
            );
            return None;
        }
    }

    log_dbg!(
        "Note: substituting fake class for {} to improve compatibility",
        name
    );
    let class_host_object = Box::new(FakeClass {
        name: name.to_string(),
        is_metaclass: false,
    });
    let metaclass_host_object = Box::new(FakeClass {
        name: name.to_string(),
        is_metaclass: true,
    });
    Some((class_host_object, metaclass_host_object))
}

impl ObjC {
    /// Iterator over all known classes and their names.
    pub fn all_classes(&self) -> impl Iterator<Item = (&String, &Class)> {
        self.classes.iter()
    }

    pub(super) fn get_class(&self, name: &str, is_metaclass: bool, mem: &Mem) -> Option<Class> {
        let class = self.classes.get(name).copied()?;
        Some(if is_metaclass {
            Self::read_isa(class, mem)
        } else {
            class
        })
    }

    fn find_template(name: &str) -> Option<&'static ClassTemplate> {
        crate::dyld::host_class(name)
    }

    /// For use by [crate::dyld]: get the class or metaclass referenced by an
    /// external relocation in the app binary. If we don't have an
    /// implementation of the class, a placeholder is used.
    pub fn link_class(&mut self, name: &str, is_metaclass: bool, mem: &mut Mem) -> Class {
        self.link_class_inner(name, is_metaclass, mem, true)
    }

    /// For use by host functions: get a particular class. If we don't have an
    /// implementation of the class, panic.
    pub fn get_known_class(&mut self, name: &str, mem: &mut Mem) -> Class {
        self.link_class_inner(name, /* is_metaclass: */ false, mem, false)
    }

    /// For use by host functions when the caller wants to handle the
    /// "class does not exist" case gracefully (e.g. UIClassSwapper falling
    /// back to the NIB's original class when the app-defined custom class is
    /// missing). Returns `Some(class)` if the class is already registered or
    /// a host-side template exists for it; otherwise returns `None` instead
    /// of panicking or installing a placeholder.
    pub fn try_get_known_class(&mut self, name: &str, mem: &mut Mem) -> Option<Class> {
        if let Some(class) = self.get_class(name, /* is_metaclass: */ false, mem) {
            return Some(class);
        }
        if Self::find_template(name).is_some() {
            return Some(self.link_class(name, /* is_metaclass: */ false, mem));
        }
        None
    }

    /// Find a registered class that *declares* the given instance method
    /// (by selector name), or `None` if there is no such class.
    ///
    /// This scans every registered class but only matches a class that
    /// declares the method *itself* — the superclass chain is intentionally
    /// not walked, so unrelated classes that merely inherit the method cannot
    /// match. Classes without a real Objective-C method table (substituted
    /// SDK classes, unimplemented-class placeholders, etc.) are skipped.
    ///
    /// This is used by `UIApplicationMain` to recover the application delegate
    /// when the app neither wires it up through its main nib nor passes a
    /// resolvable delegate class name (some binaries reach `UIApplicationMain`
    /// with a nil/empty delegate class name, which otherwise leaves the app
    /// with no delegate and frozen on its launch image, because
    /// `application:didFinishLaunchingWithOptions:` is never delivered).
    ///
    /// When several classes match, selection is deterministic and prefers
    /// names that look like an application delegate (e.g. `AppDelegate`,
    /// `AppController`), so an unrelated class that happens to implement the
    /// selector does not shadow the real delegate.
    pub fn class_declaring_instance_method(&self, sel_name: &str) -> Option<Class> {
        let sel = self.lookup_selector(sel_name)?;
        // (preference rank, class name, class); lower rank wins, ties broken by
        // name so the result does not depend on `HashMap` iteration order.
        let mut candidates: Vec<(u8, &str, Class)> = Vec::new();
        for (name, &class) in self.classes.iter() {
            let Some(host_object) = self.get_host_object(class) else {
                continue;
            };
            let Some(class_host_object) = host_object.as_any().downcast_ref::<ClassHostObject>()
            else {
                continue;
            };
            if class_host_object.is_metaclass || !class_host_object.methods.contains_key(&sel) {
                continue;
            }
            let lower = name.to_ascii_lowercase();
            let rank = if lower.ends_with("appdelegate") || lower.ends_with("appcontroller") {
                0
            } else if lower.contains("delegate") {
                1
            } else {
                2
            };
            candidates.push((rank, name.as_str(), class));
        }
        candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        candidates.first().map(|&(_, _, class)| class)
    }

    /// `NSProxy` isn't a subclass of `NSObject`: it only has the methods of the
    /// `NSObject` protocol, and forwards all others to the real object. The
    /// class macro can't express that.
    /// <https://developer.apple.com/documentation/foundation/nsproxy>
    /// <https://developer.apple.com/documentation/objectivec/nsobjectprotocol>
    fn make_proxy_root_class(&self, proxy: &mut ClassHostObject) {
        let object: &ClassHostObject = self.borrow(proxy.superclass);
        for name in [
            "autorelease",
            "class",
            "conformsToProtocol:",
            "dealloc",
            "debugDescription",
            "description",
            "hash",
            "isEqual:",
            "isKindOfClass:",
            "isMemberOfClass:",
            "performSelector:",
            "performSelector:withObject:",
            "performSelector:withObject:withObject:",
            "release",
            "respondsToSelector:",
            "retain",
            "retainCount",
            "self",
            "superclass",
            "zone",
        ] {
            if let Some(&sel) = self.selectors.get(name) {
                if let Some(&imp) = object.methods.get(&sel) {
                    proxy.methods.entry(sel).or_insert(imp);
                }
            }
        }
        proxy.superclass = nil;
    }

    fn link_class_inner(
        &mut self,
        name: &str,
        is_metaclass: bool,
        mem: &mut Mem,
        use_placeholder: bool,
    ) -> Class {
        // The class and metaclass must be created together and tracked
        // together, so even though this function only returns one pointer, it
        // must create both. The function must not care whether the metaclass
        // is requested first, or if the class is requested first.
        if let Some(class) = self.get_class(name, is_metaclass, mem) {
            return class;
        };

        // An empty or otherwise garbage class name never corresponds to a real
        // class. The real Objective-C runtime returns nil for such lookups
        // (e.g. `objc_getClass("") == nil`). These names show up in touchHLE
        // when a guest reads a class name (or a `Class` pointer) from
        // uninitialised/corrupt memory — e.g. a NULL-page read returning all
        // zeroes decodes to the empty string. Registering a placeholder class
        // under such a name is actively harmful: it (a) pollutes the class
        // table so every subsequent lookup of that name returns a non-nil
        // placeholder, breaking the documented "class not loaded -> nil"
        // contract apps rely on for feature detection, and (b) leads the guest
        // to send messages (e.g. `+new`) to a bogus class, which here was
        // observed to spin in a tight loop printing
        // `Class "" ... is unimplemented. Call to class method "new".`
        // forever. Refuse to create/register such classes and return nil so
        // the guest sees the same "no such class" result a real device would.
        if name.is_empty() || name.chars().any(|c| c.is_control() || !c.is_ascii()) {
            log_dbg!(
                "Refusing to link class with empty/garbage name {:?}; returning nil.",
                name
            );
            return nil;
        }

        let class_host_object: Box<dyn AnyHostObject>;
        let metaclass_host_object: Box<dyn AnyHostObject>;
        if let Some(template) = Self::find_template(name) {
            // We have a template (host implementation) for this class, use it.
            if let Some(superclass_name) = template.superclass {
                // В реальном Objective-C рантайме классы могут загружаться
                // динамически.
                // Вместо жесткого падения (assert!), если шаблон суперкласса не
                // найден,
                // мы просто логируем это и позволяем рантайму легально создать
                // UnimplementedClass (или FakeClass) через механизм link_class.
                // Это честное поведение динамического линкера: иерархия
                // сохраняется!
                if Self::find_template(superclass_name).is_none() {
                    log!("Warning: Host class template {} inherits from missing {}, falling back to dynamic placeholder.", name, superclass_name);
                }
            }

            let mut host_object = ClassHostObject::from_template(
                template,
                /* is_metaclass: */ false,
                /* superclass: */
                template
                    .superclass
                    .map(|name| {
                        self.link_class(name, /* is_metaclass: */ false, mem)
                    })
                    .unwrap_or(nil),
                self,
            );
            if name == "NSProxy" {
                self.make_proxy_root_class(&mut host_object);
            }
            class_host_object = Box::new(host_object);
            metaclass_host_object = Box::new(ClassHostObject::from_template(
                template,
                /* is_metaclass: */ true,
                /* superclass: */
                template
                    .superclass
                    .map(|name| {
                        self.link_class(name, /* is_metaclass: */ true, mem)
                    })
                    .unwrap_or(nil),
                self,
            ));
        } else {
            // ЗДЕСЬ ДОБАВЛЕНА ЛОГИКА ДЛЯ ДИНАМИЧЕСКИХ КЛАССОВ (GAD и др.)
            let is_fake = name.starts_with("AdMob")
                || name.starts_with("AltAds")
                || name.starts_with("Mobclix")
                || name.starts_with("FB")
                || name.starts_with("Flurry")
                || name.starts_with("OpenFeint")
                || name.starts_with("Tapjoy")
                || name.starts_with("UA")
                || name.starts_with("GAD")
                || name.starts_with("iSimulate")
                // SpringBoard private classes (e.g. "SBSceneFor%@" → "SBSceneFor(null)").
                // Apps probing for jailbroken-device features look these up
                // via NSClassFromString and only act if they exist; returning
                // a fake class lets the probe fail gracefully instead of
                // panicking. Restricted to the known SBScene prefix to avoid
                // accidentally swallowing real third-party SB-prefixed libs.
                || name.starts_with("SBScene")
                || name.starts_with("SBSystem"); // <-- ДОБАВЛЕНО ЗДЕСЬ

            // Note: empty/garbage class names are rejected earlier in this
            // function (they return nil), so by this point `name` is a
            // plausible, if unknown, class name.
            if !use_placeholder && !is_fake {
                // Historically this branch panicked. In the real
                // Objective-C runtime, looking up a class that doesn't
                // exist returns `nil` and the caller deals with it — it
                // never aborts the process. Apps frequently reference
                // classes that don't exist in the iOS version they
                // actually run on (e.g. UICollectionViewCell on iOS < 6),
                // or that touchHLE has no host implementation for, and
                // they expect to either fall back to a default class or
                // to detect the absence at runtime. Crashing here breaks
                // perfectly valid apps, so instead we log a loud warning
                // and install an UnimplementedClass placeholder, matching
                // the behaviour of the `link_class` (dyld) path.
                log!(
                    "Warning: get_known_class({:?}) — no host implementation; \
                     installing a placeholder. Some features depending on this \
                     class may not work.",
                    name
                );
            }

            if is_fake {
                class_host_object = Box::new(FakeClass {
                    name: name.to_string(),
                    is_metaclass: false,
                });
                metaclass_host_object = Box::new(FakeClass {
                    name: name.to_string(),
                    is_metaclass: true,
                });
            } else {
                // We don't have a real implementation for this class, use a
                // placeholder.
                class_host_object = Box::new(UnimplementedClass {
                    name: name.to_string(),
                    is_metaclass: false,
                });
                metaclass_host_object = Box::new(UnimplementedClass {
                    name: name.to_string(),
                    is_metaclass: true,
                });
            }
        }

        // NSObject's metaclass is special: it is its own metaclass, and it's
        // the superclass of all other metaclasses.
        // (FIXME: this actually should apply to any class hiearchy root.)
        // This creates a chicken-and-egg problem so it has a special path.
        let metaclass = if name == "NSObject" {
            let metaclass = mem.alloc_and_write(objc_object { isa: nil });
            mem.write(metaclass, objc_object { isa: metaclass });
            self.register_static_object(metaclass, metaclass_host_object);
            metaclass
        } else {
            let isa = self.link_class("NSObject", /* is_metaclass: */ true, mem);
            self.alloc_static_object(isa, metaclass_host_object, mem)
        };

        let class = self.alloc_static_object(metaclass, class_host_object, mem);
        if name == "NSObject" {
            // NSObject's metaclass has its class as the superclass.
            self.borrow_mut::<ClassHostObject>(metaclass).superclass = class;
        }

        self.classes.insert(name.to_string(), class);
        if is_metaclass {
            metaclass
        } else {
            class
        }
    }

    /// For use by [crate::dyld]: register all the classes from the application
    /// binary.
    pub fn register_bin_classes(&mut self, bundle: &bundle::Bundle, bin: &MachO, mem: &mut Mem) {
        let Some(list) = bin.get_section("__objc_classlist") else {
            return;
        };

        assert!(list.size % 4 == 0);
        let base: ConstPtr<Class> = Ptr::from_bits(list.addr);
        let total_entries = list.size / 4;
        let mut garbage_entries: u32 = 0;
        for i in 0..total_entries {
            let class = mem.read(base + i);
            let metaclass = Self::read_isa(class, mem);

            // A truncated Mach-O (e.g. Bug Heroes Quest's trimmed armv6 slice,
            // whose __DATA is entirely past EOF and therefore zero-filled) can
            // have __objc_classlist entries pointing into zeroed memory: the
            // class pointer itself reads as nil, or the class struct is zeroed
            // so its isa (the metaclass) reads as nil. A real class always has
            // both. Skip garbage entries *before* anything else: registering a
            // nil object is a no-op in register_static_object, so the name
            // would still be inserted into `self.classes` below and the
            // inheritance pass would panic on `get_host_object(nil).unwrap()`.
            if class == nil || metaclass == nil {
                garbage_entries += 1;
                continue;
            }

            let substitute = substitute_classes(bundle, mem, class, metaclass);
            // An object that does nothing is closer to what an app expects
            // of an ad SDK than none: it can be a subview or in an array, and
            // MonoTouch throws an exception if there is none. But an empty
            // screen on top of the game couldn't be left.
            let is_inert =
                substitute.is_some() && !self.is_screen_class(class, mem, /* depth: */ 0);
            let name = if let Some(fakes) = substitute.filter(|_| !is_inert) {
                let (class_host_object, metaclass_host_object) = fakes;
                assert!(class_host_object.name == metaclass_host_object.name);
                let name = class_host_object.name.clone();

                self.register_static_object(class, class_host_object);
                self.register_static_object(metaclass, metaclass_host_object);
                name
            } else {
                let class_host_object = Box::new(ClassHostObject::from_bin(
                    class, /* is_metaclass: */ false, mem, self,
                ));
                let mut metaclass_host_object = Box::new(ClassHostObject::from_bin(
                    metaclass, /* is_metaclass: */ true, mem, self,
                ));
                // Apple's Objective-C runtime guarantees that a class and its
                // metaclass always share the same NUL-terminated UTF-8 name:
                // `class_getName(cls)` and `class_getName(object_getClass(cls))`
                // return the identical string (see <objc/runtime.h>). In a
                // healthy Mach-O the `class_rw_t.name` pointer of the class and
                // its metaclass point at the very same C string. Real-world
                // binaries break this in two ways: (1) partially-decrypted
                // FairPlay IPAs whose `__objc_classname` bytes are unreadable,
                // so `from_bin` substitutes a per-pointer synthetic placeholder
                // that necessarily diverges between class and metaclass; and
                // (2) clobbered `__TEXT` segments where the metaclass name
                // pointer reads a *different* but still valid-UTF-8 string.
                // Apple's runtime never crashes on either; it simply uses the
                // class's name. Mirror that: treat the class side as canonical
                // and force the metaclass to match, unconditionally. This
                // removes the previous `assert!` that aborted the whole VM
                // (observed with GameStop_iOS, whose class/metaclass names were
                // both readable yet mismatched).
                if class_host_object.name != metaclass_host_object.name {
                    log!(
                        "Note: harmonizing mismatched class/metaclass names \
                         ({:?} vs {:?}) to {:?} for class at {:?}/{:?} (Apple's \
                         runtime guarantees they are identical).",
                        class_host_object.name,
                        metaclass_host_object.name,
                        class_host_object.name,
                        class,
                        metaclass,
                    );
                    metaclass_host_object.name = class_host_object.name.clone();
                }
                let mut class_host_object = class_host_object;
                if is_inert {
                    class_host_object.make_inert();
                    metaclass_host_object.make_inert();
                }
                let name = class_host_object.name.clone();

                self.register_static_object(class, class_host_object);
                self.register_static_object(metaclass, metaclass_host_object);
                name
            };

            self.classes.insert(name.to_string(), class);
        }

        if garbage_entries > 0 {
            log!(
                "Warning: register_bin_classes: {garbage_entries} of {total_entries} ObjC class entries were garbage (truncated/zero-filled binary — the .ipa is likely damaged); the app may fail to start or misbehave."
            );
        }
    }

    /// Whether a class from an app binary descends from `UIViewController` or
    /// `UIWindow`. Its superclasses may not have been registered yet.
    fn is_screen_class(&self, class: Class, mem: &Mem, depth: u32) -> bool {
        if class == nil || depth > 32 {
            return false;
        }
        match self.try_get_class_name(class) {
            Some("UIViewController" | "UIWindow") => return true,
            Some("NSObject" | "UIView") => return false,
            _ => (),
        }
        let superclass = match self.get_host_object(class) {
            Some(host_object) => match host_object.as_any().downcast_ref::<ClassHostObject>() {
                Some(class_host_object) => class_host_object.superclass,
                // Unknown, so rather nothing than an empty screen.
                None => return true,
            },
            None => mem.read(class.cast::<class_t>()).superclass,
        };
        self.is_screen_class(superclass, mem, depth + 1)
    }

    /// The name of the first inert class (see [ClassHostObject::is_inert]) in
    /// the superclass chain, with that class and whether it is a metaclass.
    pub(super) fn inert_class_in_chain(&self, mut class: Class) -> Option<(Class, String, bool)> {
        while class != nil {
            let host_object = self.get_host_object(class)?;
            let class_host_object = host_object.as_any().downcast_ref::<ClassHostObject>()?;
            if class_host_object.is_inert {
                return Some((
                    class,
                    class_host_object.name.clone(),
                    class_host_object.is_metaclass,
                ));
            }
            class = class_host_object.superclass;
        }
        None
    }

    /// Whether an object stands in for one of an ad SDK. If it is a view, it
    /// is empty and must not take touches from what the player sees there.
    pub fn is_inert_object(&self, object: id, mem: &Mem) -> bool {
        self.inert_class_in_chain(Self::read_isa(object, mem))
            .is_some()
    }

    pub(crate) fn reconcile_bin_class_ivars(&mut self, mem: &mut Mem) {
        // Host classes are linked lazily. A class list can be empty, contain
        // only independent roots, or have every entry skipped above. In those
        // cases non-lazy symbol binding need not have loaded NSObject at all.
        // Materialize the real host implementation before building the graph,
        // rather than assuming a guest class import has already done so.
        // get_known_class preserves an already registered class and its identity;
        // it does not reparent independent guest roots to NSObject.
        self.get_known_class("NSObject", mem);

        let mut queue = VecDeque::<Class>::new();
        let mut found_ns_object = false;
        // Second pass to build an inverted inheritance graph
        let mut inverted_inheritance = HashMap::<Class, Vec<Class>>::new();
        for (name, class) in self.classes.iter() {
            log_dbg!("class name {}", name);
            if name == "NSObject" {
                assert!(!found_ns_object);
                found_ns_object = true;
            }
            let class_host_object = self
                .get_host_object(*class)
                .unwrap()
                .as_any()
                .downcast_ref();
            let Some(ClassHostObject { superclass, .. }) = class_host_object else {
                // Skip FakeClass or UnimplementedClass
                continue;
            };

            if *superclass != nil {
                inverted_inheritance
                    .entry(*superclass)
                    .and_modify(|v| v.push(*class))
                    .or_insert(vec![*class]);
            } else {
                assert!(!queue.contains(class));
                queue.push_back(*class);
            }
        }
        // At least NSObject should be found as a root object
        assert!(found_ns_object);
        // Third pass to ensure no superclass has "grown into" any of its
        // subclasses.
        // (https://alwaysprocessing.blog/2023/03/12/objc-ivar-abi)

        // BFS starting from root(s) for ivar reconciliation
        //
        // It is required to be traversed in this order,
        // as one overgrown class potentially implies
        // reconciliation for _all of subclasses_
        while !queue.is_empty() {
            let next = queue.pop_front().unwrap();
            let (need, mut diff) = self.need_ivar_reconciliation(next);
            if crate::env_flag_cached!("TOUCHHLE_TRACE_IVARS") {
                let (class_name, superclass, instance_start, instance_size) = {
                    let host = self.borrow::<ClassHostObject>(next);
                    (
                        host.name.clone(),
                        host.superclass,
                        host.instance_start,
                        host.instance_size,
                    )
                };
                if class_name.starts_with("CC") {
                    let superclass_size = if superclass == nil {
                        0
                    } else {
                        self.borrow::<ClassHostObject>(superclass).instance_size
                    };
                    log!(
                        "IVAR-LAYOUT class={} start={} size={} superclass_size={} need={} diff={}",
                        class_name,
                        instance_start,
                        instance_size,
                        superclass_size,
                        need,
                        diff
                    );
                }
            }
            if need {
                let (name, superclass) = {
                    let host = self.borrow::<ClassHostObject>(next);
                    (host.name.clone(), host.superclass)
                };
                let superclass_name = self.borrow::<ClassHostObject>(superclass).name.clone();
                log_dbg!(
                    "Class {} need ivar reconciliation with superclass {}!",
                    name,
                    superclass_name
                );
                let ClassHostObject {
                    ref mut instance_start,
                    ref mut instance_size,
                    ref mut ivars,
                    ..
                } = self.borrow_mut(next);

                if !ivars.is_empty() {
                    let mut max_alignment: u32 = 1;
                    for ivar in ivars.values() {
                        if !ivar.offset.is_null() {
                            max_alignment = max_alignment.max(ivar.alignment);
                        }
                    }

                    let align_mask = max_alignment - 1;
                    diff = (diff + align_mask) & !align_mask;

                    for ivar in ivars.values() {
                        if !ivar.offset.is_null() {
                            let old_offset = mem.read(ivar.offset);
                            if let Some(adjusted_offset) = old_offset.checked_add(diff) {
                                if crate::env_flag_cached!("TOUCHHLE_TRACE_IVARS")
                                    && name.starts_with("CC")
                                {
                                    log!(
                                        "IVAR-OFFSET class={} slot={:?} old={} diff={} new={}",
                                        name,
                                        ivar.offset,
                                        old_offset,
                                        diff,
                                        adjusted_offset
                                    );
                                }
                                mem.write(ivar.offset.cast_mut(), adjusted_offset);
                            } else {
                                log!(
                                    "Warning: class {} ivar offset overflow while reconciling by {} bytes; leaving offset unchanged.",
                                    name,
                                    diff
                                );
                            }
                        }
                    }
                }

                *instance_start += diff;
                *instance_size += diff;
            }
            if let Some(subclasses) = inverted_inheritance.get(&next) {
                queue.extend(subclasses);
            }
        }
    }

    fn need_ivar_reconciliation(&mut self, class: Class) -> (bool, u32) {
        let class_host_object = self.get_host_object(class).unwrap().as_any().downcast_ref();
        let Some(ClassHostObject {
            name,
            superclass,
            instance_start,
            instance_size,
            ..
        }) = class_host_object
        else {
            // The class might be a FakeClass or UnimplementedClass
            // In those cases we move on as they don't have ivars
            return (false, 0);
        };
        log_dbg!(
            "Checking need_ivar_reconciliation for {}, start {}, size {}",
            name,
            instance_start,
            instance_size
        );
        if *superclass == nil {
            return (false, 0);
        }

        let superclass_host_object = self
            .get_host_object(*superclass)
            .unwrap()
            .as_any()
            .downcast_ref();
        let Some(ClassHostObject {
            instance_size: superclass_instance_size,
            ..
        }) = superclass_host_object
        else {
            // Superclass could also be a FakeClass or UnimplementedClass
            return (false, 0);
        };

        let need = instance_start < superclass_instance_size;
        let diff = if need {
            superclass_instance_size - instance_start
        } else {
            0
        };
        (need, diff)
    }

    /// Dumps all classes available to the emulator in JSON to stdout.
    ///
    /// The JSON has the following form:
    /// ```json
    /// {
    ///     "object": "classes",
    ///     "classes": [
    ///         {
    ///             "name": ((name of class)),
    ///             "super": ((name of superclass, if available)),
    ///             "class_type": (("normal" | "unimplemented" | "fake"))
    ///         },
    ///         ...
    ///     ]
    /// }
    /// ```
    pub fn dump_classes(&self, file: &mut std::fs::File) -> Result<(), std::io::Error> {
        use std::io::Write;
        writeln!(file, "{{\n    \"object\": \"classes\",\n    \"classes\": [")?;
        for (i, (_, o)) in self.classes.iter().enumerate() {
            // Why doesn't json allow trailing commas...
            let comma = if i == self.classes.len() - 1 { "" } else { "," };
            let host_obj = self.get_host_object(*o).unwrap();

            if let Some(ClassHostObject {
                name,
                superclass: sup,
                ..
            }) = host_obj.as_any().downcast_ref()
            {
                if *sup == nil {
                    writeln!(
                        file,
                        "        {{ \"name\": \"{name}\", \"class_type\": \"normal\" }}{comma}"
                    )?;
                } else {
                    writeln!(
                        file,
                        "        {{ \"name\": \"{}\", \"super\": \"{}\", \"class_type\": \"normal\" }}{}",
                         name, self.get_class_name(*sup), comma
                    )?;
                }
            } else if let Some(UnimplementedClass { name, .. }) = host_obj.as_any().downcast_ref() {
                writeln!(
                    file,
                    "        {{ \"name\": \"{name}\", \"class_type\": \"unimplemented\" }}{comma}"
                )?;
            } else if let Some(FakeClass { name, .. }) = host_obj.as_any().downcast_ref() {
                writeln!(
                    file,
                    "        {{ \"name\": \"{name}\", \"class_type\": \"fake\" }}{comma}"
                )?;
            } else {
                log!(
                    "Warning: dump_classes: encountered unrecognized class host object; emitting placeholder entry.",
                );
                writeln!(
                    file,
                    "        {{ \"name\": \"<unknown>\", \"class_type\": \"unknown\" }}{comma}"
                )?;
            }
        }
        writeln!(file, "    ]\n}}")
    }

    /// For use by [crate::dyld]: register all the categories from the
    /// application binary.
    pub fn register_bin_categories(&mut self, bin: &MachO, mem: &mut Mem) {
        let Some(list) = bin.get_section("__objc_catlist") else {
            return;
        };

        assert!(list.size % 4 == 0);
        let base: ConstPtr<ConstPtr<category_t>> = Ptr::from_bits(list.addr);
        for i in 0..(list.size / 4) {
            let cat_ptr = mem.read(base + i);
            let data = mem.read(cat_ptr);

            // `category_t` is `#[repr(C, packed)]`, so `data.name` can't be
            // borrowed directly (unaligned). Copy out the pointer first.
            let name_ptr = data.name;
            let name = match mem.cstr_at_utf8(name_ptr) {
                Ok(s) => s,
                Err(_) => {
                    log!(
                        "Warning: register_bin_categories: category at {:?} has an unreadable (non-UTF-8) name at {:?}; skipping.",
                        cat_ptr,
                        name_ptr,
                    );
                    continue;
                }
            };
            let class = data.class;
            let category_protocol_list = data.protocols;
            // In a truncated binary the category entry itself can live in
            // zero-filled memory (nil/garbage class pointer), or it can target
            // a class that was skipped as garbage in register_bin_classes.
            // Skip instead of panicking on get_host_object().unwrap().
            if class == nil || !self.objects.contains_key(&class) {
                log!(
                    "Warning: register_bin_categories: skipping category #{i} — its class ({class:?}) is nil or was not registered (truncated binary)"
                );
                continue;
            }
            let category_protocols = protocol_list_entries(mem, category_protocol_list);
            let is_class_host_object = self
                .get_host_object(class)
                .is_some_and(|host| host.as_any().is::<ClassHostObject>());
            if is_class_host_object {
                let class_host_object = self.borrow_mut::<ClassHostObject>(class);
                for protocol in category_protocols {
                    if !class_host_object.protocols.contains(&protocol) {
                        class_host_object.protocols.push(protocol);
                    }
                }
            }
            let metaclass = Self::read_isa(class, mem);
            for (class, methods) in [
                (class, data.instance_methods),
                (metaclass, data.class_methods),
            ] {
                if methods.is_null() {
                    continue;
                }

                let any = self.get_host_object(class).unwrap().as_any();
                if any.is::<FakeClass>() || any.is::<UnimplementedClass>() {
                    continue;
                }
                if any
                    .downcast_ref::<ClassHostObject>()
                    .is_some_and(|class_host_object| class_host_object.is_inert)
                {
                    continue;
                }

                // Horrible workaround to avoid double-borrowing self:
                // temporarily replace the class object.
                let mut host_obj = std::mem::replace(
                    self.borrow_mut::<ClassHostObject>(class),
                    ClassHostObject {
                        name: Default::default(),
                        is_metaclass: Default::default(),
                        superclass: nil,
                        methods: Default::default(),
                        guest_method_signatures: Default::default(),
                        instance_start: Default::default(),
                        instance_size: Default::default(),
                        ivars: Default::default(),
                        scalar_ivars: Default::default(),
                        properties: Default::default(),
                        protocols: Default::default(),
                        is_from_bin: Default::default(),
                        is_inert: false,
                        is_constructing: false,
                        is_dynamic: false,
                        dynamic_allocations: Vec::new(),
                    },
                );
                log_dbg!(
                    "Adding {} methods from guest app category \"{}\" {:?} to {} \"{}\" {:?}",
                    if host_obj.is_metaclass {
                        "class"
                    } else {
                        "instance"
                    },
                    name,
                    cat_ptr,
                    if host_obj.is_metaclass {
                        "metaclass"
                    } else {
                        "class"
                    },
                    host_obj.name,
                    class,
                );
                host_obj.add_methods_from_bin(methods, mem, self);
                *self.borrow_mut::<ClassHostObject>(class) = host_obj;
            }
        }
    }

    pub fn class_is_subclass_of(&self, class: Class, superclass: Class) -> bool {
        if class == superclass {
            return true;
        }

        let mut class = class;
        loop {
            let &ClassHostObject {
                superclass: next, ..
            } = self.borrow(class);
            if next == nil {
                return false;
            } else if next == superclass {
                return true;
            } else {
                class = next;
            }
        }
    }

    /// Check whether `class` is a placeholder for a class touchHLE/HyperHLE
    /// does not implement (an `UnimplementedClass` host object).
    pub fn is_unimplemented_class(&self, class: Class) -> bool {
        if class == nil {
            return false;
        }
        let Some(host_object) = self.get_host_object(class) else {
            return false;
        };
        matches!(
            host_object.as_any().downcast_ref(),
            Some(UnimplementedClass { .. })
        )
    }

    /// Check whether `class` is a "fake" class (a `FakeClass` host object),
    /// i.e. one we tolerate the existence of without truly implementing.
    pub fn is_fake_class(&self, class: Class) -> bool {
        if class == nil {
            return false;
        }
        let Some(host_object) = self.get_host_object(class) else {
            return false;
        };
        matches!(host_object.as_any().downcast_ref(), Some(FakeClass { .. }))
    }

    pub fn get_class_name(&self, class: Class) -> &str {
        // Previously this `expect`-ed and panicked the whole emulator if the
        // class pointer didn't have a registered host object (e.g. when the
        // app sends a message to an object whose isa was clobbered, or when
        // a `borrow::<ClassHostObject>` already produced a phantom object —
        // see the "SUPER HACK! Faking borrow for missing object (null) of
        // type ClassHostObject" warnings that immediately precede the crash
        // in older logs). Recovering with a placeholder name keeps the rest
        // of the runtime running so logs/diagnostics still print useful
        // info instead of taking down the whole process.
        self.try_get_class_name(class).unwrap_or_else(|| {
            log!(
                "Warning: get_class_name: no host object for class {:?}; \
                 returning \"<unknown>\".",
                class,
            );
            "<unknown>"
        })
    }

    /// Whether instances of `class` conform to `protocol`, a `protocol_t` from
    /// the app binary (touchHLE doesn't fix up protocol references, so that's
    /// what `@protocol()` gives). Protocols are compared by name. Returns
    /// `None` if this can't be known because the class inherits from a host
    /// class other than `NSObject`.
    pub fn class_conforms_to_bin_protocol(
        &self,
        mem: &Mem,
        class: Class,
        protocol: id,
    ) -> Option<bool> {
        if protocol == nil {
            return Some(false);
        }
        let name_ptr = protocol_get_name(mem, protocol);
        if name_ptr.is_null() {
            return None;
        }
        let name = mem.cstr_at(name_ptr);
        if name == b"NSObject" {
            return Some(true);
        }
        let mut class = class;
        while class != nil {
            let ClassHostObject {
                name: class_name,
                protocols,
                is_from_bin,
                superclass,
                ..
            } = self.get_host_object(class)?.as_any().downcast_ref()?;
            if protocols
                .iter()
                .any(|&adopted| protocol_adopts_protocol_named(mem, adopted, name, 0))
            {
                return Some(true);
            }
            if !is_from_bin {
                return if class_name == "NSObject" {
                    Some(false)
                } else {
                    None
                };
            }
            class = *superclass;
        }
        Some(false)
    }

    pub fn class_is_metaclass(&self, class: Class) -> bool {
        self.get_host_object(class)
            .and_then(|host_object| host_object.as_any().downcast_ref::<ClassHostObject>())
            .is_some_and(|class| class.is_metaclass)
    }

    pub fn get_superclass(&self, class: Class) -> Class {
        let &ClassHostObject { superclass, .. } = self.borrow(class);
        superclass
    }

    pub fn try_get_class_name(&self, class: Class) -> Option<&str> {
        let host_object = self.get_host_object(class)?;
        if let Some(ClassHostObject { name, .. }) = host_object.as_any().downcast_ref() {
            Some(name)
        } else if let Some(UnimplementedClass { name, .. }) = host_object.as_any().downcast_ref() {
            Some(name)
        } else if let Some(FakeClass { name, .. }) = host_object.as_any().downcast_ref() {
            Some(name)
        } else {
            None
        }
    }
}

pub fn objc_getClass(env: &mut crate::Environment, name: ConstPtr<u8>) -> Class {
    let class = lookup_class(env, name);
    let hook = env.objc.get_class_hook;
    if class != nil || name.is_null() || hook.to_ptr().is_null() {
        return class;
    }
    call_lookup_hook(env, hook, name).unwrap_or(nil)
}

fn lookup_class(env: &mut crate::Environment, name: ConstPtr<u8>) -> Class {
    if name.is_null() {
        return nil;
    }

    let name_str = match env.mem.cstr_at_utf8(name) {
        Ok(s) => s.to_string(),
        Err(_) => return nil,
    };
    if let Some(class) = env.objc.get_class(&name_str, false, &env.mem) {
        return class;
    }

    if ObjC::find_template(&name_str).is_some() {
        return env.objc.link_class(&name_str, false, &mut env.mem);
    }

    nil
}

fn call_lookup_hook<I: crate::abi::GuestArg, O: crate::mem::SafeRead + Default>(
    env: &mut crate::Environment,
    hook: crate::abi::GuestFunction,
    input: I,
) -> Option<O> {
    use crate::abi::CallFromHost;
    let out = env.mem.alloc_and_write(O::default());
    let success: bool = hook.call_from_host(env, (input, out));
    let result = success.then(|| env.mem.read(out));
    env.mem.free(out.cast());
    result
}

pub(super) fn _touchHLE_empty_getClassHook(
    _env: &mut crate::Environment, _name: ConstPtr<u8>, _out: crate::mem::MutPtr<Class>,
) -> bool {
    false
}

pub(super) fn objc_setHook_getClass(
    env: &mut crate::Environment, hook: crate::abi::GuestFunction, out: crate::mem::MutPtr<crate::abi::GuestFunction>,
) {
    let mut old = std::mem::replace(&mut env.objc.get_class_hook, hook);
    if !out.is_null() {
        if old.to_ptr().is_null() {
            old = env.dyld.create_proc_address(&mut env.mem, &mut env.cpu, "__touchHLE_empty_getClassHook").unwrap();
        }
        env.mem.write(out, old);
    }
}

pub(super) fn _touchHLE_default_imageNameHook(
    env: &mut crate::Environment, class: Class, out: crate::mem::MutPtr<ConstPtr<u8>>,
) -> bool {
    let Some(index) = env.bins.iter().position(|bin| {
        bin.mapped_segments.iter().any(|range| range.contains(&class.to_bits()))
    }) else { return false; };
    let ptr = if let Some(&existing) = env.objc.image_paths.get(&index) {
        existing
    } else {
        let ptr = env.mem.alloc_and_write_cstr(env.bins[index].name.as_bytes()).cast_const();
        env.objc.image_paths.insert(index, ptr);
        ptr
    };
    if !out.is_null() {
        env.mem.write(out, ptr);
    }
    true
}

pub(super) fn objc_setHook_getImageName(
    env: &mut crate::Environment, hook: crate::abi::GuestFunction, out: crate::mem::MutPtr<crate::abi::GuestFunction>,
) {
    let mut old = std::mem::replace(&mut env.objc.get_image_name_hook, hook);
    if !out.is_null() {
        if old.to_ptr().is_null() {
            old = env.dyld.create_proc_address(&mut env.mem, &mut env.cpu, "__touchHLE_default_imageNameHook").unwrap();
        }
        env.mem.write(out, old);
    }
}

pub(super) fn class_getImageName(env: &mut crate::Environment, class: Class) -> ConstPtr<u8> {
    let hook = env.objc.get_image_name_hook;
    if !hook.to_ptr().is_null() {
        return call_lookup_hook(env, hook, class).unwrap_or_default();
    }
    let out = env.mem.alloc_and_write(ConstPtr::<u8>::null());
    _touchHLE_default_imageNameHook(env, class, out);
    let ptr = env.mem.read(out);
    env.mem.free(out.cast());
    ptr
}

pub(super) fn _objc_realizeClassFromSwift(env: &mut crate::Environment, class: Class, previous: Class) -> Class {
    // Metadata already registered from loaded images can be used directly.
    // Dynamically relocated Swift metadata needs class-table updates.
    if env.objc.get_host_object(class).is_some() {
        class
    } else if env.objc.get_host_object(previous).is_some() {
        previous
    } else {
        nil
    }
}

pub(super) fn objc_destructInstance(env: &mut crate::Environment, object: id) -> id {
    if object != nil {
        super::objc_removeAssociatedObjects(env, object);
        env.objc.zero_weak_references_for(object, &mut env.mem);
    }
    object
}

pub fn object_dispose(env: &mut crate::Environment, object: id) -> id {
    objc_destructInstance(env, object);
    env.objc.dealloc_object(object, &mut env.mem);
    nil
}

/// `const char *object_getClassName(id obj)`: the result of `class_getName()`
/// for the object's class, or "nil".
/// <https://github.com/PureDarwin/PureDarwin/blob/7d1df4d5c816a27a134705f5d4652578a153f25d/src/Libraries/objc4/runtime/objc-class.mm>
pub fn object_getClassName(env: &mut crate::Environment, obj: id) -> ConstPtr<u8> {
    let class = object_getClass(env, obj);
    class_getName(env, class)
}

/// https://developer.apple.com/documentation/objectivec/object_setclass(_:_:)
pub fn object_setClass(env: &mut crate::Environment, object: id, class: Class) -> Class {
    if object == nil {
        return nil;
    }
    let previous = super::ObjC::read_isa(object, &env.mem);
    env.mem.write(object.cast::<Class>(), class);
    previous
}

pub fn object_getClass(env: &mut crate::Environment, obj: id) -> Class {
    if obj.is_null() {
        return nil;
    }

    let objc_obj: objc_object = env.mem.read(obj.cast());
    objc_obj.isa
}

/// ARC return-value helpers use the ordinary retain/autorelease fallback.
/// We do not implement the caller/callee optimisation that elides the pair.
/// Their argument is an object, not a C string naming an Objective-C class.
pub fn objc_retainAutoreleasedReturnValue(env: &mut crate::Environment, obj: id) -> id {
    crate::objc::retain(env, obj)
}

pub fn objc_autoreleaseReturnValue(env: &mut crate::Environment, obj: id) -> id {
    crate::objc::autorelease(env, obj)
}

pub fn objc_retainAutoreleaseReturnValue(env: &mut crate::Environment, obj: id) -> id {
    objc_retainAutorelease(env, obj)
}

/// The opaque token is a retained NSAutoreleasePool. Its implementation
/// already tracks nested pools per guest thread and drains inner pools first.
pub fn objc_autoreleasePoolPush(env: &mut crate::Environment) -> MutVoidPtr {
    let pool: id = crate::objc::msg_class![env; NSAutoreleasePool new];
    pool.cast_void()
}

pub fn objc_autoreleasePoolPop(env: &mut crate::Environment, context: MutVoidPtr) {
    if !context.is_null() {
        let pool: id = context.cast();
        let (): () = crate::objc::msg![env; pool drain];
    }
}

pub fn class_getSuperclass(env: &mut crate::Environment, cls: Class) -> Class {
    if cls.is_null() {
        return nil;
    }
    env.objc.get_superclass(cls)
}

/// The instance's ivar storage rounded to a guest pointer boundary.
/// https://github.com/apple-oss-distributions/objc4/blob/objc4-779.1/runtime/objc-class.mm
pub fn class_getInstanceSize(env: &mut crate::Environment, cls: Class) -> GuestUSize {
    if cls.is_null() {
        return 0;
    }
    let size = env.objc.class_instance_size(cls);
    size.checked_add(3).expect("Class instance size overflows") & !3
}

/// The built-in classes keep state outside of guest memory, which their
/// `+allocWithZone:` creates. Call that implementation if `cls` inherits from
/// such a class, but not an app's override, which may be the caller.
fn alloc_with_host_state(env: &mut crate::Environment, cls: Class) -> Option<id> {
    let sel = env
        .objc
        .lookup_selector_or_register("allocWithZone:", &mut env.mem);
    let mut subclass = None;
    let mut metaclass = super::ObjC::read_isa(cls, &env.mem);
    loop {
        let host_object = env.objc.get_host_object(metaclass)?;
        let class: &ClassHostObject = host_object.as_any().downcast_ref()?;
        if let Some(super::IMP::Host(_)) = class.methods.get(&sel) {
            if class.name == "NSObject" {
                return None;
            }
            break;
        }
        subclass = Some(metaclass);
        metaclass = class.superclass;
    }
    let zone = crate::mem::MutVoidPtr::null();
    let Some(class) = subclass else {
        return Some(crate::objc::msg![env; cls allocWithZone:zone]);
    };
    let super_ptr = env.mem.alloc_and_write(super::objc_super {
        receiver: cls,
        class,
    });
    let object = super::msg_send_super2(env, (super_ptr.cast_const(), sel, zone));
    env.mem.free(super_ptr.cast());
    Some(object)
}

/// Allocate zeroed instance storage without sending +alloc or -init.
/// Apple's runtime reserves at least 16 bytes and runs C++ constructors.
/// https://github.com/apple-oss-distributions/objc4/blob/objc4-779.1/runtime/objc-runtime-new.mm
pub fn class_createInstance(
    env: &mut crate::Environment,
    cls: Class,
    extra_bytes: GuestUSize,
) -> id {
    if cls == nil {
        return nil;
    }
    if let Some(object) = alloc_with_host_state(env, cls) {
        return object;
    }
    let Some(size) = class_getInstanceSize(env, cls).checked_add(extra_bytes) else {
        return nil;
    };
    let object = env.objc.alloc_object_sized(
        cls,
        size.max(16),
        Box::new(super::TrivialHostObject),
        &mut env.mem,
    );
    crate::frameworks::foundation::ns_object::invoke_cxx_constructors(env, object)
}

// ──────────────────────────────────────────────────────────────────
// Opaque `Method` handles
//
// Apple's `Method` is a pointer to the `method_t` entry inside a class's
// method list; it identifies BOTH the class that defines the method and the
// selector. touchHLE stores methods in a `HashMap<SEL, IMP>` per class, so we
// materialise a stable 8-byte guest allocation per (defining class, selector)
// pair — `[u32 class_bits][u32 selector_bits]` — and hand its pointer to the
// guest as the opaque `Method`. All `method_*` functions decode the handle
// back into (class, selector) to operate on the real method table, which is
// what makes swizzling (`method_exchangeImplementations`,
// `method_setImplementation`) actually take effect.
// ──────────────────────────────────────────────────────────────────

/// Returns the nearest class in `cls`'s superclass chain that defines an
/// uninherited implementation of `sel`, or `nil` if none does.
fn find_defining_class(env: &crate::Environment, cls: Class, sel: SEL) -> Class {
    let mut curr = cls;
    while !curr.is_null() {
        if let Some(host_obj) = env.objc.get_host_object(curr) {
            if let Some(class_obj) = host_obj.as_any().downcast_ref::<ClassHostObject>() {
                if class_obj.methods.contains_key(&sel) {
                    return curr;
                }
            }
        }
        let next = env.objc.get_superclass(curr);
        if next == curr {
            break;
        }
        curr = next;
    }
    nil
}

/// Get-or-create the stable opaque `Method` handle for a (defining class,
/// selector) pair.
fn method_handle_for(
    env: &mut crate::Environment,
    defining_class: Class,
    sel: SEL,
) -> ConstVoidPtr {
    if let Some(&existing) = env.objc.method_handles.get(&(defining_class, sel)) {
        return existing.cast_const();
    }
    let handle: crate::mem::MutPtr<u32> = env.mem.alloc(8).cast();
    env.mem.write(handle, defining_class.to_bits());
    env.mem.write(handle + 1, sel.to_bits());
    let vp: MutVoidPtr = handle.cast();
    env.objc.method_handles.insert((defining_class, sel), vp);
    vp.cast_const()
}

/// Decode a `Method` handle back into its (defining class, selector) pair.
/// Returns `None` if the pointer is NULL or was not produced by
/// [method_handle_for] (guards against the guest passing an arbitrary
/// pointer).
fn method_handle_decode(env: &crate::Environment, m: ConstVoidPtr) -> Option<(Class, SEL)> {
    if m.is_null() {
        return None;
    }
    let known = env
        .objc
        .method_handles
        .values()
        .any(|p| p.to_bits() == m.to_bits());
    if !known {
        return None;
    }
    let base: ConstPtr<u32> = m.cast();
    let cls: Class = Ptr::from_bits(env.mem.read(base));
    let sel: SEL = SEL::from_bits(env.mem.read(base + 1));
    Some((cls, sel))
}

/// Read the [IMP] stored for `sel` directly on `cls` (no inheritance walk).
fn imp_at(env: &crate::Environment, cls: Class, sel: SEL) -> Option<IMP> {
    env.objc
        .get_host_object(cls)
        .and_then(|h| h.as_any().downcast_ref::<ClassHostObject>())
        .and_then(|c| c.methods.get(&sel).copied())
}

/// Install `imp` for `sel` directly on `cls` (no inheritance walk).
fn set_imp_at(env: &mut crate::Environment, cls: Class, sel: SEL, imp: IMP) {
    let class_obj = env.objc.borrow_mut::<ClassHostObject>(cls);
    class_obj.methods.insert(sel, imp);
}

/// Convert an [IMP] into the guest pointer that Apple's `IMP` type is (a
/// function pointer). Guest implementations expose their real code address;
/// host (Rust-backed) implementations have no guest address, so we mint a
/// stable, callable stub for the host IMP and remember which IMP it stands
/// for, allowing it to be round-tripped back through
/// `method_setImplementation` / `method_exchangeImplementations`.
fn imp_to_guest_ptr(
    env: &mut crate::Environment,
    _cls: Class,
    _sel: SEL,
    imp: IMP,
) -> ConstVoidPtr {
    match imp {
        IMP::Guest(gf) => gf.to_ptr(),
        IMP::Host(host_imp) => {
            // The token must be callable: swizzling code commonly stores the
            // original IMP and later calls it directly (Firebase Analytics'
            // screen tracking does this for -[UIViewController viewDidAppear:]).
            // So it is a real SVC stub that calls the host implementation with
            // the caller's registers, just like a message send would. Tokens
            // are keyed by the implementation itself rather than by
            // (class, selector), because a stub keeps calling the host
            // function it was made for even after the method is swizzled.
            let key = host_imp as *const dyn HostIMP as *const () as usize;
            let token = if let Some(&t) = env.objc.host_imp_tokens.get(&key) {
                t
            } else {
                let stub = env
                    .dyld
                    .create_guest_function(&mut env.mem, "[host IMP]", host_imp);
                env.cpu
                    .invalidate_cache_range(stub.addr_without_thumb_bit(), 8);
                let t = MutVoidPtr::from_bits(stub.addr_with_thumb_bit());
                env.objc.host_imp_tokens.insert(key, t);
                t
            };
            env.objc.imp_tokens.insert(token.to_bits(), imp);
            token.cast_const()
        }
    }
}

/// Convert a guest `IMP` pointer received from the guest back into an [IMP].
/// A pointer previously handed out for a host implementation is looked up in
/// the token registry; anything else is treated as a guest code address.
fn guest_ptr_to_imp(env: &crate::Environment, imp: ConstVoidPtr) -> Option<IMP> {
    if imp.is_null() {
        return None;
    }
    if let Some(host_imp) = env.objc.imp_tokens.get(&imp.to_bits()) {
        return Some(*host_imp);
    }
    Some(IMP::Guest(
        crate::abi::GuestFunction::from_addr_with_thumb_bit(imp.to_bits()),
    ))
}

/// `Method class_getInstanceMethod(Class cls, SEL name)`
///
/// Per Apple's [Objective-C Runtime Reference](https://developer.apple.com/documentation/objectivec/1418889-class_getinstancemethod?language=objc):
///
/// > Returns a specified instance method for a given class, searching
/// > superclasses for the implementation. Returns `NULL` if `cls` is `Nil`,
/// > `name` is `NULL`, or instances of `cls` do not respond to `name`.
pub fn class_getInstanceMethod(
    env: &mut crate::Environment,
    cls: Class,
    name: SEL,
) -> ConstVoidPtr {
    if cls.is_null() || name.is_null() {
        return ConstVoidPtr::null();
    }
    let defining = find_defining_class(env, cls, name);
    if defining.is_null() {
        return ConstVoidPtr::null();
    }
    method_handle_for(env, defining, name)
}

/// `BOOL class_respondsToSelector(Class cls, SEL sel)`
///
/// Apple: "Returns a Boolean value that indicates whether instances of a
/// class respond to a particular selector." Walks the class chain and
/// reports YES if any class in that chain implements `sel`.
/// <https://developer.apple.com/documentation/objectivec/1418555-class_respondstoselector>
///
/// Per the documentation `class_respondsToSelector(Nil, …)` returns NO and
/// `class_respondsToSelector(cls, NULL)` also returns NO. Mirroring the
/// real runtime here avoids the previous return-0 stub silently breaking
/// guests that use this entry point to gate optional behaviour
/// (e.g. `class_respondsToSelector([NSString class], @selector(...))` for
/// runtime-availability checks in older SDKs).
pub fn class_respondsToSelector(env: &mut crate::Environment, cls: Class, sel: SEL) -> bool {
    if cls.is_null() || sel.is_null() {
        return false;
    }

    let mut curr = cls;
    while !curr.is_null() {
        if let Some(host_obj) = env.objc.get_host_object(curr) {
            if let Some(class_obj) = host_obj.as_any().downcast_ref::<ClassHostObject>() {
                if class_obj.methods.contains_key(&sel) {
                    return true;
                }
            }
        }
        let next = env.objc.get_superclass(curr);
        if next == curr {
            break;
        }
        curr = next;
    }
    false
}

/// `IMP method_getImplementation(Method m)`
///
/// Per Apple's [Objective-C Runtime Reference](https://developer.apple.com/documentation/objectivec/1418551-method_getimplementation?language=objc):
///
/// > Returns the implementation of a method.
///
/// `m` is one of our opaque `Method` handles (see [method_handle_for]); we
/// decode it to a (class, selector) pair and return the guest function
/// pointer of the installed implementation.
pub fn method_getImplementation(env: &mut crate::Environment, m: ConstVoidPtr) -> ConstVoidPtr {
    let Some((cls, sel)) = method_handle_decode(env, m) else {
        return ConstVoidPtr::null();
    };
    match imp_at(env, cls, sel) {
        Some(imp) => imp_to_guest_ptr(env, cls, sel, imp),
        None => ConstVoidPtr::null(),
    }
}

/// `IMP method_setImplementation(Method m, IMP imp)`
///
/// Per Apple's [Objective-C Runtime Reference](https://developer.apple.com/documentation/objectivec/1418707-method_setimplementation?language=objc):
///
/// > Sets the implementation of a method. Returns the previous
/// > implementation of the method.
///
/// This is one half of the classic swizzling idiom (the other being
/// `method_exchangeImplementations`). Decoding the `Method` handle lets us
/// mutate the real method table so the change is observed by subsequent
/// dispatch — exactly what patterns like cocos2d's `SynthesizeSingleton`
/// depend on.
pub fn method_setImplementation(
    env: &mut crate::Environment,
    m: ConstVoidPtr,
    imp: ConstVoidPtr,
) -> ConstVoidPtr {
    let Some((cls, sel)) = method_handle_decode(env, m) else {
        return ConstVoidPtr::null();
    };
    let old = imp_at(env, cls, sel);
    if let Some(new_imp) = guest_ptr_to_imp(env, imp) {
        set_imp_at(env, cls, sel, new_imp);
    }
    match old {
        Some(old_imp) => imp_to_guest_ptr(env, cls, sel, old_imp),
        None => ConstVoidPtr::null(),
    }
}

/// `const char *method_getTypeEncoding(Method m)`
///
/// Per Apple's [Objective-C Runtime Reference](https://developer.apple.com/documentation/objectivec/1418488-method_gettypeencoding?language=objc):
///
/// > Returns a string describing a method's parameter and return types.
///
/// We return the guest pointer to the method's stored type-encoding string
/// (as parsed from the binary or supplied via `class_addMethod`). For host
/// methods, it's derived from the Rust signature the first time.
pub fn method_getTypeEncoding(env: &mut crate::Environment, m: ConstVoidPtr) -> ConstVoidPtr {
    let Some((cls, sel)) = method_handle_decode(env, m) else {
        return ConstVoidPtr::null();
    };
    let Some(host) = env
        .objc
        .get_host_object(cls)
        .and_then(|h| h.as_any().downcast_ref::<ClassHostObject>())
    else {
        return ConstVoidPtr::null();
    };
    if let Some(types) = host.guest_method_signatures.get(&sel) {
        return types.cast();
    }
    let Some(IMP::Host(imp)) = host.methods.get(&sel) else {
        return ConstVoidPtr::null();
    };
    let types = imp.type_encoding();
    let types = env.mem.alloc_and_write_cstr(types.as_bytes()).cast_const();
    env.objc
        .borrow_mut::<ClassHostObject>(cls)
        .guest_method_signatures
        .insert(sel, types);
    types.cast()
}

/// The method's type-encoding string as host bytes, if one is recorded.
fn method_type_encoding_bytes(env: &mut crate::Environment, m: ConstVoidPtr) -> Option<Vec<u8>> {
    let types = method_getTypeEncoding(env, m);
    if types.is_null() {
        return None;
    }
    Some(env.mem.cstr_at(types.cast()).to_vec())
}

/// Copy `bytes` into a fresh `malloc`-compatible, NUL-terminated guest
/// string, as the `method_copy*Type` functions must return.
fn copy_type_string_to_guest(env: &mut crate::Environment, bytes: &[u8]) -> ConstVoidPtr {
    env.mem.alloc_and_write_cstr(bytes).cast_const().cast()
}

/// `strncpy`-style copy of `bytes` into the guest buffer `dst`, as
/// `method_getReturnType` / `method_getArgumentType` specify: the remainder
/// of the buffer is zero-filled and the result is not NUL-terminated if
/// `bytes` doesn't fit.
fn strncpy_type_string_to_guest(
    env: &mut crate::Environment,
    bytes: &[u8],
    dst: MutVoidPtr,
    dst_len: GuestUSize,
) {
    if dst.is_null() || dst_len == 0 {
        return;
    }
    let buf = env.mem.bytes_at_mut(dst.cast(), dst_len);
    let n = bytes.len().min(buf.len());
    buf[..n].copy_from_slice(&bytes[..n]);
    buf[n..].fill(0);
}

/// `unsigned int method_getNumberOfArguments(Method m)`
///
/// Per Apple's [Objective-C Runtime Reference](https://developer.apple.com/documentation/objectivec/1418968-method_getnumberofarguments?language=objc):
///
/// > Returns the number of arguments accepted by a method.
///
/// The count includes the implicit `self` and `_cmd` arguments, and is
/// derived from the method's type encoding exactly like objc4's
/// `encoding_getNumberOfArguments`. Methods implemented by the host have no
/// recorded encoding; for those the count follows from the selector (one
/// argument per `:`, plus `self` and `_cmd`), which is the same rule
/// `-[NSObject methodSignatureForSelector:]` uses here.
pub fn method_getNumberOfArguments(env: &mut crate::Environment, m: ConstVoidPtr) -> u32 {
    let Some((_cls, sel)) = method_handle_decode(env, m) else {
        return 0;
    };
    if let Some(types) = method_type_encoding_bytes(env, m) {
        return super::type_encoding::method_argument_count(&types) as u32;
    }
    let colons = sel.as_str(&env.mem).bytes().filter(|&b| b == b':').count();
    (colons + 2) as u32
}

/// `char *method_copyReturnType(Method m)`
///
/// Per Apple's [Objective-C Runtime Reference](https://developer.apple.com/documentation/objectivec/1418783-method_copyreturntype?language=objc):
///
/// > Returns a string describing a method's return type. You must free the
/// > string with `free()`.
pub fn method_copyReturnType(env: &mut crate::Environment, m: ConstVoidPtr) -> ConstVoidPtr {
    if method_handle_decode(env, m).is_none() {
        return ConstVoidPtr::null();
    }
    let ret = method_type_encoding_bytes(env, m)
        .and_then(|types| super::type_encoding::method_return_type(&types).map(<[u8]>::to_vec));
    match ret {
        Some(ret) => copy_type_string_to_guest(env, &ret),
        None => ConstVoidPtr::null(),
    }
}

/// `char *method_copyArgumentType(Method m, unsigned int index)`
///
/// Per Apple's [Objective-C Runtime Reference](https://developer.apple.com/documentation/objectivec/1418642-method_copyargumenttype?language=objc):
///
/// > Returns a string describing a single parameter type of a method, or
/// > `NULL` if method has no parameter at the specified index. You must free
/// > the string with `free()`.
pub fn method_copyArgumentType(
    env: &mut crate::Environment,
    m: ConstVoidPtr,
    index: u32,
) -> ConstVoidPtr {
    if method_handle_decode(env, m).is_none() {
        return ConstVoidPtr::null();
    }
    let arg = method_type_encoding_bytes(env, m).and_then(|types| {
        super::type_encoding::method_argument_type(&types, index as usize).map(<[u8]>::to_vec)
    });
    match arg {
        Some(arg) => copy_type_string_to_guest(env, &arg),
        None => ConstVoidPtr::null(),
    }
}

/// `void method_getReturnType(Method m, char *dst, size_t dst_len)`
///
/// Per Apple's [Objective-C Runtime Reference](https://developer.apple.com/documentation/objectivec/1418617-method_getreturntype?language=objc):
///
/// > The method's return type string is copied to `dst`. `dst` is filled as
/// > if `strncpy(dst, parameter_type, dst_len)` were called.
pub fn method_getReturnType(
    env: &mut crate::Environment,
    m: ConstVoidPtr,
    dst: MutVoidPtr,
    dst_len: GuestUSize,
) {
    let ret = if method_handle_decode(env, m).is_some() {
        method_type_encoding_bytes(env, m)
            .and_then(|types| super::type_encoding::method_return_type(&types).map(<[u8]>::to_vec))
    } else {
        None
    };
    strncpy_type_string_to_guest(env, ret.as_deref().unwrap_or(&[]), dst, dst_len);
}

/// `void method_getArgumentType(Method m, unsigned int index, char *dst,
///                              size_t dst_len)`
///
/// Per Apple's [Objective-C Runtime Reference](https://developer.apple.com/documentation/objectivec/1418989-method_getargumenttype?language=objc):
///
/// > The parameter type string is copied to `dst`. `dst` is filled as if
/// > `strncpy(dst, parameter_type, dst_len)` were called. If the method
/// > contains no parameter with that index, `dst` is filled as if
/// > `strncpy(dst, "", dst_len)` were called.
pub fn method_getArgumentType(
    env: &mut crate::Environment,
    m: ConstVoidPtr,
    index: u32,
    dst: MutVoidPtr,
    dst_len: GuestUSize,
) {
    let arg = if method_handle_decode(env, m).is_some() {
        method_type_encoding_bytes(env, m).and_then(|types| {
            super::type_encoding::method_argument_type(&types, index as usize).map(<[u8]>::to_vec)
        })
    } else {
        None
    };
    strncpy_type_string_to_guest(env, arg.as_deref().unwrap_or(&[]), dst, dst_len);
}

/// `SEL method_getName(Method m)`
///
/// Per Apple's [Objective-C Runtime Reference](https://developer.apple.com/documentation/objectivec/1418758-method_getname?language=objc):
///
/// > Returns the name of a method (the selector it is registered under).
pub fn method_getName(env: &mut crate::Environment, m: ConstVoidPtr) -> SEL {
    match method_handle_decode(env, m) {
        Some((_cls, sel)) => sel,
        None => SEL::null(),
    }
}

/// `BOOL class_isMetaClass(Class cls)`
///
/// Per Apple's [Objective-C Runtime Reference](https://developer.apple.com/documentation/objectivec/1418629-class_ismetaclass):
/// returns `YES` if `cls` is a metaclass, `NO` otherwise (including when
/// `cls` is `Nil` or not a class at all).
///
/// Chrome's networking layer calls this during Objective-C runtime
/// introspection.
pub fn class_isMetaClass(env: &mut crate::Environment, cls: Class) -> bool {
    if cls.is_null() {
        return false;
    }
    if let Some(host_obj) = env.objc.get_host_object(cls) {
        if let Some(class_obj) = host_obj.as_any().downcast_ref::<ClassHostObject>() {
            return class_obj.is_metaclass;
        }
        if let Some(unimpl) = host_obj.as_any().downcast_ref::<UnimplementedClass>() {
            return unimpl.is_metaclass;
        }
        if let Some(fake) = host_obj.as_any().downcast_ref::<FakeClass>() {
            return fake.is_metaclass;
        }
    }
    // Guest-defined class: read the class struct from guest memory and check
    // the CLS_META flag in its class_rw_t data (flags bit 0x2, matching the
    // legacy Objective-C runtime this project targets).
    let class_t_size = std::mem::size_of::<class_t>() as GuestUSize;
    if env
        .mem
        .get_bytes_fallible(cls.cast_const().cast(), class_t_size)
        .is_none()
    {
        return false;
    }
    let class_struct: class_t = env.mem.read(cls.cast());
    if class_struct.data().is_null() {
        return false;
    }
    let rw_size = std::mem::size_of::<class_rw_t>() as GuestUSize;
    if env
        .mem
        .get_bytes_fallible(class_struct.data().cast(), rw_size)
        .is_none()
    {
        return false;
    }
    let rw: class_rw_t = env.mem.read(class_struct.data());
    (rw._flags & 0x2) != 0
}

/// Look up the metaclass by the class's name.
/// https://github.com/apple-oss-distributions/objc4/blob/objc4-779.1/runtime/objc-runtime.mm
pub fn objc_getMetaClass(env: &mut crate::Environment, name: ConstPtr<u8>) -> Class {
    let class = objc_getClass(env, name);
    ObjC::read_isa(class, &env.mem)
}

/// `IMP class_replaceMethod(Class cls, SEL name, IMP imp, const char *types)`
///
/// Per Apple's [Objective-C Runtime Reference](https://developer.apple.com/documentation/objectivec/1418677-class_replacemethod?language=objc):
///
/// > Replaces the implementation of a method for a given class.
/// >
/// > - If the method identified by `name` does not yet exist, it is added as
/// >   if `class_addMethod` were called (and the return value is `NULL`).
/// > - If the method identified by `name` does exist, its `IMP` is replaced
/// >   as if `method_setImplementation` were called (and the previous `IMP`
/// >   is returned).
pub fn class_replaceMethod(
    env: &mut crate::Environment,
    cls: Class,
    name: SEL,
    imp: ConstVoidPtr,
    types: ConstPtr<u8>,
) -> ConstVoidPtr {
    if cls.is_null() || name.is_null() {
        return ConstVoidPtr::null();
    }

    // Whether `cls` itself already defines `name` (overrides of a superclass
    // do not count, matching `class_addMethod`'s contract).
    let already_defined = imp_at(env, cls, name).is_some();
    let old = imp_at(env, cls, name);

    // A NULL IMP with an existing method removes nothing in Apple's runtime
    // (it is treated as a request to install the forwarding IMP); we simply
    // leave the existing implementation in place and return it.
    if let Some(new_imp) = guest_ptr_to_imp(env, imp) {
        set_imp_at(env, cls, name, new_imp);
        if !types.is_null() {
            let class_obj = env.objc.borrow_mut::<ClassHostObject>(cls);
            class_obj.guest_method_signatures.insert(name, types);
        }
    }

    if already_defined {
        match old {
            Some(old_imp) => imp_to_guest_ptr(env, cls, name, old_imp),
            None => ConstVoidPtr::null(),
        }
    } else {
        ConstVoidPtr::null()
    }
}

/// `BOOL class_addMethod(Class cls, SEL name, IMP imp, const char *types)`
///
/// Per Apple's [Objective-C Runtime Reference](https://developer.apple.com/documentation/objectivec/1418901-class_addmethod?language=objc):
///
/// > Adds a new method to a class with a given name and implementation.
/// >
/// > Returns `YES` if the method was added successfully, otherwise `NO`
/// > (for example, the class already contains a method implementation
/// > with that name).
/// >
/// > `class_addMethod` will add an override of a superclass's
/// > implementation, but will not replace an existing implementation in
/// > this class. To change an existing implementation, use
/// > `method_setImplementation`.
///
/// We model `IMP` as a guest function pointer (the `Method` type returned
/// by `class_getInstanceMethod` is touchHLE-specific and is not the same
/// representation as `IMP`). The `types` string is captured into
/// `guest_method_signatures` so that subsequent dispatch through
/// `methodSignatureForSelector:` can honour it.
pub fn class_addMethod(
    env: &mut crate::Environment,
    cls: Class,
    name: SEL,
    imp: ConstVoidPtr,
    types: ConstPtr<u8>,
) -> bool {
    if cls.is_null() || name.is_null() {
        return false;
    }
    // Refuse to install a NULL IMP — calling it would crash the guest as
    // soon as the selector is dispatched, and Apple's runtime treats it as
    // a programmer error (the docs require `imp` to be a function pointer
    // of type `IMP`).
    if imp.is_null() {
        log!(
            "Warning: class_addMethod({:?}, {:?}, NULL imp, ...) — refusing to install NULL IMP",
            cls,
            name.as_str(&env.mem)
        );
        return false;
    }

    // Determine whether the receiver class already has an implementation
    // for this selector. Apple's contract is that `class_addMethod` only
    // succeeds when the method is NOT already defined on the receiver
    // (overrides of superclasses ARE allowed, hence we don't walk up the
    // chain here).
    let already_defined = if let Some(host_obj) = env.objc.get_host_object(cls) {
        host_obj
            .as_any()
            .downcast_ref::<ClassHostObject>()
            .is_some_and(|c| c.methods.contains_key(&name))
    } else {
        false
    };
    if already_defined {
        log_dbg!(
            "class_addMethod({:?}, {:?}, ...) — method already defined on receiver, returning NO",
            cls,
            name.as_str(&env.mem)
        );
        return false;
    }

    // Resolve host IMP tokens as well as native guest implementations.
    // Swizzling commonly adds inherited methods to the receiver first.
    let Some(new_imp) = guest_ptr_to_imp(env, imp) else {
        return false;
    };

    // Install the new method. `borrow_mut::<ClassHostObject>` walks any
    // host-object inheritance chain so this works for both classes and
    // metaclasses (whose host objects are both `ClassHostObject`).
    {
        let class_obj = env.objc.borrow_mut::<ClassHostObject>(cls);
        class_obj.methods.insert(name, new_imp);
        if !types.is_null() {
            class_obj.guest_method_signatures.insert(name, types);
        }
    }
    log_dbg!(
        "class_addMethod({:?}, {:?}, imp={:?}) — installed",
        cls,
        name.as_str(&env.mem),
        imp
    );
    true
}

/// `Method class_getClassMethod(Class cls, SEL name)`
///
/// Per Apple's [Objective-C Runtime Reference](https://developer.apple.com/documentation/objectivec/1418680-class_getclassmethod?language=objc):
///
/// > Returns a pointer to the data structure describing the class method
/// > identified by the given selector.
/// >
/// > Note: this function searches superclasses for implementations.
///
/// In touchHLE's simplified runtime the returned "Method" value is the
/// class pointer itself (matching what `class_getInstanceMethod` returns).
/// Class methods live on the metaclass, so we resolve the metaclass first
/// and then walk its chain looking for the selector.
pub fn class_getClassMethod(env: &mut crate::Environment, cls: Class, name: SEL) -> ConstVoidPtr {
    if cls.is_null() || name.is_null() {
        return ConstVoidPtr::null();
    }
    // The metaclass holds the class-method table. `ObjC::read_isa` of a
    // class returns its metaclass.
    let mut curr = crate::objc::ObjC::read_isa(cls, &env.mem);
    let mut defining = nil;
    while !curr.is_null() {
        if let Some(host_obj) = env.objc.get_host_object(curr) {
            if let Some(class_obj) = host_obj.as_any().downcast_ref::<ClassHostObject>() {
                if class_obj.methods.contains_key(&name) {
                    defining = curr;
                    break;
                }
            }
        }
        let next = env.objc.get_superclass(curr);
        if next == curr {
            break;
        }
        curr = next;
    }
    if defining.is_null() {
        return ConstVoidPtr::null();
    }
    // Like `class_getInstanceMethod`, hand out the opaque `Method` handle
    // for the (defining metaclass, selector) pair — NOT the class pointer.
    // Guests feed the result to `method_getImplementation` /
    // `method_setImplementation` (the classic swizzling idiom, e.g.
    // ObjectAL's `SynthesizeSingleton` macro replacing `+sharedInstance`);
    // a raw class pointer fails to decode as a `Method` handle, so the
    // swizzle silently no-ops and the guest's "method did not get
    // swizzled" assertions fire forever.
    method_handle_for(env, defining, name)
}

pub fn objc_retain(env: &mut crate::Environment, obj: id) -> id {
    if !obj.is_null() {
        crate::objc::retain(env, obj);
    }
    obj
}

pub fn objc_release(env: &mut crate::Environment, obj: id) -> id {
    if !obj.is_null() {
        crate::objc::release(env, obj);
    }
    obj
}

/// `void _objc_deallocOnMainThreadHelper(void *context)` — used by libobjc
/// in conjunction with `dispatch_async_f(dispatch_get_main_queue(), …)` to
/// release a `-finalize`/`-dealloc`-ing object back on the main thread when
/// the runtime detects the object is being released on a background thread.
/// The context argument is the `id` to release. See
/// `objc4-866.9/runtime/NSObject.mm` (`_objc_deallocOnMainThreadHelper`).
///
/// Forwarding to `objc_release` is correct because touchHLE serialises the
/// guest's execution on a single host thread; "release on the main thread"
/// reduces to "release now".
#[allow(non_snake_case)]
pub fn __objc_deallocOnMainThreadHelper(env: &mut crate::Environment, context: MutVoidPtr) {
    let obj: id = Ptr::from_bits(context.to_bits());
    if !obj.is_null() {
        crate::objc::release(env, obj);
    }
}

/// `void objc_storeStrong(id *location, id obj)` — ARC's strong-store
/// runtime helper. The clang ARC specification
/// (<https://clang.llvm.org/docs/AutomaticReferenceCounting.html#runtime-support>)
/// describes the canonical implementation as:
///
/// ```text
/// id prev = *location;
/// if (prev == obj) return;
/// objc_retain(obj);
/// *location = obj;
/// objc_release(prev);
/// ```
///
/// This is what the Apple objc runtime ships as `objc_storeStrong`. We
/// implement it line-by-line so the reference counts of both the old
/// and new objects stay consistent with how a non-ARC manual
/// retain/release would have managed them.
pub fn objc_storeStrong(env: &mut crate::Environment, location: crate::mem::MutPtr<id>, obj: id) {
    static TRACE_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    if location.is_null() {
        return;
    }
    let prev = env.mem.read(location);
    if crate::env_flag_cached!("TOUCHHLE_TRACE_IVARS")
        && TRACE_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 256
    {
        log!(
            "ARC-STORE location={:?} prev={:?} new={:?}",
            location,
            prev,
            obj
        );
    }
    if prev == obj {
        return;
    }
    if !obj.is_null() {
        crate::objc::retain(env, obj);
    }
    env.mem.write(location, obj);
    if !prev.is_null() {
        crate::objc::release(env, prev);
    }
}

/// `IMP class_getMethodImplementation(Class cls, SEL name)` — Objective-C
/// runtime helper. Per Apple's reference
/// (<https://developer.apple.com/documentation/objectivec/1418811-class_getmethodimplementation>):
///
/// > Returns the function pointer that would be called if a particular
/// > message were sent to an instance of a class. The function returned
/// > might be a function internal to the runtime instead of an actual
/// > method implementation. For example, if instances of `cls` do not
/// > respond to `name`, the function returned will be part of the
/// > runtime's message forwarding machinery.
///
/// touchHLE doesn't model `_objc_msgForward`; if the selector isn't
/// implemented we return a NULL pointer, which the caller is expected
/// to compare against and skip the dispatch (Apple binaries doing
/// `IMP imp = class_getMethodImplementation(cls, sel); if (imp) imp(…)`
/// behave correctly with this).
pub fn class_getMethodImplementation(
    env: &mut crate::Environment,
    cls: Class,
    name: crate::objc::SEL,
) -> ConstVoidPtr {
    if cls.is_null() || name.is_null() {
        return ConstVoidPtr::null();
    }
    // Unlike `method_getImplementation` (which takes an opaque `Method`),
    // this call resolves the selector through the inheritance chain.
    // Apple's lookup uses LOOKUP_INITIALIZE, including when querying a
    // metaclass. Initialization can replace the method before lookup.
    // https://github.com/apple-oss-distributions/objc4/blob/objc4-779.1/runtime/objc-class.mm
    let class_to_initialize = env.objc.get_host_object(cls).and_then(|object| {
        let class = object.as_any().downcast_ref::<ClassHostObject>()?;
        if class.is_metaclass {
            env.objc.get_class(&class.name, false, &env.mem)
        } else {
            Some(cls)
        }
    });
    if let Some(class) = class_to_initialize {
        super::messages::ensure_class_initialized(env, class);
    }
    let defining = find_defining_class(env, cls, name);
    if defining.is_null() {
        return ConstVoidPtr::null();
    }
    match imp_at(env, defining, name) {
        Some(imp) => imp_to_guest_ptr(env, defining, name, imp),
        None => ConstVoidPtr::null(),
    }
}

/// `IMP class_getMethodImplementation_stret(Class cls, SEL name)` — same
/// as above, using struct-return forwarding if the method is missing.
/// For an implemented method, both variants return its actual IMP, whose
/// calling convention already includes any hidden result pointer.
/// https://github.com/apple-oss-distributions/objc4/blob/objc4-779.1/runtime/objc-class.mm
pub fn class_getMethodImplementation_stret(
    env: &mut crate::Environment,
    cls: Class,
    name: crate::objc::SEL,
) -> ConstVoidPtr {
    class_getMethodImplementation(env, cls, name)
}

pub fn objc_retainAutorelease(env: &mut crate::Environment, obj: id) -> id {
    if !obj.is_null() {
        crate::objc::retain(env, obj);
        crate::objc::autorelease(env, obj);
    }
    obj
}

/// `id objc_alloc(Class cls)` — ARC/libobjc fast-path allocator. Apple's
/// objc4 runtime (`NSObject.mm`, `objc_alloc`) implements this as
/// `callAlloc(cls, /*checkNil=*/true, /*allocWithZone=*/false)`, which for a
/// class that does not override `+allocWithZone:` is exactly equivalent to
/// `[cls alloc]`. Forwarding the `alloc` selector reproduces that behaviour
/// precisely, including honouring any class that provides its own `+alloc`.
/// Compilers emit calls to this helper instead of an `objc_msgSend(cls,
/// @selector(alloc))` to save a selector lookup, so it must really allocate
/// — a return-0 stub leaves the guest with a nil object and crashes later.
pub fn objc_alloc(env: &mut crate::Environment, cls: Class) -> id {
    if cls.is_null() {
        return nil;
    }
    crate::objc::msg![env; cls alloc]
}

/// `id objc_autorelease(id obj)` — ARC/libobjc fast-path autorelease. objc4
/// implements it as `obj ? obj->autorelease() : nil`: the object is added to
/// the current autorelease pool and returned unchanged. touchHLE's
/// `autorelease` helper does exactly this (with a nil fast path), so we
/// forward to it. This is the real implementation, not a stub: returning 0
/// here would hand the guest a nil where it expects its object back.
pub fn objc_autorelease(env: &mut crate::Environment, obj: id) -> id {
    crate::objc::autorelease(env, obj)
}

/// `id objc_retainBlock(id block)` — ARC runtime helper for retaining a
/// block. Apple's objc4 runtime (`NSObject.mm`) implements this as a thin
/// wrapper around the Blocks runtime:
///
/// ```text
/// id objc_retainBlock(id x) { return (id)_Block_copy(x); }
/// ```
///
/// ARC emits this whenever a block is stored, so a stack block has to be
/// promoted to the heap here like in `_Block_copy` (see `src/libc/blocks.rs`).
/// Returning the stack block itself left a dangling pointer once its frame
/// was gone: Bolts' `BFExecutor` (Charlie, the Steak) then jumped to whatever
/// the reused stack held in place of the invoke function.
pub fn objc_retainBlock(env: &mut crate::Environment, block: id) -> id {
    let copy = crate::libc::blocks::_Block_copy(env, block.cast().cast_const());
    copy.cast_mut().cast()
}

/// `IMP imp_implementationWithBlock(id block)` — returns an IMP that invokes
/// `block` when called. Per the Objective-C runtime documentation the block
/// is copied by the runtime (callers routinely pass stack blocks, e.g.
/// Crittercism's NSURLConnection hooks), and its signature is
/// `^(id self, method_args...)`: there is no `_cmd` argument. Like Apple's
/// `objc-blocktramps-arm.s`, the returned IMP therefore just overwrites
/// `_cmd` with `self` and `self` with the block, then tail-calls the
/// block's invoke function, leaving all other arguments (and callee-saved
/// registers) untouched:
///
/// ```text
/// mov r1, r0            ; _cmd = self
/// ldr r0, [pc, #0]      ; self = block literal
/// ldr pc, [r0, #12]     ; tail-call block->invoke (interworking)
/// <block literal>       ; literal pool
/// ```
///
/// Blocks flagged `BLOCK_USE_STRET` get the same sequence shifted by one
/// register, as their first argument is the struct-return pointer.
pub fn imp_implementationWithBlock(
    env: &mut crate::Environment,
    block: id,
) -> crate::mem::ConstVoidPtr {
    const BLOCK_USE_STRET: u32 = 1 << 29;

    if block.to_bits() == 0 {
        // `imp_implementationWithBlock(NULL)` is documented to crash the
        // process; returning NULL is the closest non-fatal behaviour.
        return crate::mem::ConstVoidPtr::from_bits(0);
    }
    let block = crate::libc::blocks::_Block_copy(env, block.cast().cast_const());
    let flags: u32 = env.mem.read(block.cast::<u32>() + 1);
    let tramp: crate::mem::MutPtr<u32> = env.mem.alloc(16).cast();
    if flags & BLOCK_USE_STRET != 0 {
        env.mem.write(tramp + 0, 0xe1a0_2001); // mov r2, r1
        env.mem.write(tramp + 1, 0xe59f_1000); // ldr r1, [pc, #0]
        env.mem.write(tramp + 2, 0xe591_f00c); // ldr pc, [r1, #12]
    } else {
        env.mem.write(tramp + 0, 0xe1a0_1000); // mov r1, r0
        env.mem.write(tramp + 1, 0xe59f_0000); // ldr r0, [pc, #0]
        env.mem.write(tramp + 2, 0xe590_f00c); // ldr pc, [r0, #12]
    }
    env.mem.write(tramp + 3, block.to_bits()); // literal: block literal
    env.objc.block_imps.insert(tramp.to_bits(), block);
    tramp.cast().cast_const()
}

/// Return the block owned by an IMP, or nil for a non-block IMP.
/// https://developer.apple.com/documentation/objectivec/imp_getblock(_:)
pub fn imp_getBlock(env: &mut crate::Environment, implementation: crate::mem::ConstVoidPtr) -> id {
    env.objc
        .block_imps
        .get(&implementation.to_bits())
        .copied()
        .unwrap_or(crate::mem::ConstVoidPtr::null())
        .cast_mut()
        .cast()
}

/// Removing a block IMP releases the runtime's copy and its executable thunk.
/// https://developer.apple.com/documentation/objectivec/imp_removeblock(_:)
pub fn imp_removeBlock(
    env: &mut crate::Environment,
    implementation: crate::mem::ConstVoidPtr,
) -> bool {
    let Some(block) = env.objc.block_imps.remove(&implementation.to_bits()) else {
        return false;
    };
    crate::libc::blocks::_Block_release(env, block);
    env.cpu.invalidate_cache_range(implementation.to_bits(), 16);
    env.mem.free(implementation.cast_mut());
    true
}

/// `id objc_unsafeClaimAutoreleasedReturnValue(id obj)` — ARC runtime
/// optimisation counterpart to `objc_retainAutoreleasedReturnValue`. Apple's
/// objc4 runtime uses it when a returned object is consumed by code that does
/// *not* want an owning reference (e.g. the result is immediately passed on,
/// or stored `__unsafe_unretained`): it accepts the autoreleased value and
/// claims it without adding a retain, balancing the optimised return sequence.
/// In touchHLE's serialised execution model there is no retain/autorelease
/// elision to undo, so the correct behaviour is to return the object
/// unchanged (and nil-safe). See `objc4` `NSObject.mm`,
/// `objc_unsafeClaimAutoreleasedReturnValue`.
pub fn objc_unsafeClaimAutoreleasedReturnValue(env: &mut crate::Environment, obj: id) -> id {
    let _ = env;
    obj
}

// === Additional ObjC runtime helpers used by iOS 5/6 Cocoa classes ===
//
// These are part of the public Objective-C runtime header
// (`<objc/runtime.h>`) but were not historically used by the iPhone OS
// 2.x/3.x apps that touchHLE originally targeted. iOS 6+ binaries
// reference them through Mach-O imports (often defensively, e.g. for
// dynamic class registration, KVO swizzling, or analytics SDKs probing
// for runtime features). Without host implementations the linker leaves
// the slots NULL and any first-call indirect branch crashes the
// emulator.

/// `const char *class_getName(Class cls)` — returns the C-string class
/// name. We allocate the cstring in guest memory the first time a name
/// is requested per class and cache the pointer in the side-table so
/// repeated calls return the same address (matching real ObjC's
/// guarantee that the returned pointer is stable for the lifetime of
/// the class).
pub fn class_getName(env: &mut crate::Environment, cls: Class) -> ConstPtr<u8> {
    let name = if cls.is_null() {
        "nil".to_owned()
    } else {
        env.objc.get_class_name(cls).to_owned()
    };
    // The app doesn't own the string, so it must stay the same one.
    if let Some(&string) = env.objc.class_name_strings.get(&name) {
        return string;
    }
    let string = env.mem.alloc_and_write_cstr(name.as_bytes()).cast_const();
    env.objc.class_name_strings.insert(name, string);
    string
}

/// `Class objc_lookUpClass(const char *name)` — like `objc_getClass`
/// but does *not* invoke the class handler if the class is missing
/// (returns nil instead of trying to load it). For our HLE runtime
/// the behaviour is identical to `objc_getClass`.
pub fn objc_lookUpClass(env: &mut crate::Environment, name: ConstPtr<u8>) -> Class {
    lookup_class(env, name)
}

/// `Class objc_getRequiredClass(const char *name)` — same as
/// `objc_getClass` but documented to abort on miss. Our runtime is
/// best-effort, so we just degrade to the lenient lookup; if the
/// class is genuinely missing, returning nil keeps the guest alive
/// instead of taking the host down.
pub fn objc_getRequiredClass(env: &mut crate::Environment, name: ConstPtr<u8>) -> Class {
    let class = objc_getClass(env, name);
    if class == nil {
        if let Ok(s) = env.mem.cstr_at_utf8(name) {
            log!(
                "Warning: objc_getRequiredClass({:?}): class not found; \
                 returning nil (the real runtime would abort).",
                s
            );
        }
    }
    class
}

/// Create an unpublished class/metaclass pair with the given superclass.
/// Apple's objc4-532.2 creates real pairs before registering their names.
/// https://github.com/apple-oss-distributions/objc4/blob/objc4-532.2/runtime/objc-runtime-new.mm
pub fn objc_allocateClassPair(
    env: &mut crate::Environment,
    superclass: Class,
    name: ConstPtr<u8>,
    extra_bytes: GuestUSize,
) -> Class {
    if name.is_null() {
        return nil;
    }
    let Ok(name) = env.mem.cstr_at_utf8(name) else {
        return nil;
    };
    let name = name.to_owned();
    if env.objc.get_class(&name, false, &env.mem).is_some() || ObjC::find_template(&name).is_some()
    {
        return nil;
    }
    let (instance_start, instance_size, meta_superclass, meta_isa, meta_size) = if superclass == nil
    {
        (
            0,
            guest_size_of::<objc_object>(),
            nil,
            nil,
            guest_size_of::<class_t>(),
        )
    } else {
        let Some(parent) = env
            .objc
            .get_host_object(superclass)
            .and_then(|object| object.as_any().downcast_ref::<ClassHostObject>())
        else {
            return nil;
        };
        if parent.is_constructing || parent.is_metaclass {
            return nil;
        }
        let size = parent.instance_size;
        let parent_meta = ObjC::read_isa(superclass, &env.mem);
        let meta_size = env
            .objc
            .class_instance_size(parent_meta)
            .max(guest_size_of::<class_t>());
        (
            size,
            size,
            parent_meta,
            ObjC::read_isa(parent_meta, &env.mem),
            meta_size,
        )
    };
    let Some(class_size) = meta_size.checked_add(extra_bytes) else {
        return nil;
    };
    let Some(metaclass_size) = guest_size_of::<class_t>().checked_add(extra_bytes) else {
        return nil;
    };
    let class: Class = env.mem.calloc(class_size).cast();
    if class == nil {
        return nil;
    }
    let metaclass: Class = env.mem.calloc(metaclass_size).cast();
    if metaclass == nil {
        env.mem.free(class.cast());
        return nil;
    }
    env.mem.write(class, objc_object { isa: metaclass });
    env.mem.write(class.cast::<Class>() + 1, superclass);
    env.mem.write(
        metaclass,
        objc_object {
            isa: if superclass == nil {
                metaclass
            } else {
                meta_isa
            },
        },
    );
    let meta_superclass = if superclass == nil {
        class
    } else {
        meta_superclass
    };
    env.mem
        .write(metaclass.cast::<Class>() + 1, meta_superclass);
    env.objc.register_static_object(
        class,
        Box::new(ClassHostObject {
            name: name.clone(),
            superclass,
            instance_start,
            instance_size,
            is_from_bin: true,
            is_constructing: true,
            is_dynamic: true,
            ..Default::default()
        }),
    );
    env.objc.register_static_object(
        metaclass,
        Box::new(ClassHostObject {
            name,
            is_metaclass: true,
            superclass: meta_superclass,
            instance_start: meta_size,
            instance_size: meta_size,
            is_from_bin: true,
            is_constructing: true,
            is_dynamic: true,
            ..Default::default()
        }),
    );
    class
}

/// Add an ivar only while a non-metaclass is under construction.
/// Alignment is log2(bytes); offsets follow the superclass's unaligned size.
/// https://developer.apple.com/documentation/objectivec/class_addivar(_:_:_:_:_:)
/// https://github.com/apple-oss-distributions/objc4/blob/objc4-532.2/runtime/objc-runtime-new.mm
pub fn class_addIvar(
    env: &mut crate::Environment,
    class: Class,
    name: ConstPtr<u8>,
    size: GuestUSize,
    alignment: u8,
    types: ConstPtr<u8>,
) -> bool {
    let Some(host) = env
        .objc
        .get_host_object(class)
        .and_then(|object| object.as_any().downcast_ref::<ClassHostObject>())
    else {
        return false;
    };
    if host.is_metaclass || !host.is_constructing {
        return false;
    }
    let current_size = host.instance_size;
    let name = if name.is_null() {
        String::new()
    } else {
        let Ok(name) = env.mem.cstr_at_utf8(name) else {
            return false;
        };
        name.to_owned()
    };
    if !name.is_empty() && env.objc.class_lookup_ivar(class, &name).is_some() {
        return false;
    }
    let Some(alignment_bytes) = 1u32.checked_shl(alignment.into()) else {
        return false;
    };
    let mask = alignment_bytes - 1;
    let Some(offset) = current_size.checked_add(mask).map(|size| size & !mask) else {
        return false;
    };
    let Some(instance_size) = offset.checked_add(size) else {
        return false;
    };
    let types = if types.is_null() {
        Vec::new()
    } else {
        env.mem.cstr_at(types).to_vec()
    };
    let name_ptr = if name.is_empty() {
        Ptr::null()
    } else {
        env.mem.alloc_and_write_cstr(name.as_bytes())
    };
    let type_ptr = env.mem.alloc_and_write_cstr(&types);
    let offset_ptr = env.mem.alloc_and_write(offset);
    let metadata = env.mem.alloc_and_write(super::properties::ivar_t {
        name: name_ptr.cast_const(),
        type_: type_ptr.cast_const(),
        offset: offset_ptr.cast_const(),
        alignment: alignment.into(),
        size,
    });
    let host = env.objc.borrow_mut::<ClassHostObject>(class);
    host.instance_size = instance_size;
    if !name_ptr.is_null() {
        host.dynamic_allocations.push(name_ptr.cast());
        host.ivars.insert(
            name,
            IvarInfo {
                offset: offset_ptr.cast_const(),
                alignment: alignment.into(),
                metadata: metadata.cast().cast_const(),
            },
        );
    }
    host.dynamic_allocations
        .extend([type_ptr.cast(), offset_ptr.cast(), metadata.cast()]);
    true
}

/// `Class objc_readClassPair(Class cls, const struct objc_image_info *info)` —
/// iOS 8+ Swift-related helper. Apps from iOS 6/7 may import the
/// symbol but rarely actually call it. Return the input class
/// unchanged so any best-effort caller keeps working.
pub fn objc_readClassPair(_env: &mut crate::Environment, cls: Class, _info: ConstVoidPtr) -> Class {
    cls
}

pub fn swift_getInitializedObjCClass(env: &mut crate::Environment, cls: Class) -> Class {
    if cls.is_null() {
        return nil;
    }
    let initialize_sel = env.objc.lookup_selector("initialize").unwrap_or_else(|| {
        env.objc
            .register_host_selector("initialize".to_string(), &mut env.mem)
    });
    if env.objc.object_has_method(&env.mem, cls, initialize_sel) {
        let _: id = crate::objc::msg_send_no_initialize(env, (cls, initialize_sel));
    }
    cls
}

pub fn objc_allocWithZone(
    env: &mut crate::Environment,
    cls: Class,
    zone: crate::mem::MutVoidPtr,
) -> id {
    if cls.is_null() {
        return nil;
    }
    crate::objc::msg![env; cls allocWithZone:zone]
}

/// Publish a dynamically allocated class after its methods and ivars are set.
/// https://developer.apple.com/documentation/objectivec/objc_registerclasspair(_:)
pub fn objc_registerClassPair(env: &mut crate::Environment, class: Class) {
    let Some(host) = env
        .objc
        .get_host_object(class)
        .and_then(|object| object.as_any().downcast_ref::<ClassHostObject>())
    else {
        return;
    };
    if !host.is_dynamic || !host.is_constructing || host.is_metaclass {
        return;
    }
    let name = host.name.clone();
    let metaclass = ObjC::read_isa(class, &env.mem);
    env.objc
        .borrow_mut::<ClassHostObject>(class)
        .is_constructing = false;
    env.objc
        .borrow_mut::<ClassHostObject>(metaclass)
        .is_constructing = false;
    env.objc.classes.insert(name, class);
}

/// Dispose a dynamic class after all its instances and subclasses are gone.
/// https://developer.apple.com/documentation/objectivec/objc_disposeclasspair(_:)
pub fn objc_disposeClassPair(env: &mut crate::Environment, class: Class) {
    let Some(host) = env
        .objc
        .get_host_object(class)
        .and_then(|object| object.as_any().downcast_ref::<ClassHostObject>())
    else {
        return;
    };
    if !host.is_dynamic || host.is_metaclass {
        return;
    }
    let name = host.name.clone();
    let metaclass = ObjC::read_isa(class, &env.mem);
    if env.objc.classes.get(&name) == Some(&class) {
        env.objc.classes.remove(&name);
    }
    for object in [class, metaclass] {
        env.objc.initialized_classes.remove(&object);
        let metadata = std::mem::take(
            &mut env
                .objc
                .borrow_mut::<ClassHostObject>(object)
                .dynamic_allocations,
        );
        for allocation in metadata {
            env.mem.free(allocation);
        }
        let method_handles: Vec<_> = env
            .objc
            .method_handles
            .iter()
            .filter(|((owner, _), _)| *owner == object)
            .map(|(key, pointer)| (*key, *pointer))
            .collect();
        for (key, pointer) in method_handles {
            env.objc.method_handles.remove(&key);
            env.mem.free(pointer);
        }
        env.objc.dealloc_object(object, &mut env.mem);
    }
}

/// `Class class_setSuperclass(Class cls, Class newSuper)` — deprecated
/// since OS X 10.5 but still exported by libobjc and used by older
/// hooking libraries. Returns the previous superclass and rewrites the
/// class's inheritance chain in-place.
/// <https://developer.apple.com/documentation/objectivec/1418687-class_setsuperclass>
pub fn class_setSuperclass(env: &mut crate::Environment, cls: Class, new_super: Class) -> Class {
    if cls.is_null() {
        return nil;
    }
    let old = env.objc.get_superclass(cls);
    env.objc.borrow_mut::<ClassHostObject>(cls).superclass = new_super;
    old
}

/// `Protocol *objc_getProtocol(const char *name)` — the runtime does not
/// maintain a global registry for protocol definitions that are not adopted
/// by a loaded class, so name-based lookup is unavailable.
pub fn objc_getProtocol(_env: &mut crate::Environment, _name: ConstPtr<u8>) -> id {
    nil
}

/// Reads the `name` field from an app's 32-bit `protocol_t` metadata.
fn protocol_get_name(mem: &Mem, protocol: id) -> ConstPtr<u8> {
    if protocol.is_null() {
        return Ptr::null();
    }
    let words: ConstPtr<u32> = Ptr::from_bits(protocol.to_bits());
    Ptr::from_bits(mem.read(words + 1))
}

/// `const char *protocol_getName(Protocol *p)`.
pub fn protocol_getName(env: &mut crate::Environment, protocol: id) -> ConstPtr<u8> {
    protocol_get_name(&env.mem, protocol)
}

/// `BOOL protocol_conformsToProtocol(Protocol *proto, Protocol *other)`
/// per Apple's Objective-C Runtime Reference
/// (<https://developer.apple.com/documentation/objectivec/1418841-protocol_conformstoprotocol>):
///
/// > Returns a Boolean value that indicates whether one protocol
/// > conforms to another.
pub fn protocol_conformsToProtocol(env: &mut crate::Environment, proto: id, other: id) -> bool {
    protocol_conforms_to_protocol(&env.mem, proto, other, 0, &mut Vec::new())
}

fn protocol_conforms_to_protocol(
    mem: &Mem,
    proto: id,
    other: id,
    depth: u32,
    visited: &mut Vec<id>,
) -> bool {
    if proto.is_null() || other.is_null() || depth > 16 {
        return false;
    }
    if proto == other {
        return true;
    }
    if visited.contains(&proto) {
        return false;
    }
    visited.push(proto);
    let words: ConstPtr<u32> = Ptr::from_bits(proto.to_bits());
    let adopted_list: ConstVoidPtr = Ptr::from_bits(mem.read(words + 2));
    let conforms = protocol_list_entries(mem, adopted_list)
        .into_iter()
        .any(|adopted| protocol_conforms_to_protocol(mem, adopted, other, depth + 1, visited));
    visited.pop();
    conforms
}

fn class_conforms_to_protocol(objc: &ObjC, mem: &Mem, cls: Class, protocol: id) -> bool {
    if cls.is_null() || protocol.is_null() {
        return false;
    }
    let mut current = cls;
    let mut visited = Vec::new();
    while !current.is_null() && !visited.contains(&current) {
        visited.push(current);
        let Some(host_object) = objc.get_host_object(current) else {
            return false;
        };
        let Some(class_object) = host_object.as_any().downcast_ref::<ClassHostObject>() else {
            return false;
        };
        let superclass = class_object.superclass;
        let protocols = class_object.protocols.clone();
        if protocols.into_iter().any(|adopted| {
            protocol_conforms_to_protocol(mem, adopted, protocol, 0, &mut Vec::new())
        }) {
            return true;
        }
        current = superclass;
    }
    false
}

/// `BOOL class_conformsToProtocol(Class cls, Protocol *protocol)`.
/// Checks protocols adopted by the class, its categories, and its superclasses.
pub fn class_conformsToProtocol(env: &mut crate::Environment, cls: Class, protocol: id) -> bool {
    class_conforms_to_protocol(&env.objc, &env.mem, cls, protocol)
}

/// `struct objc_method_description`, as returned by
/// [protocol_getMethodDescription].
#[allow(non_camel_case_types)]
#[derive(Debug)]
#[repr(C, packed)]
pub struct objc_method_description {
    name: SEL,
    types: ConstPtr<u8>,
}
unsafe impl crate::mem::SafeRead for objc_method_description {}
crate::abi::impl_GuestRet_for_large_struct!(objc_method_description);

/// `struct objc_method_description protocol_getMethodDescription(Protocol *p,
/// SEL aSel, BOOL isRequiredMethod, BOOL isInstanceMethod)`.
///
/// Protocol pointers the guest has are the `protocol_t` structures in its own
/// binary (touchHLE doesn't fix them up), so this walks their method lists,
/// and those of the protocols they adopt. Returns `{NULL, NULL}` if the
/// method isn't found. Crittercism uses this to find out which
/// `NSURLConnection` delegate methods to hook; the struct is returned via a
/// hidden pointer, so this mustn't be left to a return-0 stub.
pub fn protocol_getMethodDescription(
    env: &mut crate::Environment,
    proto: id,
    sel: SEL,
    is_required: bool,
    is_instance: bool,
) -> objc_method_description {
    let types = find_protocol_method_types(&env.mem, proto, sel, is_required, is_instance, 0);
    if types.is_null() {
        return objc_method_description {
            name: SEL::null(),
            types: Ptr::null(),
        };
    }
    objc_method_description { name: sel, types }
}

/// Whether `protocol` is named `name` or adopts a protocol named `name`.
fn protocol_adopts_protocol_named(mem: &Mem, protocol: id, name: &[u8], depth: u32) -> bool {
    if protocol.is_null() || depth > 16 {
        return false;
    }
    let name_ptr = protocol_get_name(mem, protocol);
    if !name_ptr.is_null() && mem.cstr_at(name_ptr) == name {
        return true;
    }
    // Layout of the 32-bit `protocol_t`, in words: isa, name, protocols, ...
    let words: ConstPtr<u32> = Ptr::from_bits(protocol.to_bits());
    let adopted_list: ConstVoidPtr = Ptr::from_bits(mem.read(words + 2));
    protocol_list_entries(mem, adopted_list)
        .into_iter()
        .any(|adopted| protocol_adopts_protocol_named(mem, adopted, name, depth + 1))
}

fn find_protocol_method_types(
    mem: &Mem,
    proto: id,
    sel: SEL,
    is_required: bool,
    is_instance: bool,
    depth: u32,
) -> ConstPtr<u8> {
    // Layout of the 32-bit `protocol_t`, in words: isa, name, protocols,
    // instanceMethods, classMethods, optionalInstanceMethods,
    // optionalClassMethods, ...
    if proto.is_null() || sel.is_null() || depth > 16 {
        return Ptr::null();
    }
    let words: ConstPtr<u32> = Ptr::from_bits(proto.to_bits());
    let list_index = match (is_required, is_instance) {
        (true, true) => 3,
        (true, false) => 4,
        (false, true) => 5,
        (false, false) => 6,
    };
    let list: ConstPtr<u32> = Ptr::from_bits(mem.read(words + list_index));
    if !list.is_null() {
        // `method_list_t`: entsize (low bits are flags), count, then entries
        // of name, types, imp.
        let entsize = (mem.read(list) & !3).max(8);
        let count: u32 = mem.read(list + 1);
        let sel_name = sel.as_str(mem).as_bytes();
        for i in 0..count.min(4096) {
            let entry: ConstPtr<ConstPtr<u8>> = Ptr::from_bits(list.to_bits() + 8 + i * entsize);
            let name = mem.read(entry);
            if !name.is_null() && mem.cstr_eq(name, sel_name) {
                return mem.read(entry + 1);
            }
        }
    }
    // `protocol_list_t`: count, then that many protocol pointers.
    let adopted: ConstPtr<u32> = Ptr::from_bits(mem.read(words + 2));
    if !adopted.is_null() {
        let count: u32 = mem.read(adopted);
        for i in 0..count.min(256) {
            let other: id = Ptr::from_bits(mem.read(adopted + 1 + i));
            let types =
                find_protocol_method_types(mem, other, sel, is_required, is_instance, depth + 1);
            if !types.is_null() {
                return types;
            }
        }
    }
    Ptr::null()
}

/// `int objc_getClassList(Class *buffer, int bufferLen)` per Apple's
/// Objective-C Runtime Reference
/// (<https://developer.apple.com/documentation/objectivec/1418579-objc_getclasslist>):
///
/// > Returns the number of currently registered classes. If `buffer` is
/// > NULL or `bufferLen` is 0, it must just return the total count.
/// > Otherwise it must copy up to `bufferLen` Class pointers into
/// > `buffer`, but still return the total number registered (callers
/// > use that to detect that they need a bigger buffer).
pub fn objc_getClassList(
    env: &mut crate::Environment,
    buffer: crate::mem::MutPtr<Class>,
    buffer_len: i32,
) -> i32 {
    let total = env.objc.classes.values().count();
    if buffer.is_null() || buffer_len <= 0 {
        return i32::try_from(total).unwrap_or(i32::MAX);
    }
    let cap = u32::try_from(buffer_len).unwrap_or(0);
    let mut offset: u32 = 0;
    for class in env.objc.classes.values() {
        if offset >= cap {
            break;
        }
        env.mem.write(buffer + offset, *class);
        offset += 1;
    }
    i32::try_from(total).unwrap_or(i32::MAX)
}

/// Copy a list to a new guest allocation, which the app has to free, in the
/// way that's common to all `*_copy*List` runtime functions: "The array
/// contains *outCount pointers followed by a NULL terminator." `out_count` is
/// optional. The result for an empty list is NULL.
/// <https://github.com/apple-oss-distributions/objc4/blob/main/runtime/runtime.h>
fn copy_list_to_guest<T, const MUT: bool>(
    mem: &mut Mem,
    list: &[Ptr<T, MUT>],
    out_count: MutPtr<u32>,
) -> MutPtr<Ptr<T, MUT>> {
    let count: u32 = list.len().try_into().unwrap();
    if !out_count.is_null() {
        mem.write(out_count, count);
    }
    if count == 0 {
        return Ptr::null();
    }
    let size = (count + 1) * guest_size_of::<Ptr<T, MUT>>();
    // calloc() provides the terminator.
    let array: MutPtr<Ptr<T, MUT>> = mem.calloc(size).cast();
    if array.is_null() {
        if !out_count.is_null() {
            mem.write(out_count, 0);
        }
        return array;
    }
    for (index, &item) in list.iter().enumerate() {
        mem.write(array + index as u32, item);
    }
    array
}

/// `Class *objc_copyClassList(unsigned int *outCount)`.
/// Returns a malloc-allocated array containing every currently registered class.
pub fn objc_copyClassList(
    env: &mut crate::Environment,
    out_count: crate::mem::MutPtr<u32>,
) -> crate::mem::MutPtr<Class> {
    let classes: Vec<Class> = env.objc.classes.values().copied().collect();
    copy_list_to_guest(&mut env.mem, &classes, out_count)
}

/// `const char **objc_copyClassNamesForImage(const char *image,
/// unsigned int *outCount)` — enumerate class names defined by a
/// loaded image. We don't track image membership, so write 0 to
/// `outCount` and return NULL. Apps either skip enumeration or hit a
/// safe early-exit.
pub fn objc_copyClassNamesForImage(
    env: &mut crate::Environment,
    _image: ConstPtr<u8>,
    out_count: crate::mem::MutPtr<u32>,
) -> ConstPtr<u8> {
    use crate::mem::Ptr;
    if !out_count.is_null() {
        env.mem.write(out_count, 0);
    }
    Ptr::null()
}

/// `const char **objc_copyImageNames(unsigned int *outCount)` — the names of
/// all loaded images, as a malloc-allocated array of C strings, with the
/// count written to `outCount`. Firebase's FIRCoreDiagnostics calls this at
/// launch and loops over `outCount` entries, so `outCount` must always be
/// written: leaving it unset (as the old return-0 stub did) made Stickman
/// Rope Hero walk billions of garbage pointers and never draw a frame.
pub fn objc_copyImageNames(
    env: &mut crate::Environment,
    out_count: crate::mem::MutPtr<u32>,
) -> crate::mem::MutPtr<ConstPtr<u8>> {
    let names: Vec<String> = env.bins.iter().map(|bin| bin.name.clone()).collect();
    let names: Vec<ConstPtr<u8>> = names
        .iter()
        .map(|name| {
            env.mem
                .alloc_and_write_cstr(name.as_bytes())
                .cast_const()
        })
        .collect();
    copy_list_to_guest(&mut env.mem, &names, out_count)
}

/// Return the extra storage following the object's ordinary instance bytes.
/// For dynamic class objects this follows the class header, preserving isa.
/// https://github.com/apple-oss-distributions/objc4/blob/objc4-532.2/runtime/objc-runtime-new.mm
pub fn object_getIndexedIvars(env: &mut crate::Environment, object: id) -> ConstVoidPtr {
    if object == nil {
        return Ptr::null();
    }
    let class = ObjC::read_isa(object, &env.mem);
    let mut size = class_getInstanceSize(env, class);
    if env
        .objc
        .get_host_object(object)
        .and_then(|host| host.as_any().downcast_ref::<ClassHostObject>())
        .is_some_and(|class| class.is_dynamic)
    {
        size = size.max(guest_size_of::<class_t>());
    }
    Ptr::from_bits(
        object
            .to_bits()
            .checked_add(size)
            .expect("Indexed ivar offset overflows"),
    )
}

/// `void method_exchangeImplementations(Method m1, Method m2)`
///
/// Per Apple's [Objective-C Runtime Reference](https://developer.apple.com/documentation/objectivec/1418769-method_exchangeimplementations?language=objc):
///
/// > Exchanges the implementations of two methods. This is an atomic
/// > version of the following:
/// > ```text
/// > IMP imp1 = method_getImplementation(m1);
/// > IMP imp2 = method_getImplementation(m2);
/// > method_setImplementation(m1, imp2);
/// > method_setImplementation(m2, imp1);
/// > ```
///
/// Because our `Method` handles encode the defining class and selector, we
/// can swap the real entries in each class's method table (along with their
/// type-encoding strings). This makes method swizzling take effect — e.g.
/// cocos2d's `SynthesizeSingleton` macro, whose `NSAssert` used to fail on
/// every frame because the previous implementation was a no-op.
pub fn method_exchangeImplementations(
    env: &mut crate::Environment,
    m1: ConstVoidPtr,
    m2: ConstVoidPtr,
) {
    let (Some((cls1, sel1)), Some((cls2, sel2))) =
        (method_handle_decode(env, m1), method_handle_decode(env, m2))
    else {
        log!(
            "Warning: method_exchangeImplementations({:?}, {:?}) — unknown Method handle(s); ignoring.",
            m1,
            m2
        );
        return;
    };

    let imp1 = imp_at(env, cls1, sel1);
    let imp2 = imp_at(env, cls2, sel2);

    // Swap type-encoding strings too, so `method_getTypeEncoding` keeps
    // reporting the encoding that matches each installed implementation.
    let types1 = env
        .objc
        .get_host_object(cls1)
        .and_then(|h| h.as_any().downcast_ref::<ClassHostObject>())
        .and_then(|c| c.guest_method_signatures.get(&sel1).copied());
    let types2 = env
        .objc
        .get_host_object(cls2)
        .and_then(|h| h.as_any().downcast_ref::<ClassHostObject>())
        .and_then(|c| c.guest_method_signatures.get(&sel2).copied());

    if let Some(imp) = imp2 {
        set_imp_at(env, cls1, sel1, imp);
    }
    if let Some(imp) = imp1 {
        set_imp_at(env, cls2, sel2, imp);
    }
    {
        let class_obj = env.objc.borrow_mut::<ClassHostObject>(cls1);
        match types2 {
            Some(t) => {
                class_obj.guest_method_signatures.insert(sel1, t);
            }
            None => {
                class_obj.guest_method_signatures.remove(&sel1);
            }
        }
    }
    {
        let class_obj = env.objc.borrow_mut::<ClassHostObject>(cls2);
        match types1 {
            Some(t) => {
                class_obj.guest_method_signatures.insert(sel2, t);
            }
            None => {
                class_obj.guest_method_signatures.remove(&sel2);
            }
        }
    }

    log_dbg!(
        "method_exchangeImplementations({:?}, {:?}) — swapped [{:?} {:?}] <-> [{:?} {:?}]",
        m1,
        m2,
        cls1,
        sel1,
        cls2,
        sel2
    );
}

/// `objc_property_t *class_copyPropertyList(Class cls, unsigned int *outCount)` —
/// returns a NULL-terminated, malloc'd array of `objc_property_t` opaque
/// pointers describing every declared `@property` in `cls` (not in its
/// superclasses). Per Apple's Objective-C Runtime Reference
/// (<https://developer.apple.com/documentation/objectivec/1418553-class_copypropertylist>):
///
/// > You should use `free()` to free the array.
/// > If the class declares no properties, the function returns `NULL` and
/// > `*outCount` is `0`.
///
/// We model "declared properties" using the `ClassHostObject::properties`
/// map populated by the runtime when a `@property` directive is processed
/// for a class. Properties inherited from superclasses are intentionally
/// excluded, matching real Apple behaviour.
pub fn class_copyPropertyList(
    env: &mut crate::Environment,
    cls: Class,
    out_count: crate::mem::MutPtr<u32>,
) -> crate::mem::MutPtr<ConstVoidPtr> {
    if !out_count.is_null() {
        env.mem.write(out_count, 0);
    }
    if cls.is_null() {
        return Ptr::null();
    }
    // Collect property pointers WITHOUT walking the hierarchy — class_getProperty
    // walks it (matching the documented `class_getProperty` semantics), but
    // class_copyPropertyList must NOT, per Apple's runtime reference.
    let entries: Vec<ConstVoidPtr> = if let Some(host_obj) = env.objc.get_host_object(cls) {
        if let Some(class_obj) = host_obj.as_any().downcast_ref::<ClassHostObject>() {
            class_obj.properties.values().copied().collect()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    copy_list_to_guest(&mut env.mem, &entries, out_count)
}

/// `Method *class_copyMethodList(Class cls, unsigned int *outCount)` —
/// returns a malloc'd array of `Method` pointers (one per instance method
/// declared on `cls`). Per Apple's Objective-C Runtime Reference
/// (<https://developer.apple.com/documentation/objectivec/1418490-class_copymethodlist>):
///
/// > You must free the list with `free()`.
/// > If `cls` declares no instance methods, returns `NULL` and `*outCount` is 0.
///
/// touchHLE's `class_getInstanceMethod` returns the class pointer (it
/// doesn't model real `Method` structs), so we mirror that by writing the
/// class pointer once per known selector — callers walking the array can
/// still use the pointers with `method_getImplementation`/`method_setImplementation`
/// or `class_replaceMethod`, which expect this same opaque representation.
pub fn class_copyMethodList(
    env: &mut crate::Environment,
    cls: Class,
    out_count: crate::mem::MutPtr<u32>,
) -> crate::mem::MutPtr<ConstVoidPtr> {
    if !out_count.is_null() {
        env.mem.write(out_count, 0);
    }
    if cls.is_null() {
        return Ptr::null();
    }
    // Collect the selectors defined directly on `cls` (Apple's contract:
    // this call does NOT walk superclasses).
    let sels: Vec<SEL> = if let Some(host_obj) = env.objc.get_host_object(cls) {
        if let Some(class_obj) = host_obj.as_any().downcast_ref::<ClassHostObject>() {
            class_obj.methods.keys().copied().collect()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    // Emit a real opaque `Method` handle per selector so callers can use each
    // entry with `method_getName` / `method_getImplementation` /
    // `method_setImplementation` and observe the correct per-method state.
    let methods: Vec<ConstVoidPtr> = sels
        .iter()
        .map(|&sel| method_handle_for(env, cls, sel))
        .collect();
    copy_list_to_guest(&mut env.mem, &methods, out_count)
}

/// `Ivar *class_copyIvarList(Class cls, unsigned int *outCount)` —
/// `class_getInstanceVariable` and `object_getIvar` use the original opaque
/// metadata pointers, but this class representation does not retain ivars in
/// declaration order, so this list API currently returns NULL with `*outCount = 0`.
pub fn class_copyIvarList(
    env: &mut crate::Environment,
    _cls: Class,
    out_count: crate::mem::MutPtr<u32>,
) -> crate::mem::MutPtr<ConstVoidPtr> {
    if !out_count.is_null() {
        env.mem.write(out_count, 0);
    }
    Ptr::null()
}

/// `Protocol * __unsafe_unretained *class_copyProtocolList(Class cls, unsigned int *outCount)`.
/// Returns only protocols adopted by `cls` and its categories, not inherited protocols.
pub fn class_copyProtocolList(
    env: &mut crate::Environment,
    cls: Class,
    out_count: crate::mem::MutPtr<u32>,
) -> crate::mem::MutPtr<ConstVoidPtr> {
    if !out_count.is_null() {
        env.mem.write(out_count, 0);
    }
    if cls.is_null() {
        return Ptr::null();
    }
    let protocols = env
        .objc
        .get_host_object(cls)
        .and_then(|host| host.as_any().downcast_ref::<ClassHostObject>())
        .map(|class| class.protocols.iter())
        .unwrap_or_default()
        .map(|protocol| protocol.cast_const().cast())
        .collect::<Vec<ConstVoidPtr>>();
    copy_list_to_guest(&mut env.mem, &protocols, out_count)
}

/// `objc_property_t class_getProperty(Class cls, const char *name)` —
/// returns an opaque pointer to the property metadata for the named
/// declared @property, walking the class hierarchy. Returns NULL if
/// no such property is declared.
///
/// Per Apple's Objective-C Runtime Reference:
/// https://developer.apple.com/documentation/objectivec/1418553-class_getproperty
pub fn class_getProperty(
    env: &mut crate::Environment,
    cls: Class,
    name: ConstPtr<u8>,
) -> ConstVoidPtr {
    if cls.is_null() || name.is_null() {
        return ConstVoidPtr::null();
    }
    let Ok(name_str) = env.mem.cstr_at_utf8(name) else {
        return ConstVoidPtr::null();
    };
    let name_string = name_str.to_string();

    // Walk the class hierarchy looking for the property.
    let mut current = cls;
    loop {
        if let Some(host_obj) = env.objc.get_host_object(current) {
            if let Some(class_obj) = host_obj.as_any().downcast_ref::<ClassHostObject>() {
                if let Some(&prop_ptr) = class_obj.properties.get(&name_string) {
                    return prop_ptr;
                }
                if class_obj.superclass == nil {
                    break;
                }
                current = class_obj.superclass;
                continue;
            }
        }
        break;
    }

    // Property not found in hierarchy — return NULL (spec-compliant).
    ConstVoidPtr::null()
}

/// `BOOL class_addProtocol(Class cls, Protocol *protocol)` — adds the
/// protocol to the class's declared protocol list. HyperHLE only needs the
/// list for `class_conformsToProtocol:` / `class_copyProtocolList:`, which
/// read this vector directly.
/// <https://developer.apple.com/documentation/objectivec/1418767-class_addprotocol>
pub fn class_addProtocol(env: &mut crate::Environment, cls: Class, protocol: id) -> bool {
    if cls.is_null() || protocol.is_null() {
        return false;
    }
    let Some(class_obj) = env
        .objc
        .get_host_object(cls)
        .and_then(|host| host.as_any().downcast_ref::<ClassHostObject>())
    else {
        return false;
    };
    if class_obj.protocols.contains(&protocol) {
        return false;
    }
    env.objc
        .borrow_mut::<ClassHostObject>(cls)
        .protocols
        .push(protocol);
    true
}

/// `const uint8_t *class_getIvarLayout(Class cls)` — weak-ivar layout.
/// HyperHLE does not implement generational GC/weak references, so there is
/// no layout to return; NULL is the documented answer for a class without
/// weak ivars.
/// <https://developer.apple.com/documentation/objectivec/1418606-class_getivarlayout>
pub fn class_getIvarLayout(_env: &mut crate::Environment, _cls: Class) -> ConstPtr<u8> {
    ConstPtr::null()
}

/// `BOOL class_addProperty(Class cls, const char *name,
///     const objc_property_attribute_t *attributes, unsigned int count)`
///
/// HyperHLE's class metadata is built from the binary and has no writable
/// property-list representation, so runtime-added properties are rejected
/// rather than exposed as half-initialised metadata.
/// <https://developer.apple.com/documentation/objectivec/1418666-class_addproperty>
pub fn class_addProperty(
    _env: &mut crate::Environment,
    _cls: Class,
    _name: ConstPtr<u8>,
    _attributes: ConstVoidPtr,
    _count: u32,
) -> bool {
    false
}

/// `struct objc_method_description *protocol_copyMethodDescriptionList(
///     Protocol *p, BOOL isRequiredMethod, BOOL isInstanceMethod,
///     unsigned int *outCount)` — our protocol metadata is read-only and
/// reader helpers only look up one selector at a time, so there is no list
/// to copy. Report an empty list instead of a NULL count.
/// <https://developer.apple.com/documentation/objectivec/1418640-protocol_copymethoddescription>
pub fn protocol_copyMethodDescriptionList(
    env: &mut crate::Environment,
    _proto: id,
    _is_required: bool,
    _is_instance: bool,
    out_count: MutPtr<u32>,
) -> ConstPtr<objc_method_description> {
    if !out_count.is_null() {
        env.mem.write(out_count, 0);
    }
    ConstPtr::null()
}

/// `Protocol **protocol_copyProtocolList(Protocol *proto,
///     unsigned int *outCount)` — copies the protocol's directly adopted
/// protocols from the guest `protocol_t` layout.
/// <https://developer.apple.com/documentation/objectivec/1418762-protocol_copyprotocollist>
pub fn protocol_copyProtocolList(
    env: &mut crate::Environment,
    proto: id,
    out_count: MutPtr<u32>,
) -> MutPtr<ConstVoidPtr> {
    if !out_count.is_null() {
        env.mem.write(out_count, 0);
    }
    if proto.is_null() {
        return Ptr::null();
    }
    // `protocol_t` words: isa, name, protocols, ...
    let words: ConstPtr<u32> = Ptr::from_bits(proto.to_bits());
    let adopted_list: ConstVoidPtr = Ptr::from_bits(env.mem.read(words + 2));
    let protocols: Vec<ConstVoidPtr> = protocol_list_entries(&env.mem, adopted_list)
        .iter()
        .map(|protocol| protocol.cast_const().cast())
        .collect();
    copy_list_to_guest(&mut env.mem, &protocols, out_count)
}

/// `id objc_constructInstance(Class cls, void *bytes)` — initialises an
/// object from preallocated storage. HyperHLE always owns object storage
/// (the host side needs a host-object record), so allocate a fresh instance
/// with the same class; the guest-visible isa and ivar offsets are identical.
/// <https://developer.apple.com/documentation/objectivec/1418643-objc_constructinstance>
pub fn objc_constructInstance(env: &mut crate::Environment, cls: Class, bytes: MutVoidPtr) -> id {
    if cls.is_null() {
        return nil;
    }
    if !bytes.is_null() {
        log_dbg!(
            "objc_constructInstance({:?}, {:?}): host-owned storage required, allocating instead",
            cls,
            bytes
        );
    }
    class_createInstance(env, cls, 0)
}

/// `Class objc_initializeClassPair(Class superclass, const char *name,
///     Class cls, Class metalass)` (legacy runtime). The guest-provided
/// class storage cannot carry HyperHLE host state, so allocate an equivalent
/// dynamic pair and return it.
/// <https://developer.apple.com/documentation/objectivec/1418697-objc_initializeclasspair>
pub fn objc_initializeClassPair(
    env: &mut crate::Environment,
    superclass: Class,
    name: ConstPtr<u8>,
    cls: Class,
    _meta_cls: Class,
) -> Class {
    let allocated = objc_allocateClassPair(env, superclass, name, 0);
    if !allocated.is_null() {
        log_dbg!(
            "objc_initializeClassPair({:?}, ...): allocated dynamic pair {:?} (requested {:?})",
            superclass,
            allocated,
            cls
        );
    }
    allocated
}

/// Termination must use the guest C++ handler and must never return normally.
/// https://github.com/apple-oss-distributions/objc4/blob/main/runtime/objc-exception.mm
pub fn objc_terminate(env: &mut crate::Environment) {
    let address = env
        .dyld
        .guest_cxxabi_export("__ZSt9terminatev")
        .expect("objc_terminate requires the guest C++ termination handler");
    env.cpu
        .branch(crate::abi::GuestFunction::from_addr_with_thumb_bit(address));
    env.note_guest_control_flow_redirect();
}

#[cfg(test)]
mod class_registration_tests {
    use super::*;

    fn runtime() -> (ObjC, Mem) {
        let mut mem = Mem::new();
        mem.set_null_segment_size(0x1000);
        let mut objc = ObjC::new();
        objc.register_host_selectors(&mut mem);
        (objc, mem)
    }

    // Swift legacy/stable classes carry flags in class_data_bits_t. The
    // loader must still find their real name, instance size, and methods.
    // https://github.com/apple-oss-distributions/objc4/blob/objc4-779.1/runtime/objc-runtime-new.h
    #[test]
    fn binary_class_registration_reads_swift_tagged_metadata() {
        for flags in [0, 1, 2] {
            let (mut objc, mut mem) = runtime();
            let name = mem.alloc_and_write_cstr(b"TaggedMetadataClass");
            let selector_name = mem.alloc_and_write_cstr(b"fixtureMethod");
            let types = mem.alloc_and_write_cstr(b"v8@0:4");
            let method_list: crate::mem::MutPtr<u32> = mem.alloc(20).cast();
            mem.write(method_list, 12);
            mem.write(method_list + 1, 1);
            mem.write(method_list + 2, selector_name.to_bits());
            mem.write(method_list + 3, types.to_bits());
            mem.write(method_list + 4, 0x2001);
            let metadata: crate::mem::MutPtr<u32> = mem.calloc(40).cast();
            mem.write(metadata + 1, 4);
            mem.write(metadata + 2, 16);
            mem.write(metadata + 4, name.to_bits());
            mem.write(metadata + 5, method_list.to_bits());
            let class: crate::mem::MutPtr<u32> = mem.calloc(20).cast();
            mem.write(class + 4, metadata.to_bits() | flags);

            let host = ClassHostObject::from_bin(class.cast(), false, &mem, &mut objc);

            assert_eq!(host.name, "TaggedMetadataClass", "data flags {flags}");
            assert_eq!(host.instance_start, 4);
            assert_eq!(host.instance_size, 16);
            let selector = objc.lookup_selector("fixtureMethod").unwrap();
            assert_eq!(host.methods.len(), 1);
            assert_eq!(host.guest_method_signatures[&selector], types.cast_const());
            assert!(matches!(
                host.methods[&selector],
                IMP::Guest(function)
                    if function.addr_with_thumb_bit() == 0x2001
            ));
        }
    }

    #[test]
    fn reconciliation_loads_nsobject_without_guest_class_imports() {
        let (mut objc, mut mem) = runtime();
        assert!(objc.classes.is_empty());

        // Same graph as an empty class list or one with all entries skipped.
        objc.reconcile_bin_class_ivars(&mut mem);

        let class = objc.get_class("NSObject", false, &mem).unwrap();
        let root = objc.borrow::<ClassHostObject>(class);
        assert!(root.superclass == nil);
        assert!(!root.methods.is_empty()); // Real implementation, not a placeholder.
        let meta = ObjC::read_isa(class, &mem);
        assert!(ObjC::read_isa(meta, &mem) == meta);
        assert!(objc.borrow::<ClassHostObject>(meta).superclass == class);
    }

    #[test]
    fn reconciliation_preserves_existing_nsobject_identity() {
        let (mut objc, mut mem) = runtime();
        let original = objc.get_known_class("NSObject", &mut mem);
        let meta = ObjC::read_isa(original, &mem);
        let class_count = objc.classes.len();

        objc.reconcile_bin_class_ivars(&mut mem);
        objc.reconcile_bin_class_ivars(&mut mem);

        assert!(objc.get_class("NSObject", false, &mem) == Some(original));
        assert!(ObjC::read_isa(original, &mem) == meta);
        assert_eq!(objc.classes.len(), class_count);
    }

    #[test]
    fn reconciliation_preserves_independent_roots_and_visits_their_children() {
        let (mut objc, mut mem) = runtime();
        let offset = mem.alloc_and_write(8u32).cast_const();
        // Synthetic graph nodes: reconciliation uses class metadata, not isa.
        let root = objc.alloc_static_object(
            nil,
            Box::new(ClassHostObject {
                name: "IndependentRoot".to_string(),
                instance_start: 4,
                instance_size: 16,
                ..Default::default()
            }),
            &mut mem,
        );
        let child = objc.alloc_static_object(
            nil,
            Box::new(ClassHostObject {
                name: "IndependentChild".to_string(),
                superclass: root,
                instance_start: 4,
                instance_size: 8,
                ..Default::default()
            }),
            &mut mem,
        );
        objc.borrow_mut::<ClassHostObject>(child).ivars.insert(
            "_field".to_string(),
            IvarInfo {
                offset,
                alignment: 4,
                metadata: ConstVoidPtr::null(),
            },
        );
        objc.classes.insert("IndependentRoot".to_string(), root);
        objc.classes.insert("IndependentChild".to_string(), child);
        assert!(objc.get_class("NSObject", false, &mem).is_none());

        objc.reconcile_bin_class_ivars(&mut mem);

        assert!(objc.borrow::<ClassHostObject>(root).superclass == nil);
        let child_host = objc.borrow::<ClassHostObject>(child);
        assert_eq!(child_host.superclass, root);
        assert_eq!(child_host.instance_start, 16);
        assert_eq!(child_host.instance_size, 20);
        assert_eq!(mem.read(offset), 20);
        assert_eq!(child_host.ivars["_field"].offset, offset);
        objc.reconcile_bin_class_ivars(&mut mem);
        assert_eq!(objc.borrow::<ClassHostObject>(child).instance_size, 20);
        assert_eq!(mem.read(offset), 20);
    }

    fn synthetic_protocol(mem: &mut Mem, adopted: &[id]) -> id {
        let protocol: crate::mem::MutPtr<u32> = mem.alloc(12).cast();
        let adopted_list: ConstVoidPtr = if adopted.is_empty() {
            Ptr::null()
        } else {
            let size = (adopted.len() as u32 + 1) * guest_size_of::<u32>();
            let list: crate::mem::MutPtr<u32> = mem.alloc(size).cast();
            mem.write(list, adopted.len() as u32);
            for (index, adopted_protocol) in adopted.iter().enumerate() {
                mem.write(list + 1 + index as u32, adopted_protocol.to_bits());
            }
            Ptr::from_bits(list.to_bits())
        };
        mem.write(protocol + 2, adopted_list.to_bits());
        protocol.cast()
    }

    #[test]
    fn protocol_get_name_reads_guest_metadata() {
        let mut mem = Mem::new();
        mem.set_null_segment_size(0x1000);
        let name = mem.alloc_and_write_cstr(b"FixtureProtocol");
        let protocol: crate::mem::MutPtr<u32> = mem.alloc(3 * guest_size_of::<u32>()).cast();
        mem.write(protocol + 1, name.to_bits());

        assert_eq!(protocol_get_name(&mem, protocol.cast()), name.cast_const());
        assert!(protocol_get_name(&mem, nil).is_null());
    }

    #[test]
    fn class_conformance_includes_protocol_adoption_and_superclasses() {
        let (mut objc, mut mem) = runtime();
        let base_protocol = synthetic_protocol(&mut mem, &[]);
        let derived_protocol = synthetic_protocol(&mut mem, &[base_protocol]);
        let unrelated_protocol = synthetic_protocol(&mut mem, &[]);
        let superclass = objc.alloc_static_object(
            nil,
            Box::new(ClassHostObject {
                name: "ProtocolSuperclass".to_string(),
                protocols: vec![derived_protocol],
                ..Default::default()
            }),
            &mut mem,
        );
        let subclass = objc.alloc_static_object(
            nil,
            Box::new(ClassHostObject {
                name: "ProtocolSubclass".to_string(),
                superclass,
                ..Default::default()
            }),
            &mut mem,
        );

        assert!(protocol_conforms_to_protocol(
            &mem,
            derived_protocol,
            base_protocol,
            0,
            &mut Vec::new(),
        ));
        assert!(class_conforms_to_protocol(
            &objc,
            &mem,
            subclass,
            base_protocol,
        ));
        assert!(!class_conforms_to_protocol(
            &objc,
            &mem,
            subclass,
            unrelated_protocol,
        ));
        assert!(!class_conforms_to_protocol(&objc, &mem, nil, base_protocol));
    }

    #[test]
    fn copied_class_list_is_allocated_and_reports_its_count() {
        let mut mem = Mem::new();
        mem.set_null_segment_size(0x1000);
        let classes: [Class; 2] = [Ptr::from_bits(0x2000), Ptr::from_bits(0x2004)];
        let out_count: crate::mem::MutPtr<u32> = mem.alloc(guest_size_of::<u32>()).cast();

        let buffer = copy_list_to_guest(&mut mem, &classes, out_count);

        assert_eq!(mem.read(out_count), classes.len() as u32);
        assert_eq!(mem.read(buffer), classes[0]);
        assert_eq!(mem.read(buffer + 1), classes[1]);
        assert_eq!(mem.read(buffer + 2), nil);
        assert!(copy_list_to_guest::<_, true>(&mut mem, &classes[..0], out_count).is_null());
        assert_eq!(mem.read(out_count), 0);
    }

    #[test]
    fn classes_of_games_that_use_openfeint_are_kept() {
        assert!(is_third_party_sdk_class("OpenFeint"));
        assert!(is_third_party_sdk_class("OpenFeintGameCenter"));
        // In Fruit Ninja, it passes the scores on.
        assert!(!is_third_party_sdk_class("OpenFeintLeaderboardDelegate"));
        assert!(!is_third_party_sdk_class("OFHighScoreService"));
        assert!(is_third_party_sdk_class("FlurryAPI"));
    }
}
