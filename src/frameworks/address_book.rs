/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#![allow(dead_code)]
//! AddressBook.framework stub

use crate::dyld::{export_c_func, ConstantExports, FunctionExports, HostConstant, HostDylib};
use crate::frameworks::core_foundation::cf_string::{CFStringCompare, CFStringRef};
use crate::frameworks::core_foundation::cf_type::CFEqual;
use crate::frameworks::core_foundation::CFIndex;
use crate::mem::{MutPtr, MutVoidPtr, Ptr};
use crate::objc::{id, msg, msg_class, nil, objc_classes, release, retain, ClassExports, HostObject, NSZonePtr};
use crate::Environment;

type ABAddressBookRef = MutVoidPtr;
type ABRecordRef = MutVoidPtr;
type ABMultiValueRef = id;
type CFErrorRef = MutVoidPtr;
type ABPropertyID = i32;
type ABRecordType = u32;

// ABAuthorizationStatus
const kABAuthorizationStatusNotDetermined: i32 = 0;
const kABAuthorizationStatusAuthorized: i32 = 3;

// MARK: - Address book lifecycle

fn ABAddressBookCreate(_env: &mut Environment) -> ABAddressBookRef {
    log!("ABAddressBookCreate stubbed, returning NULL");
    Ptr::null()
}

fn ABAddressBookCreateWithOptions(
    _env: &mut Environment,
    _options: MutVoidPtr,
    _error: MutVoidPtr,
) -> ABAddressBookRef {
    log!("ABAddressBookCreateWithOptions stubbed, returning NULL");
    Ptr::null()
}

fn ABAddressBookSave(
    _env: &mut Environment,
    _address_book: ABAddressBookRef,
    _error: MutVoidPtr,
) -> bool {
    log!("ABAddressBookSave stubbed, returning false");
    false
}

fn ABAddressBookHasUnsavedChanges(_env: &mut Environment, _address_book: ABAddressBookRef) -> bool {
    false
}

fn ABAddressBookRevert(_env: &mut Environment, _address_book: ABAddressBookRef) {
    log!("ABAddressBookRevert stubbed");
}

fn ABAddressBookRequestAccessWithCompletion(
    _env: &mut Environment,
    _address_book: ABAddressBookRef,
    _completion: MutVoidPtr,
) {
    log!("ABAddressBookRequestAccessWithCompletion stubbed (access never granted)");
}

fn ABAddressBookGetAuthorizationStatus(_env: &mut Environment) -> i32 {
    log!("ABAddressBookGetAuthorizationStatus stubbed, returning NotDetermined");
    kABAuthorizationStatusNotDetermined
}

// MARK: - Person count / lookup

fn ABAddressBookGetPersonCount(_env: &mut Environment, _address_book: ABAddressBookRef) -> i32 {
    0
}

fn ABAddressBookGetPersonWithRecordID(
    _env: &mut Environment,
    _address_book: ABAddressBookRef,
    _record_id: i32,
) -> ABRecordRef {
    Ptr::null()
}

fn ABAddressBookCopyArrayOfAllPeople(
    _env: &mut Environment,
    _address_book: ABAddressBookRef,
) -> MutVoidPtr {
    log!("ABAddressBookCopyArrayOfAllPeople stubbed, returning NULL");
    Ptr::null()
}

fn ABAddressBookCopyArrayOfAllPeopleInSource(
    _env: &mut Environment,
    _address_book: ABAddressBookRef,
    _source: ABRecordRef,
) -> MutVoidPtr {
    log!("ABAddressBookCopyArrayOfAllPeopleInSource stubbed, returning NULL");
    Ptr::null()
}

fn ABAddressBookCopyPeopleWithName(
    _env: &mut Environment,
    _address_book: ABAddressBookRef,
    _name: CFStringRef,
) -> MutVoidPtr {
    log!("ABAddressBookCopyPeopleWithName stubbed, returning NULL");
    Ptr::null()
}

fn ABGroupCreate(_env: &mut Environment) -> ABRecordRef {
    log!("ABGroupCreate stubbed, returning NULL");
    Ptr::null()
}

// MARK: - Record add / remove

fn ABAddressBookAddRecord(
    _env: &mut Environment,
    _address_book: ABAddressBookRef,
    _record: ABRecordRef,
    _error: MutVoidPtr,
) -> bool {
    log!("ABAddressBookAddRecord stubbed, returning false");
    false
}

fn ABAddressBookRemoveRecord(
    _env: &mut Environment,
    _address_book: ABAddressBookRef,
    _record: ABRecordRef,
    _error: MutVoidPtr,
) -> bool {
    log!("ABAddressBookRemoveRecord stubbed, returning false");
    false
}

// MARK: - ABRecord

fn ABRecordGetRecordID(_env: &mut Environment, _record: ABRecordRef) -> i32 {
    -1
}

fn ABRecordGetRecordType(_env: &mut Environment, _record: ABRecordRef) -> ABRecordType {
    0
}

fn ABRecordCopyValue(
    _env: &mut Environment,
    _record: ABRecordRef,
    _property: ABPropertyID,
) -> MutVoidPtr {
    Ptr::null()
}

/// `CFComparisonResult ABPersonComparePeopleByName(ABRecordRef person1,
/// ABRecordRef person2, ABPersonSortOrdering ordering)` — the comparison
/// function guest code passes to `qsort`/`NSArray sortUsingFunction` when
/// sorting contacts by name (used e.g. by N.O.V.A. 3's Gameloft LIVE
/// friends list).
///
/// The emulator's address book is empty, so records normally carry no name
/// values and everything compares equal, which keeps sorting stable.
/// When values *are* present (e.g. the app added records itself), we do a
/// real lexicographic comparison of the requested key(s) so sort order is
/// meaningful.
fn ABPersonComparePeopleByName(
    env: &mut Environment,
    person1: ABRecordRef,
    person2: ABRecordRef,
    ordering: i32,
) -> i32 {
    // kABSortByFirstName = 0 / kABFirstNameOrdering = 0,
    // kABSortByLastName = 1 / kABLastNameOrdering = 1.
    const KAB_FIRST: i32 = 0;
    const KCF_COMPARE_GREATER_THAN: i32 = 1;
    const KCF_COMPARE_LESS_THAN: i32 = -1;

    if person1.is_null() || person2.is_null() {
        return 0; // kCFCompareEqualTo — nothing to order by
    }

    // Property IDs from AddressBook/ABPerson.h.
    let (primary_prop, secondary_prop) = if ordering == KAB_FIRST {
        (0u32, 1u32) // kABFirstNameProperty, kABLastNameProperty
    } else {
        (1u32, 0u32) // kABLastNameProperty, kABFirstNameProperty
    };

    for prop in [primary_prop, secondary_prop] {
        let name1 = ABRecordCopyValue(env, person1, prop as i32);
        let name2 = ABRecordCopyValue(env, person2, prop as i32);
        if name1.is_null() && name2.is_null() {
            continue; // fall through to the secondary key
        }
        if name1.is_null() {
            return KCF_COMPARE_LESS_THAN;
        }
        if name2.is_null() {
            return KCF_COMPARE_GREATER_THAN;
        }
        let s1: CFStringRef = name1.cast();
        let s2: CFStringRef = name2.cast();
        let cmp = crate::frameworks::core_foundation::cf_string::CFStringCompare(
            env, s1, s2, 0,
        );
        if cmp != 0 {
            return cmp;
        }
        // Equal on this key; try the secondary key.
    }
    0 // kCFCompareEqualTo
}

fn ABRecordCopyCompositeName(_env: &mut Environment, _record: ABRecordRef) -> MutVoidPtr {
    Ptr::null()
}

fn ABRecordSetValue(
    _env: &mut Environment,
    _record: ABRecordRef,
    _property: ABPropertyID,
    _value: MutVoidPtr,
    _error: MutVoidPtr,
) -> bool {
    log!("ABRecordSetValue stubbed, returning false");
    false
}

fn ABRecordRemoveValue(
    _env: &mut Environment,
    _record: ABRecordRef,
    _property: ABPropertyID,
    _error: MutVoidPtr,
) -> bool {
    false
}

// MARK: - ABPerson

fn ABPersonCreate(_env: &mut Environment) -> ABRecordRef {
    log!("ABPersonCreate stubbed, returning NULL");
    Ptr::null()
}

fn ABPersonCreateInSource(_env: &mut Environment, _source: ABRecordRef) -> ABRecordRef {
    log!("ABPersonCreateInSource stubbed, returning NULL");
    Ptr::null()
}

fn ABPersonGetTypeOfProperty(_env: &mut Environment, _property: ABPropertyID) -> i32 {
    0
}

fn ABPersonCopyLocalizedPropertyName(
    _env: &mut Environment,
    _property: ABPropertyID,
) -> MutVoidPtr {
    Ptr::null()
}

fn ABPersonGetSortOrdering(_env: &mut Environment) -> i32 {
    0 // kABPersonSortByFirstName
}

fn ABPersonGetCompositeNameFormat(_env: &mut Environment) -> i32 {
    0 // kABPersonCompositeNameFormatFirstNameFirst
}

fn ABPersonCopyImageData(_env: &mut Environment, _person: ABRecordRef) -> MutVoidPtr {
    Ptr::null()
}

fn ABPersonCopyImageDataWithFormat(
    env: &mut Environment,
    person: ABRecordRef,
    _format: i32,
) -> MutVoidPtr {
    // The simulated address book has no photos in either representation.
    ABPersonCopyImageData(env, person)
}

fn ABPersonHasImageData(_env: &mut Environment, _person: ABRecordRef) -> bool {
    false
}

fn ABPersonSetImageData(
    _env: &mut Environment,
    _person: ABRecordRef,
    _image_data: MutVoidPtr,
    _error: MutVoidPtr,
) -> bool {
    false
}

fn ABPersonRemoveImageData(
    _env: &mut Environment,
    _person: ABRecordRef,
    _error: MutVoidPtr,
) -> bool {
    false
}

// MARK: - ABMultiValue
//
// Standalone, guest-owned multi-values. No host contacts are accessed.

#[derive(Clone, Copy, Debug)]
struct MultiValueEntry {
    identifier: i32,
    value: id,
    label: id,
}

#[derive(Clone, Debug, Default)]
struct MultiValueHostObject {
    property_type: i32,
    next_identifier: i32,
    entries: Vec<MultiValueEntry>,
}
impl HostObject for MultiValueHostObject {}

pub const CLASSES: ClassExports = objc_classes! {
(env, this, _cmd);

@implementation _touchHLE_ABMultiValue: NSObject
+ (id)allocWithZone:(NSZonePtr)_zone {
    env.objc.alloc_object(this, Box::new(MultiValueHostObject::default()), &mut env.mem)
}
- (())dealloc {
    let entries = std::mem::take(&mut env.objc.borrow_mut::<MultiValueHostObject>(this).entries);
    for entry in entries {
        release(env, entry.value);
        if entry.label != nil {
            release(env, entry.label);
        }
    }
    env.objc.dealloc_object(this, &mut env.mem)
}
@end
};

fn multi_value_entry(env: &Environment, multi_value: ABMultiValueRef, index: CFIndex) -> Option<MultiValueEntry> {
    if multi_value.is_null() || index < 0 {
        return None;
    }
    env.objc.borrow::<MultiValueHostObject>(multi_value).entries.get(index as usize).copied()
}

fn ABMultiValueGetCount(env: &mut Environment, multi_value: ABMultiValueRef) -> CFIndex {
    if multi_value.is_null() { return 0; }
    env.objc.borrow::<MultiValueHostObject>(multi_value).entries.len() as CFIndex
}

fn ABMultiValueCopyValueAtIndex(env: &mut Environment, multi_value: ABMultiValueRef, index: CFIndex) -> id {
    let Some(entry) = multi_value_entry(env, multi_value, index) else { return nil; };
    retain(env, entry.value)
}

fn ABMultiValueCopyLabelAtIndex(env: &mut Environment, multi_value: ABMultiValueRef, index: CFIndex) -> id {
    let Some(entry) = multi_value_entry(env, multi_value, index) else { return nil; };
    if entry.label == nil { nil } else { retain(env, entry.label) }
}

fn ABMultiValueGetIdentifierAtIndex(env: &mut Environment, multi_value: ABMultiValueRef, index: CFIndex) -> i32 {
    multi_value_entry(env, multi_value, index).map_or(-1, |entry| entry.identifier)
}

fn ABMultiValueGetIndexForIdentifier(env: &mut Environment, multi_value: ABMultiValueRef, identifier: i32) -> CFIndex {
    if multi_value.is_null() { return -1; }
    env.objc.borrow::<MultiValueHostObject>(multi_value).entries.iter()
        .position(|entry| entry.identifier == identifier).map_or(-1, |index| index as CFIndex)
}

fn ABMultiValueGetFirstIndexOfValue(env: &mut Environment, multi_value: ABMultiValueRef, value: id) -> CFIndex {
    if multi_value.is_null() || value.is_null() { return -1; }
    let entries = env.objc.borrow::<MultiValueHostObject>(multi_value).entries.clone();
    for (index, entry) in entries.into_iter().enumerate() {
        if CFEqual(env, entry.value, value) { return index as CFIndex; }
    }
    -1
}

fn ABMultiValueGetPropertyType(env: &mut Environment, multi_value: ABMultiValueRef) -> i32 {
    if multi_value.is_null() { return 0; }
    env.objc.borrow::<MultiValueHostObject>(multi_value).property_type
}

fn ABMultiValueCreateMutable(env: &mut Environment, type_: i32) -> ABMultiValueRef {
    let result: id = msg_class![env; _touchHLE_ABMultiValue new];
    env.objc.borrow_mut::<MultiValueHostObject>(result).property_type = type_;
    result
}

fn ABMultiValueCreateMutableCopy(env: &mut Environment, multi_value: ABMultiValueRef) -> ABMultiValueRef {
    if multi_value.is_null() { return nil; }
    let contents = env.objc.borrow::<MultiValueHostObject>(multi_value).clone();
    let result = ABMultiValueCreateMutable(env, contents.property_type);
    for entry in &contents.entries {
        retain(env, entry.value);
        if entry.label != nil { retain(env, entry.label); }
    }
    *env.objc.borrow_mut::<MultiValueHostObject>(result) = contents;
    result
}

fn ABMultiValueAddValueAndLabel(
    env: &mut Environment, multi_value: ABMultiValueRef, value: id, label: id,
    out_identifier: MutPtr<i32>,
) -> bool {
    if multi_value.is_null() || value.is_null() { return false; }
    let identifier = env.objc.borrow::<MultiValueHostObject>(multi_value).next_identifier;
    let Some(next_identifier) = identifier.checked_add(1) else { return false; };
    retain(env, value);
    if label != nil { retain(env, label); }
    let host = env.objc.borrow_mut::<MultiValueHostObject>(multi_value);
    host.next_identifier = next_identifier;
    host.entries.push(MultiValueEntry { identifier, value, label });
    if !out_identifier.is_null() { env.mem.write(out_identifier, identifier); }
    true
}

fn ABMultiValueRemoveValueAndLabelAtIndex(env: &mut Environment, multi_value: ABMultiValueRef, index: CFIndex) -> bool {
    if multi_value_entry(env, multi_value, index).is_none() { return false; }
    let entry = env.objc.borrow_mut::<MultiValueHostObject>(multi_value).entries.remove(index as usize);
    release(env, entry.value);
    if entry.label != nil { release(env, entry.label); }
    true
}

fn ABMultiValueReplaceLabelAtIndex(env: &mut Environment, multi_value: ABMultiValueRef, label: id, index: CFIndex) -> bool {
    let Some(previous) = multi_value_entry(env, multi_value, index) else { return false; };
    if label != nil { retain(env, label); }
    env.objc.borrow_mut::<MultiValueHostObject>(multi_value).entries[index as usize].label = label;
    if previous.label != nil { release(env, previous.label); }
    true
}

fn ABMultiValueReplaceValueAtIndex(env: &mut Environment, multi_value: ABMultiValueRef, value: id, index: CFIndex) -> bool {
    if value.is_null() { return false; }
    let Some(previous) = multi_value_entry(env, multi_value, index) else { return false; };
    retain(env, value);
    env.objc.borrow_mut::<MultiValueHostObject>(multi_value).entries[index as usize].value = value;
    release(env, previous.value);
    true
}

pub const FUNCTIONS: FunctionExports = &[
    // Address book
    export_c_func!(ABAddressBookCreate()),
    export_c_func!(ABAddressBookCreateWithOptions(_, _)),
    export_c_func!(ABAddressBookSave(_, _)),
    export_c_func!(ABAddressBookHasUnsavedChanges(_)),
    export_c_func!(ABAddressBookRevert(_)),
    export_c_func!(ABAddressBookRequestAccessWithCompletion(_, _)),
    export_c_func!(ABAddressBookGetAuthorizationStatus()),
    // People
    export_c_func!(ABAddressBookGetPersonCount(_)),
    export_c_func!(ABAddressBookGetPersonWithRecordID(_, _)),
    export_c_func!(ABAddressBookCopyArrayOfAllPeople(_)),
    export_c_func!(ABAddressBookCopyArrayOfAllPeopleInSource(_, _)),
    export_c_func!(ABAddressBookCopyPeopleWithName(_, _)),
    export_c_func!(ABAddressBookAddRecord(_, _, _)),
    export_c_func!(ABAddressBookRemoveRecord(_, _, _)),
    // ABRecord
    export_c_func!(ABGroupCreate()),
    export_c_func!(ABRecordGetRecordID(_)),
    export_c_func!(ABRecordGetRecordType(_)),
    export_c_func!(ABRecordCopyValue(_, _)),
    export_c_func!(ABPersonComparePeopleByName(_, _, _)),
    export_c_func!(ABRecordCopyCompositeName(_)),
    export_c_func!(ABRecordSetValue(_, _, _, _)),
    export_c_func!(ABRecordRemoveValue(_, _, _)),
    // ABPerson
    export_c_func!(ABPersonCreate()),
    export_c_func!(ABPersonCreateInSource(_)),
    export_c_func!(ABPersonGetTypeOfProperty(_)),
    export_c_func!(ABPersonCopyLocalizedPropertyName(_)),
    export_c_func!(ABPersonGetSortOrdering()),
    export_c_func!(ABPersonGetCompositeNameFormat()),
    export_c_func!(ABPersonCopyImageData(_)),
    export_c_func!(ABPersonCopyImageDataWithFormat(_, _)),
    export_c_func!(ABPersonHasImageData(_)),
    export_c_func!(ABPersonSetImageData(_, _, _)),
    export_c_func!(ABPersonRemoveImageData(_, _)),
    // ABMultiValue
    export_c_func!(ABMultiValueGetCount(_)),
    export_c_func!(ABMultiValueCopyValueAtIndex(_, _)),
    export_c_func!(ABMultiValueCopyLabelAtIndex(_, _)),
    export_c_func!(ABMultiValueGetIdentifierAtIndex(_, _)),
    export_c_func!(ABMultiValueGetIndexForIdentifier(_, _)),
    export_c_func!(ABMultiValueGetFirstIndexOfValue(_, _)),
    export_c_func!(ABMultiValueGetPropertyType(_)),
    export_c_func!(ABMultiValueCreateMutable(_)),
    export_c_func!(ABMultiValueCreateMutableCopy(_)),
    export_c_func!(ABMultiValueReplaceLabelAtIndex(_, _, _)),
    export_c_func!(ABMultiValueReplaceValueAtIndex(_, _, _)),
    export_c_func!(ABMultiValueAddValueAndLabel(_, _, _, _)),
    export_c_func!(ABMultiValueRemoveValueAndLabelAtIndex(_, _)),
];

pub const CONSTANTS: ConstantExports = &[
    // ABPerson property IDs. Apple exports these as `CFNumberRef`-wrapped
    // integers via the AddressBook framework, but every caller just uses them
    // as opaque pointers passed back through
    // ABRecordCopyValue/ABRecordSetValue,
    // which are stubbed. Publishing them as NullPtr is enough to unblock dyld
    // lookups from apps that reference the property constants at load time.
    ("_kABPersonFirstNameProperty", HostConstant::NullPtr),
    ("_kABPersonLastNameProperty", HostConstant::NullPtr),
    ("_kABPersonMiddleNameProperty", HostConstant::NullPtr),
    ("_kABPersonPrefixProperty", HostConstant::NullPtr),
    ("_kABPersonSuffixProperty", HostConstant::NullPtr),
    ("_kABPersonNicknameProperty", HostConstant::NullPtr),
    ("_kABPersonFirstNamePhoneticProperty", HostConstant::NullPtr),
    ("_kABPersonLastNamePhoneticProperty", HostConstant::NullPtr),
    (
        "_kABPersonMiddleNamePhoneticProperty",
        HostConstant::NullPtr,
    ),
    ("_kABPersonOrganizationProperty", HostConstant::NullPtr),
    ("_kABPersonJobTitleProperty", HostConstant::NullPtr),
    ("_kABPersonDepartmentProperty", HostConstant::NullPtr),
    ("_kABPersonEmailProperty", HostConstant::NullPtr),
    ("_kABPersonBirthdayProperty", HostConstant::NullPtr),
    ("_kABPersonNoteProperty", HostConstant::NullPtr),
    ("_kABPersonCreationDateProperty", HostConstant::NullPtr),
    ("_kABPersonModificationDateProperty", HostConstant::NullPtr),
    ("_kABPersonAddressProperty", HostConstant::NullPtr),
    ("_kABPersonDateProperty", HostConstant::NullPtr),
    ("_kABPersonKindProperty", HostConstant::NullPtr),
    ("_kABPersonPhoneProperty", HostConstant::NullPtr),
    ("_kABPersonInstantMessageProperty", HostConstant::NullPtr),
    ("_kABPersonURLProperty", HostConstant::NullPtr),
    ("_kABPersonRelatedNamesProperty", HostConstant::NullPtr),
    ("_kABPersonSocialProfileProperty", HostConstant::NullPtr),
    // -----------------------------------------------------------------
    // ABPerson "generic" labels. Apple ships these as `CFStringRef`
    // constants in `<AddressBook/ABPerson.h>`. The literal value of each
    // is the iOS-canonical underscore-escaped tag (e.g. `_$!<Home>!$_`),
    // which is what `ABMultiValueCopyLabelAtIndex` returns and what
    // `[label isEqualToString:kABHomeLabel]` looks for.
    // <https://developer.apple.com/documentation/addressbook/abperson>.
    // -----------------------------------------------------------------
    ("_kABHomeLabel", HostConstant::NSString("_$!<Home>!$_")),
    ("_kABWorkLabel", HostConstant::NSString("_$!<Work>!$_")),
    ("_kABOtherLabel", HostConstant::NSString("_$!<Other>!$_")),
    // Phone labels.
    (
        "_kABPersonPhoneMobileLabel",
        HostConstant::NSString("_$!<Mobile>!$_"),
    ),
    (
        "_kABPersonPhoneIPhoneLabel",
        HostConstant::NSString("iPhone"),
    ),
    (
        "_kABPersonPhoneMainLabel",
        HostConstant::NSString("_$!<Main>!$_"),
    ),
    (
        "_kABPersonPhoneHomeFAXLabel",
        HostConstant::NSString("_$!<HomeFAX>!$_"),
    ),
    (
        "_kABPersonPhoneWorkFAXLabel",
        HostConstant::NSString("_$!<WorkFAX>!$_"),
    ),
    (
        "_kABPersonPhoneOtherFAXLabel",
        HostConstant::NSString("_$!<OtherFAX>!$_"),
    ),
    (
        "_kABPersonPhonePagerLabel",
        HostConstant::NSString("_$!<Pager>!$_"),
    ),
    // URL / HomePage label.
    (
        "_kABPersonHomePageLabel",
        HostConstant::NSString("_$!<HomePage>!$_"),
    ),
    // Address multi-value dictionary keys. Apple documents these as the
    // exact lowercase tags `Street`, `City`, etc.
    (
        "_kABPersonAddressStreetKey",
        HostConstant::NSString("Street"),
    ),
    ("_kABPersonAddressCityKey", HostConstant::NSString("City")),
    ("_kABPersonAddressStateKey", HostConstant::NSString("State")),
    ("_kABPersonAddressZIPKey", HostConstant::NSString("ZIP")),
    (
        "_kABPersonAddressCountryKey",
        HostConstant::NSString("Country"),
    ),
    (
        "_kABPersonAddressCountryCodeKey",
        HostConstant::NSString("CountryCode"),
    ),
    // Instant-message multi-value dictionary keys.
    (
        "_kABPersonInstantMessageServiceKey",
        HostConstant::NSString("service"),
    ),
    (
        "_kABPersonInstantMessageUsernameKey",
        HostConstant::NSString("username"),
    ),
    // Instant-message service identifiers (a small subset).
    (
        "_kABPersonInstantMessageServiceAIM",
        HostConstant::NSString("AIM"),
    ),
    (
        "_kABPersonInstantMessageServiceICQ",
        HostConstant::NSString("ICQ"),
    ),
    (
        "_kABPersonInstantMessageServiceJabber",
        HostConstant::NSString("Jabber"),
    ),
    (
        "_kABPersonInstantMessageServiceMSN",
        HostConstant::NSString("MSN"),
    ),
    (
        "_kABPersonInstantMessageServiceYahoo",
        HostConstant::NSString("Yahoo"),
    ),
    // Social-profile multi-value dictionary keys.
    (
        "_kABPersonSocialProfileServiceKey",
        HostConstant::NSString("service"),
    ),
    (
        "_kABPersonSocialProfileURLKey",
        HostConstant::NSString("url"),
    ),
    (
        "_kABPersonSocialProfileUsernameKey",
        HostConstant::NSString("username"),
    ),
    (
        "_kABPersonSocialProfileUserIdentifierKey",
        HostConstant::NSString("identifier"),
    ),
    (
        "_kABPersonSocialProfileServiceTwitter",
        HostConstant::NSString("twitter"),
    ),
    (
        "_kABPersonSocialProfileServiceFacebook",
        HostConstant::NSString("facebook"),
    ),
    (
        "_kABPersonSocialProfileServiceFlickr",
        HostConstant::NSString("flickr"),
    ),
    (
        "_kABPersonSocialProfileServiceLinkedIn",
        HostConstant::NSString("linkedin"),
    ),
    (
        "_kABPersonSocialProfileServiceMyspace",
        HostConstant::NSString("myspace"),
    ),
    (
        "_kABPersonSocialProfileServiceSinaWeibo",
        HostConstant::NSString("sinaweibo"),
    ),
    (
        "_kABPersonSocialProfileServiceTencentWeibo",
        HostConstant::NSString("tencentweibo"),
    ),
    (
        "_kABPersonSocialProfileServiceYelp",
        HostConstant::NSString("yelp"),
    ),
    (
        "_kABPersonSocialProfileServiceGameCenter",
        HostConstant::NSString("gamecenter"),
    ),
    // Sources/source-related notification names.
    (
        "_ABAddressBookErrorDomain",
        HostConstant::NSString("ABAddressBookErrorDomain"),
    ),
    ("_kABPersonAlternateBirthdayProperty", HostConstant::NullPtr),
    (
        "_kABPersonAlternateBirthdayCalendarIdentifierKey",
        HostConstant::NSString("calendaridentifier"),
    ),
    (
        "_kABPersonAlternateBirthdayEraKey",
        HostConstant::NSString("era"),
    ),
    (
        "_kABPersonAlternateBirthdayYearKey",
        HostConstant::NSString("year"),
    ),
    (
        "_kABPersonAlternateBirthdayMonthKey",
        HostConstant::NSString("month"),
    ),
    (
        "_kABPersonAlternateBirthdayIsLeapMonthKey",
        HostConstant::NSString("leapmonth"),
    ),
    (
        "_kABPersonAlternateBirthdayDayKey",
        HostConstant::NSString("day"),
    ),
];

pub const DYLIB: HostDylib = HostDylib {
    path: "/System/Library/Frameworks/AddressBook.framework/AddressBook",
    aliases: &[],
    class_exports: &[CLASSES],
    constant_exports: &[CONSTANTS],
    function_exports: &[FUNCTIONS],
};
