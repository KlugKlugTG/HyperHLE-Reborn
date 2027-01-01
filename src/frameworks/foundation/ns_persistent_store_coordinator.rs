/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `NSPersistentStoreCoordinator` and related Core Data classes.
//! These are stubbed — Core Data persistence is not implemented.

use crate::dyld::{ConstantExports, HostConstant};
use crate::frameworks::foundation::ns_string;
use crate::frameworks::foundation::{NSInteger, NSRange, NSUInteger};
use crate::libc::dispatch::{
    call_void_block, dispatch_async, dispatch_get_current_queue, dispatch_get_main_queue,
    dispatch_queue_create, dispatch_queue_t, dispatch_release, dispatch_sync,
};
use crate::mem::{MutPtr, Ptr};
use crate::objc::{
    autorelease, id, msg, msg_class, msg_super, nil, objc_classes, release, retain, Class,
    ClassExports, HostObject, NSZonePtr,
};

// MARK: - NSPersistentStoreCoordinator

#[derive(Default)]
struct NSPersistentStoreCoordinatorHostObject {
    /// `NSManagedObjectModel*`
    managed_object_model: id,
    /// `NSArray<NSPersistentStore*>*`
    persistent_stores: id,
}
impl HostObject for NSPersistentStoreCoordinatorHostObject {}

// MARK: - NSPersistentStore

#[derive(Default)]
struct NSPersistentStoreHostObject {
    /// `NSString*`
    type_: id,
    /// `NSURL*`
    url: id,
    /// `NSDictionary*`
    options: id,
    /// `NSPersistentStoreCoordinator*` — weak
    coordinator: id,
}
impl HostObject for NSPersistentStoreHostObject {}

// MARK: - NSManagedObjectModel

#[derive(Default)]
struct NSManagedObjectModelHostObject {
    /// `NSArray<NSEntityDescription*>*`
    entities: id,
}
impl HostObject for NSManagedObjectModelHostObject {}

// MARK: - NSManagedObjectContext

#[derive(Default)]
struct NSManagedObjectContextHostObject {
    /// `NSPersistentStoreCoordinator*`
    persistent_store_coordinator: id,
    /// `NSManagedObjectContext*` — parent context (weak)
    parent_context: id,
    undo_manager: id,
    merge_policy: id,
    /// `NSMutableArray<NSManagedObject*>*` of the objects inserted into this
    /// context, so a fetch can answer with them. There is no persistent store
    /// yet, so a fetch that returns nothing is what makes a guest believe its
    /// save data is missing — Guitar Hero's Backstage list stays empty because
    /// every fetch comes back as an empty array.
    inserted_objects: id,
    concurrency_type: NSInteger,
    /// Made when the first block needs it.
    queue: dispatch_queue_t,
}
impl HostObject for NSManagedObjectContextHostObject {}

// NSManagedObjectContextConcurrencyType
const NSMainQueueConcurrencyType: NSInteger = 2;

// NSFetchRequestResultType
const NSManagedObjectIDResultType: NSInteger = 1;
const NSDictionaryResultType: NSInteger = 2;
const NSCountResultType: NSInteger = 4;

/// For failure paths only: on success, Cocoa leaves `*error` alone and
/// callers may pass an uninitialized pointer.
fn clear_error_out_parameter(env: &mut crate::Environment, error: MutPtr<id>) {
    if !error.is_null() {
        env.mem.write(error, nil);
    }
}

// MARK: - NSManagedObject

#[derive(Default)]
struct ObjectId {
    permanent: bool,
    entity: id,
}
impl HostObject for ObjectId {}

#[derive(Default)]
struct NSManagedObjectHostObject {
    object_id: id,
    /// `NSEntityDescription*`
    entity: id,
    /// `NSManagedObjectContext*` — weak
    managed_object_context: id,
    /// `NSMutableDictionary<NSString*, id>*` of the attributes the guest set
    /// through KVC. Core Data keeps these in a SQLite store; until there is
    /// one, holding them on the object makes save/fetch round trips inside a
    /// run behave like iOS instead of dropping every value.
    attributes: id,
}
impl HostObject for NSManagedObjectHostObject {}

/// `-name` of an `NSEntityDescription*`, if there is one.
fn entity_name_of(env: &mut crate::Environment, entity: id) -> Option<String> {
    if entity == nil {
        return None;
    }
    let name: id = msg![env; entity name];
    if name == nil {
        return None;
    }
    Some(ns_string::to_rust_string(env, name).into_owned())
}

/// Name of the entity a managed object belongs to.
fn object_entity_name(env: &mut crate::Environment, object: id) -> Option<String> {
    let entity: id = msg![env; object entity];
    entity_name_of(env, entity)
}

/// The entity name a fetch request asks for, from `-entityName` or from the
/// `-entity` description it carries.
fn request_entity_name(env: &mut crate::Environment, request: id) -> Option<String> {
    let name: id = msg![env; request entityName];
    if name != nil {
        return Some(ns_string::to_rust_string(env, name).into_owned());
    }
    let entity: id = msg![env; request entity];
    entity_name_of(env, entity)
}

/// The entity of the context's model, autoreleased if it isn't in there.
///
/// Compiled models aren't read, so a model can lack an entity that the app
/// has. A fresh description keeps its objects usable and correctly named.
/// <https://developer.apple.com/documentation/coredata/nsentitydescription/entity(forname:in:)>
fn entity_named(env: &mut crate::Environment, name: id, context: id) -> id {
    if name == nil || context == nil {
        return nil;
    }
    let coordinator: id = msg![env; context persistentStoreCoordinator];
    let model: id = msg![env; coordinator managedObjectModel];
    let by_name: id = msg![env; model entitiesByName];
    let found: id = msg![env; by_name objectForKey:name];
    if found != nil {
        return found;
    }
    let entity: id = msg_class![env; NSEntityDescription new];
    () = msg![env; entity setName:name];
    autorelease(env, entity)
}

/// The queue for `performBlock:`: the main queue for a context made for it,
/// else the context's own serial one.
/// <https://developer.apple.com/documentation/coredata/nsmanagedobjectcontextconcurrencytype>
fn context_queue(env: &mut crate::Environment, context: id) -> dispatch_queue_t {
    let &NSManagedObjectContextHostObject {
        concurrency_type,
        queue,
        ..
    } = env.objc.borrow(context);
    if concurrency_type == NSMainQueueConcurrencyType {
        return dispatch_get_main_queue(env);
    }
    if !queue.is_null() {
        return queue;
    }
    let queue = dispatch_queue_create(env, Ptr::null(), 0);
    env.objc
        .borrow_mut::<NSManagedObjectContextHostObject>(context)
        .queue = queue;
    queue
}

/// What a fetch returns for the matching objects.
/// <https://developer.apple.com/documentation/coredata/nsfetchrequestresulttype>
fn fetch_result(env: &mut crate::Environment, request: id, objects: id) -> id {
    let result_type: NSInteger = msg![env; request resultType];
    match result_type {
        NSManagedObjectIDResultType => {
            let key = ns_string::get_static_str(env, "objectID");
            msg![env; objects valueForKey:key]
        }
        NSDictionaryResultType => {
            let results: id = msg_class![env; NSMutableArray array];
            let wanted: id = msg![env; request propertiesToFetch];
            let count: NSUInteger = msg![env; objects count];
            for i in 0..count {
                let object: id = msg![env; objects objectAtIndex:i];
                let keys = property_names(env, object, wanted);
                let attributes = env
                    .objc
                    .borrow::<NSManagedObjectHostObject>(object)
                    .attributes;
                let row: id = msg_class![env; NSMutableDictionary dictionary];
                let key_count: NSUInteger = msg![env; keys count];
                for j in 0..key_count {
                    let key: id = msg![env; keys objectAtIndex:j];
                    let value: id = msg![env; attributes objectForKey:key];
                    if value != nil {
                        () = msg![env; row setObject:value forKey:key];
                    }
                }
                () = msg![env; results addObject:row];
            }
            results
        }
        NSCountResultType => {
            let count: NSUInteger = msg![env; objects count];
            let count: id = msg_class![env; NSNumber numberWithUnsignedInteger:count];
            msg_class![env; NSArray arrayWithObject:count]
        }
        _ => objects,
    }
}

/// The names of the properties to fetch, which can be given as names or as
/// descriptions. `nil` means all.
fn property_names(env: &mut crate::Environment, object: id, wanted: id) -> id {
    let wanted_count: NSUInteger = msg![env; wanted count];
    if wanted_count == 0 {
        let attributes = env
            .objc
            .borrow::<NSManagedObjectHostObject>(object)
            .attributes;
        return msg![env; attributes allKeys];
    }
    let names: id = msg_class![env; NSMutableArray array];
    let string_class: Class = msg_class![env; NSString class];
    for i in 0..wanted_count {
        let property: id = msg![env; wanted objectAtIndex:i];
        let is_name: bool = msg![env; property isKindOfClass:string_class];
        let name: id = if is_name {
            property
        } else {
            msg![env; property name]
        };
        if name != nil {
            () = msg![env; names addObject:name];
        }
    }
    names
}

/// Whether `object` is one of our `NSManagedObject`s. Used by the message
/// dispatch fast path to give managed objects their Core Data attribute
/// accessors.
pub fn is_managed_object(env: &mut crate::Environment, object: id) -> bool {
    if object == nil {
        return false;
    }
    env.objc
        .get_host_object(object)
        .map(|host| host.as_any().is::<NSManagedObjectHostObject>())
        .unwrap_or(false)
}

/// Split a Core Data attribute accessor into its key and whether it is a
/// setter. `-setGuitarSkill:` maps to `guitarSkill` (Core Data lowercases the
/// first letter, as KVC does), `-guitarSkill` maps to `guitarSkill`.
pub fn attribute_key_for_accessor(selector_name: &str) -> Option<(String, bool)> {
    if let Some(rest) = selector_name.strip_prefix("set") {
        if let Some(name) = rest.strip_suffix(':') {
            if !name.is_empty() {
                let mut chars = name.chars();
                let first = chars.next().unwrap();
                return Some((format!("{}{}", first.to_lowercase(), chars.as_str()), true));
            }
        }
        return None;
    }
    // Plain getter: no colons, not an obviously non-KVC selector.
    if selector_name.is_empty()
        || selector_name.contains(':')
        || selector_name == "entity"
        || selector_name == "description"
        || selector_name == "debugDescription"
    {
        return None;
    }
    Some((selector_name.to_owned(), false))
}

pub fn attribute_object(env: &mut crate::Environment, object: id, key: &str) -> id {
    let key: id = ns_string::from_rust_string(env, key.to_owned());
    let attributes = env.objc.borrow::<NSManagedObjectHostObject>(object).attributes;
    let value: id = msg![env; attributes objectForKey:key];
    release(env, key);
    value
}

pub fn set_attribute_object(env: &mut crate::Environment, object: id, key: &str, value: id) {
    let key: id = ns_string::from_rust_string(env, key.to_owned());
    let attributes = env.objc.borrow::<NSManagedObjectHostObject>(object).attributes;
    if value == nil {
        () = msg![env; attributes removeObjectForKey:key];
    } else {
        () = msg![env; attributes setObject:value forKey:key];
    }
    release(env, key);
}

// MARK: - NSEntityDescription

#[derive(Default)]
struct NSEntityDescriptionHostObject {
    /// `NSString*`
    name: id,
    /// `NSString*`
    managed_object_class_name: id,
    /// `NSDictionary<NSString*, NSPropertyDescription*>*`
    properties_by_name: id,
}
impl HostObject for NSEntityDescriptionHostObject {}

// MARK: - NSFetchRequest

#[derive(Default)]
struct NSFetchRequestHostObject {
    /// `NSEntityDescription*`
    entity: id,
    /// `NSString*`
    entity_name: id,
    /// `NSPredicate*`
    predicate: id,
    /// `NSArray<NSSortDescriptor*>*`
    sort_descriptors: id,
    fetch_limit: u64,
    fetch_offset: u64,
    fetch_batch_size: u64,
    returns_objects_as_faults: bool,
    includes_subentities: bool,
    /// `NSArray*` of names or `NSPropertyDescription*`
    properties_to_fetch: id,
    result_type: NSInteger,
}
impl HostObject for NSFetchRequestHostObject {}

// MARK: - NSPropertyDescription

#[derive(Default)]
struct NSPropertyDescriptionHostObject {
    /// `NSString*`
    name: id,
    optional: bool,
    transient: bool,
    /// `NSDictionary*`
    user_info: id,
    // Inherited selectors and subclass selectors share one host object.
    /// NSAttributeType (integer enum)
    attribute_type: NSInteger,
    /// `id` default value
    default_value: id,
    allows_external_binary_data_storage: bool,
}
impl HostObject for NSPropertyDescriptionHostObject {}

// Apple Core Data — exported `NSString * const` identifiers used as
// store-type tags, error-domain names, store-option keys, notification
// names, and `userInfo` dictionary keys. The literal values must match
// the system's, because apps compare them with `isEqualToString:` and
// `CFStringCompare()` (e.g. `[type isEqualToString:NSSQLiteStoreType]`
// to pick a SQLite store, or `[error.domain
// isEqualToString:NSSQLiteErrorDomain]` to filter SQL errors).
//
// Reference: Apple Core Data Programming Guide,
// `NSPersistentStoreCoordinator.h` and `NSManagedObjectContext.h`.
pub const CONSTANTS: ConstantExports = &[
    // Store-type identifiers
    ("_NSSQLiteStoreType", HostConstant::NSString("SQLite")),
    ("_NSXMLStoreType", HostConstant::NSString("XML")),
    ("_NSBinaryStoreType", HostConstant::NSString("Binary")),
    ("_NSInMemoryStoreType", HostConstant::NSString("InMemory")),
    // Error domain
    (
        "_NSSQLiteErrorDomain",
        HostConstant::NSString("NSSQLiteErrorDomain"),
    ),
    // NSError userInfo keys
    (
        "_NSDetailedErrorsKey",
        HostConstant::NSString("NSDetailedErrorsKey"),
    ),
    (
        "_NSValidationObjectErrorKey",
        HostConstant::NSString("NSValidationObjectErrorKey"),
    ),
    (
        "_NSValidationKeyErrorKey",
        HostConstant::NSString("NSValidationKeyErrorKey"),
    ),
    (
        "_NSValidationPredicateErrorKey",
        HostConstant::NSString("NSValidationPredicateErrorKey"),
    ),
    (
        "_NSValidationValueErrorKey",
        HostConstant::NSString("NSValidationValueErrorKey"),
    ),
    (
        "_NSAffectedStoresErrorKey",
        HostConstant::NSString("NSAffectedStoresErrorKey"),
    ),
    (
        "_NSAffectedObjectsErrorKey",
        HostConstant::NSString("NSAffectedObjectsErrorKey"),
    ),
    (
        "_NSPersistentStoreSaveConflictsErrorKey",
        HostConstant::NSString("NSPersistentStoreSaveConflictsErrorKey"),
    ),
    // Persistent-store option keys
    (
        "_NSReadOnlyPersistentStoreOption",
        HostConstant::NSString("NSReadOnlyPersistentStoreOption"),
    ),
    (
        "_NSPersistentStoreTimeoutOption",
        HostConstant::NSString("NSPersistentStoreTimeoutOption"),
    ),
    (
        "_NSSQLitePragmasOption",
        HostConstant::NSString("NSSQLitePragmasOption"),
    ),
    (
        "_NSSQLiteAnalyzeOption",
        HostConstant::NSString("NSSQLiteAnalyzeOption"),
    ),
    (
        "_NSSQLiteManualVacuumOption",
        HostConstant::NSString("NSSQLiteManualVacuumOption"),
    ),
    (
        "_NSIgnorePersistentStoreVersioningOption",
        HostConstant::NSString("NSIgnorePersistentStoreVersioningOption"),
    ),
    (
        "_NSMigratePersistentStoresAutomaticallyOption",
        HostConstant::NSString("NSMigratePersistentStoresAutomaticallyOption"),
    ),
    (
        "_NSInferMappingModelAutomaticallyOption",
        HostConstant::NSString("NSInferMappingModelAutomaticallyOption"),
    ),
    (
        "_NSStoreUUIDInMetadataKey",
        HostConstant::NSString("NSStoreUUID"),
    ),
    ("_NSStoreTypeKey", HostConstant::NSString("NSStoreType")),
    (
        "_NSStoreModelVersionHashesKey",
        HostConstant::NSString("NSStoreModelVersionHashes"),
    ),
    (
        "_NSStoreModelVersionIdentifiersKey",
        HostConstant::NSString("NSStoreModelVersionIdentifiers"),
    ),
    (
        "_NSPersistentStoreOSCompatibility",
        HostConstant::NSString("NSPersistentStoreOSCompatibility"),
    ),
    // Merge-policy singletons. On real iOS these are `id`
    // (NSMergePolicy*) constants. We expose unique non-NULL slots so
    // identity comparisons (`policy == NSOverwriteMergePolicy`) work.
    // The stub NSManagedObjectContext accepts any non-NULL id as the
    // mergePolicy.
    ("_NSErrorMergePolicy", HostConstant::NullPtr),
    (
        "_NSMergeByPropertyStoreTrumpMergePolicy",
        HostConstant::NullPtr,
    ),
    (
        "_NSMergeByPropertyObjectTrumpMergePolicy",
        HostConstant::NullPtr,
    ),
    ("_NSOverwriteMergePolicy", HostConstant::NullPtr),
    ("_NSRollbackMergePolicy", HostConstant::NullPtr),
    // Notification names
    (
        "_NSManagedObjectContextDidSaveNotification",
        HostConstant::NSString("NSManagedObjectContextDidSaveNotification"),
    ),
    (
        "_NSManagedObjectContextWillSaveNotification",
        HostConstant::NSString("NSManagedObjectContextWillSaveNotification"),
    ),
    (
        "_NSManagedObjectContextObjectsDidChangeNotification",
        HostConstant::NSString("NSManagedObjectContextObjectsDidChangeNotification"),
    ),
    (
        "_NSPersistentStoreCoordinatorStoresDidChangeNotification",
        HostConstant::NSString("NSPersistentStoreCoordinatorStoresDidChangeNotification"),
    ),
    (
        "_NSPersistentStoreCoordinatorStoresWillChangeNotification",
        HostConstant::NSString("NSPersistentStoreCoordinatorStoresWillChangeNotification"),
    ),
    (
        "_NSPersistentStoreCoordinatorWillRemoveStoreNotification",
        HostConstant::NSString("NSPersistentStoreCoordinatorWillRemoveStoreNotification"),
    ),
    (
        "_NSPersistentStoreDidImportUbiquitousContentChangesNotification",
        HostConstant::NSString("NSPersistentStoreDidImportUbiquitousContentChangesNotification"),
    ),
    // Notification userInfo keys
    ("_NSInsertedObjectsKey", HostConstant::NSString("inserted")),
    ("_NSUpdatedObjectsKey", HostConstant::NSString("updated")),
    ("_NSDeletedObjectsKey", HostConstant::NSString("deleted")),
    (
        "_NSRefreshedObjectsKey",
        HostConstant::NSString("refreshed"),
    ),
    (
        "_NSInvalidatedObjectsKey",
        HostConstant::NSString("invalidated"),
    ),
    (
        "_NSInvalidatedAllObjectsKey",
        HostConstant::NSString("invalidatedAll"),
    ),
    (
        "_NSAddedPersistentStoresKey",
        HostConstant::NSString("NSAddedPersistentStoresKey"),
    ),
    (
        "_NSRemovedPersistentStoresKey",
        HostConstant::NSString("NSRemovedPersistentStoresKey"),
    ),
    (
        "_NSUUIDChangedPersistentStoresKey",
        HostConstant::NSString("NSUUIDChangedPersistentStoresKey"),
    ),
    // Ubiquitous (iCloud) Core Data option keys
    (
        "_NSPersistentStoreUbiquitousContentNameKey",
        HostConstant::NSString("NSPersistentStoreUbiquitousContentNameKey"),
    ),
    (
        "_NSPersistentStoreUbiquitousContentURLKey",
        HostConstant::NSString("NSPersistentStoreUbiquitousContentURLKey"),
    ),
    (
        "_NSPersistentStoreUbiquitousPeerTokenOption",
        HostConstant::NSString("NSPersistentStoreUbiquitousPeerTokenOption"),
    ),
    (
        "_NSPersistentStoreRemoveUbiquitousMetadataOption",
        HostConstant::NSString("NSPersistentStoreRemoveUbiquitousMetadataOption"),
    ),
    (
        "_NSPersistentStoreRebuildFromUbiquitousContentOption",
        HostConstant::NSString("NSPersistentStoreRebuildFromUbiquitousContentOption"),
    ),
];

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

// =========================================================================
// NSPersistentStoreCoordinator
// =========================================================================

@implementation NSPersistentStoreCoordinator: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let stores = msg_class![env; NSMutableArray new];
    let host_object = Box::new(NSPersistentStoreCoordinatorHostObject {
        managed_object_model: nil,
        persistent_stores: stores,
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (id)metadataForPersistentStoreOfType:(id)_store_type // NSString*
                                   URL:(id)_url        // NSURL*
                                 error:(MutPtr<id>)_error {
    clear_error_out_parameter(env, _error);    // NSError**
    log!("NSPersistentStoreCoordinator metadataForPersistentStoreOfType:URL:error: stubbed");
    nil
}

+ (bool)setMetadata:(id)_metadata               // NSDictionary*
    forPersistentStoreOfType:(id)_store_type    // NSString*
                         URL:(id)_url           // NSURL*
                       error:(MutPtr<id>)_error {
    clear_error_out_parameter(env, _error);       // NSError**
    log!("NSPersistentStoreCoordinator setMetadata:forPersistentStoreOfType:URL:error: stubbed");
    false
}

- (id)initWithManagedObjectModel:(id)model { // NSManagedObjectModel*
    retain(env, model);
    env.objc.borrow_mut::<NSPersistentStoreCoordinatorHostObject>(this)
        .managed_object_model = model;
    this
}

- (())dealloc {
    let host = env.objc.borrow::<NSPersistentStoreCoordinatorHostObject>(this);
    let (model, stores) = (host.managed_object_model, host.persistent_stores);
    release(env, model);
    release(env, stores);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)managedObjectModel {
    env.objc.borrow::<NSPersistentStoreCoordinatorHostObject>(this).managed_object_model
}

- (id)persistentStores {
    env.objc.borrow::<NSPersistentStoreCoordinatorHostObject>(this).persistent_stores
}

- (id)persistentStoreForURL:(id)url { // NSURL*
    let stores = env.objc.borrow::<NSPersistentStoreCoordinatorHostObject>(this).persistent_stores;
    let count: u32 = msg![env; stores count];
    for i in 0..count {
        let store: id = msg![env; stores objectAtIndex:i];
        let store_url: id = msg![env; store URL];
        let eq: bool = msg![env; store_url isEqual:url];
        if eq { return store; }
    }
    nil
}

- (id)URLForPersistentStore:(id)store { // NSPersistentStore*
    msg![env; store URL]
}

- (bool)setURL:(id)_url                   // NSURL*
    forPersistentStore:(id)_store {       // NSPersistentStore*
    log!("NSPersistentStoreCoordinator setURL:forPersistentStore: stubbed -> false");
    false
}

- (id)addPersistentStoreWithType:(id)store_type     // NSString*
                   configuration:(id)_configuration // NSString*
                              URL:(id)url            // NSURL*
                          options:(id)options        // NSDictionary*
                            error:(MutPtr<id>)_error {
    let type_str = if store_type != nil {
        ns_string::to_rust_string(env, store_type).into_owned()
    } else {
        "<nil>".to_string()
    };
    log!(
        "NSPersistentStoreCoordinator addPersistentStoreWithType:{} URL:{:?} — stubbed",
        type_str, url
    );

    // Allocate a stub store object.
    let store: id = msg_class![env; NSPersistentStore alloc];
    let store: id = msg![env; store initWithPersistentStoreCoordinator:this
                                                     configurationName:nil
                                                                   URL:url
                                                               options:options];

    let stores = env.objc.borrow::<NSPersistentStoreCoordinatorHostObject>(this).persistent_stores;
    () = msg![env; stores addObject:store];
    release(env, store);

    // Return the store (retained by the array).
    let stores = env.objc.borrow::<NSPersistentStoreCoordinatorHostObject>(this).persistent_stores;
    let count: u32 = msg![env; stores count];
    msg![env; stores objectAtIndex:(count - 1)]
}

- (bool)removePersistentStore:(id)store  // NSPersistentStore*
                        error:(MutPtr<id>)_error {
    let stores = env.objc.borrow::<NSPersistentStoreCoordinatorHostObject>(this).persistent_stores;
    () = msg![env; stores removeObject:store];
    true
}

- (bool)migratePersistentStore:(id)_store  // NSPersistentStore*
                         toURL:(id)_url    // NSURL*
                       options:(id)_opts  // NSDictionary*
                       withType:(id)_type // NSString*
                          error:(MutPtr<id>)_err {
    clear_error_out_parameter(env, _err); // NSError**
    log!("NSPersistentStoreCoordinator migratePersistentStore: stubbed -> false");
    false
}

- (id)metadataForPersistentStore:(id)_store { // NSPersistentStore*
    nil
}

- (())setMetadata:(id)_metadata                 // NSDictionary*
    forPersistentStore:(id)_store {             // NSPersistentStore*
    log!("NSPersistentStoreCoordinator setMetadata:forPersistentStore: stubbed");
}

- (())lock {
    log_dbg!("NSPersistentStoreCoordinator lock: stubbed");
}

- (())unlock {
    log_dbg!("NSPersistentStoreCoordinator unlock: stubbed");
}

- (bool)tryLock {
    true
}

- (id)executeRequest:(id)_request          // NSPersistentStoreRequest*
         withContext:(id)_context          // NSManagedObjectContext*
               error:(MutPtr<id>)_error {
    clear_error_out_parameter(env, _error);         // NSError**
    log!("NSPersistentStoreCoordinator executeRequest:withContext:error: stubbed -> nil");
    nil
}

@end

// =========================================================================
// NSPersistentStore
// =========================================================================

@implementation NSPersistentStore: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(NSPersistentStoreHostObject {
        type_: nil,
        url: nil,
        options: nil,
        coordinator: nil,
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithPersistentStoreCoordinator:(id)coordinator // NSPersistentStoreCoordinator*
                       configurationName:(id)_config     // NSString*
                                     URL:(id)url         // NSURL*
                                 options:(id)options {   // NSDictionary*
    // coordinator is weak — no retain.
    env.objc.borrow_mut::<NSPersistentStoreHostObject>(this).coordinator = coordinator;
    retain(env, url);
    retain(env, options);
    env.objc.borrow_mut::<NSPersistentStoreHostObject>(this).url     = url;
    env.objc.borrow_mut::<NSPersistentStoreHostObject>(this).options = options;
    this
}

- (())dealloc {
    let host = env.objc.borrow::<NSPersistentStoreHostObject>(this);
    let (type_, url, options) = (host.type_, host.url, host.options);
    release(env, type_);
    release(env, url);
    release(env, options);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)URL {
    env.objc.borrow::<NSPersistentStoreHostObject>(this).url
}

- (id)options {
    env.objc.borrow::<NSPersistentStoreHostObject>(this).options
}

- (id)type {
    env.objc.borrow::<NSPersistentStoreHostObject>(this).type_
}

- (id)persistentStoreCoordinator {
    env.objc.borrow::<NSPersistentStoreHostObject>(this).coordinator
}

- (id)identifier {
    nil
}

- (id)configurationName {
    nil
}

- (bool)isReadOnly {
    false
}

- (())setReadOnly:(bool)_value {
    // Stub.
}

- (id)metadata {
    nil
}

- (())setMetadata:(id)_metadata {
    // Stub.
}

- (bool)didAddToPersistentStoreCoordinator:(id)_coordinator {
    true
}

- (())willRemoveFromPersistentStoreCoordinator:(id)_coordinator {
    // Stub.
}

@end

// =========================================================================
// NSManagedObjectModel
// =========================================================================

@implementation NSManagedObjectModel: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let entities = msg_class![env; NSMutableArray new];
    let host_object = Box::new(NSManagedObjectModelHostObject {
        entities,
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (id)mergedModelFromBundles:(id)_bundles { // NSArray<NSBundle*>*
    log!("NSManagedObjectModel mergedModelFromBundles: stubbed -> empty model");
    let model: id = msg_class![env; NSManagedObjectModel new];
    autorelease(env, model)
}

+ (id)modelByMergingModels:(id)_models { // NSArray<NSManagedObjectModel*>*
    log!("NSManagedObjectModel modelByMergingModels: stubbed -> empty model");
    let model: id = msg_class![env; NSManagedObjectModel new];
    autorelease(env, model)
}

- (id)init {
    this
}

- (id)initWithContentsOfURL:(id)_url { // NSURL*
    log!("NSManagedObjectModel initWithContentsOfURL: stubbed -> empty model");
    this
}

- (())dealloc {
    let entities = env.objc.borrow::<NSManagedObjectModelHostObject>(this).entities;
    release(env, entities);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)entities {
    env.objc.borrow::<NSManagedObjectModelHostObject>(this).entities
}

- (())setEntities:(id)entities {
    let old = env.objc.borrow::<NSManagedObjectModelHostObject>(this).entities;
    release(env, old);
    retain(env, entities);
    env.objc.borrow_mut::<NSManagedObjectModelHostObject>(this).entities = entities;
}

- (id)entitiesByName {
    let entities = env.objc.borrow::<NSManagedObjectModelHostObject>(this).entities;
    let dict: id = msg_class![env; NSMutableDictionary new];
    let count: NSUInteger = msg![env; entities count];
    for i in 0..count {
        let entity: id = msg![env; entities objectAtIndex:i];
        let name: id = msg![env; entity name];
        if name != nil {
            () = msg![env; dict setObject:entity forKey:name];
        }
    }
    autorelease(env, dict)
}

- (id)configurations {
    msg_class![env; NSArray new]
}

- (id)entitiesForConfiguration:(id)_configuration {
    msg_class![env; NSArray new]
}

- (bool)isConfiguration:(id)_configuration
    compatibleWithStoreMetadata:(id)_metadata {
    true
}

@end

// =========================================================================
// NSManagedObjectContext
// =========================================================================

@implementation NSManagedObjectContext: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(NSManagedObjectContextHostObject {
        persistent_store_coordinator: nil,
        parent_context: nil,
        undo_manager: nil,
        merge_policy: nil,
        inserted_objects: msg_class![env; NSMutableArray new],
        concurrency_type: 0,
        queue: Ptr::null(),
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)init {
    this
}

- (id)initWithConcurrencyType:(NSInteger)concurrency_type {
    env.objc.borrow_mut::<NSManagedObjectContextHostObject>(this).concurrency_type =
        concurrency_type;
    this
}

- (())dealloc {
    let (psc, undo, objects, queue) = {
        let host = env.objc.borrow::<NSManagedObjectContextHostObject>(this);
        (
            host.persistent_store_coordinator,
            host.undo_manager,
            host.inserted_objects,
            host.queue,
        )
    };
    if !queue.is_null() {
        dispatch_release(env, queue);
    }
    release(env, psc);
    release(env, undo);
    release(env, objects);
    // parent_context and merge_policy are weak / unretained
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)persistentStoreCoordinator {
    let host = env.objc.borrow::<NSManagedObjectContextHostObject>(this);
    if host.persistent_store_coordinator != nil || host.parent_context == nil {
        return host.persistent_store_coordinator;
    }
    // A child context has the coordinator of its parent.
    let parent = host.parent_context;
    msg![env; parent persistentStoreCoordinator]
}

- (())setPersistentStoreCoordinator:(id)coordinator {
    let old = env.objc.borrow::<NSManagedObjectContextHostObject>(this)
        .persistent_store_coordinator;
    release(env, old);
    retain(env, coordinator);
    env.objc.borrow_mut::<NSManagedObjectContextHostObject>(this)
        .persistent_store_coordinator = coordinator;
}

- (id)parentContext {
    env.objc.borrow::<NSManagedObjectContextHostObject>(this).parent_context
}

- (())setParentContext:(id)ctx {
    // Weak — no retain.
    env.objc.borrow_mut::<NSManagedObjectContextHostObject>(this).parent_context = ctx;
}

- (id)undoManager {
    env.objc.borrow::<NSManagedObjectContextHostObject>(this).undo_manager
}

- (())setUndoManager:(id)undo_manager {
    let old = env.objc.borrow::<NSManagedObjectContextHostObject>(this).undo_manager;
    release(env, old);
    retain(env, undo_manager);
    env.objc.borrow_mut::<NSManagedObjectContextHostObject>(this).undo_manager = undo_manager;
}

- (id)mergePolicy {
    env.objc.borrow::<NSManagedObjectContextHostObject>(this).merge_policy
}

- (())setMergePolicy:(id)policy {
    // Weak — no retain.
    env.objc.borrow_mut::<NSManagedObjectContextHostObject>(this).merge_policy = policy;
}

- (bool)hasChanges {
    false
}

- (bool)save:(MutPtr<id>)_error {
    let objects = env.objc.borrow::<NSManagedObjectContextHostObject>(this).inserted_objects;
    msg![env; this obtainPermanentIDsForObjects:objects error:_error]
}

- (())reset {
    let objects = env.objc.borrow::<NSManagedObjectContextHostObject>(this).inserted_objects;
    () = msg![env; objects removeAllObjects];
}

- (())rollback {
    log!("NSManagedObjectContext rollback: stubbed");
}

- (())undo {
    log!("NSManagedObjectContext undo: stubbed");
}

- (())redo {
    log!("NSManagedObjectContext redo: stubbed");
}

- (id)executeFetchRequest:(id)request // NSFetchRequest*
                    error:(MutPtr<id>)_error {
    // Answer from the objects the guest inserted instead of always saying the
    // store is empty. Guitar Hero stores its unlock/progress rows this way and
    // its Backstage list reads them back with a fetch.
    clear_error_out_parameter(env, _error); // NSError**
    let objects = env.objc.borrow::<NSManagedObjectContextHostObject>(this).inserted_objects;
    let count: NSUInteger = msg![env; objects count];
    // Keep only objects whose entity matches the request's. A request with no
    // entity (or one the model doesn't describe) gets everything, which is
    // what Core Data does for a nil entity.
    let requested_entity_name = request_entity_name(env, request);
    let results: id = msg_class![env; NSMutableArray new];
    for i in 0..count {
        let object: id = msg![env; objects objectAtIndex:i];
        let matches = match &requested_entity_name {
            Some(name) => object_entity_name(env, object).as_deref() == Some(name.as_str()),
            None => true,
        };
        if matches {
            () = msg![env; results addObject:object];
        }
    }
    autorelease(env, results);
    let predicate: id = msg![env; request predicate];
    if predicate != nil {
        () = msg![env; results filterUsingPredicate:predicate];
    }
    let sort_descriptors: id = msg![env; request sortDescriptors];
    if sort_descriptors != nil {
        () = msg![env; results sortUsingDescriptors:sort_descriptors];
    }
    let count: NSUInteger = msg![env; results count];
    let offset: NSUInteger = msg![env; request fetchOffset];
    let limit: NSUInteger = msg![env; request fetchLimit];
    let location = offset.min(count);
    let mut length = count - location;
    // A limit of zero means no limit.
    if limit != 0 {
        length = length.min(limit);
    }
    let results: id = msg![env; results subarrayWithRange:(NSRange { location, length })];
    fetch_result(env, request, results)
}

- (NSUInteger)countForFetchRequest:(id)request // NSFetchRequest*
                              error:(MutPtr<id>)_error {
    clear_error_out_parameter(env, _error); // NSError**
    let results: id = msg![env; this executeFetchRequest:request error:_error];
    let result_type: NSInteger = msg![env; request resultType];
    if result_type == NSCountResultType {
        let count: id = msg![env; results objectAtIndex:0u32];
        return msg![env; count unsignedIntegerValue];
    }
    msg![env; results count]
}

// In-memory stores only resolve IDs within the owning context.
// https://developer.apple.com/documentation/coredata/nsmanagedobjectcontext/obtainpermanentids(for:)
- (bool)obtainPermanentIDsForObjects:(id)objects error:(MutPtr<id>)error {
    clear_error_out_parameter(env, error);
    let count: NSUInteger = msg![env; objects count];
    let mut ids = Vec::new();
    for i in 0..count {
        let object: id = msg![env; objects objectAtIndex:i];
        if !is_managed_object(env, object) {
            return false;
        }
        let host = env.objc.borrow::<NSManagedObjectHostObject>(object);
        if host.managed_object_context != this {
            return false;
        }
        ids.push(host.object_id);
    }
    for object_id in ids {
        env.objc.borrow_mut::<ObjectId>(object_id).permanent = true;
    }
    true
}

- (id)existingObjectWithID:(id)object_id error:(MutPtr<id>)error {
    clear_error_out_parameter(env, error);
    msg![env; this objectRegisteredForID:object_id]
}

- (id)objectWithID:(id)object_id {
    msg![env; this objectRegisteredForID:object_id]
}

- (id)objectRegisteredForID:(id)object_id {
    let objects = env.objc.borrow::<NSManagedObjectContextHostObject>(this).inserted_objects;
    let count: NSUInteger = msg![env; objects count];
    for i in 0..count {
        let object: id = msg![env; objects objectAtIndex:i];
        let candidate: id = msg![env; object objectID];
        if candidate == object_id && candidate != nil {
            return object;
        }
    }
    nil
}

- (())insertObject:(id)object { // NSManagedObject*
    // Keep the object so `-executeFetchRequest:error:` can return it. This is
    // the whole of the "store" for now: objects live as long as the context.
    let objects = env.objc.borrow::<NSManagedObjectContextHostObject>(this).inserted_objects;
    if is_managed_object(env, object) {
        env.objc.borrow_mut::<NSManagedObjectHostObject>(object).managed_object_context = this;
    }
    () = msg![env; objects addObject:object];
}

- (())deleteObject:(id)object { // NSManagedObject*
    let objects = env.objc.borrow::<NSManagedObjectContextHostObject>(this).inserted_objects;
    () = msg![env; objects removeObject:object];
}

- (())refreshObject:(id)_object mergeChanges:(bool)_merge {
    log!("NSManagedObjectContext refreshObject:mergeChanges: stubbed");
}

- (())processPendingChanges {
    log_dbg!("NSManagedObjectContext processPendingChanges: stubbed");
}

- (())mergeChangesFromContextDidSaveNotification:(id)_notification {
    log!("NSManagedObjectContext mergeChangesFromContextDidSaveNotification: stubbed");
}

- (())setMergeChangesFromContextDidSaveNotificationOnMain:(bool)_value {
    // Stub.
}

// https://developer.apple.com/documentation/coredata/nsmanagedobjectcontext/perform(_:)
- (())performBlock:(id)block {
    let queue = context_queue(env, this);
    dispatch_async(env, queue, block.cast());
}

// "This method may safely be called reentrantly", so a call from one of the
// context's own blocks can't wait for the queue.
// https://developer.apple.com/documentation/coredata/nsmanagedobjectcontext/performandwait(_:)
- (())performBlockAndWait:(id)block {
    let queue = context_queue(env, this);
    if dispatch_get_current_queue(env) == queue {
        call_void_block(env, block.cast());
    } else {
        dispatch_sync(env, queue, block.cast());
    }
}

- (id)registeredObjects {
    msg_class![env; NSSet new]
}

- (id)insertedObjects {
    msg_class![env; NSSet new]
}

- (id)updatedObjects {
    msg_class![env; NSSet new]
}

- (id)deletedObjects {
    msg_class![env; NSSet new]
}

@end

// =========================================================================
// NSManagedObject
// =========================================================================

@implementation NSManagedObjectID: NSObject
- (bool)isTemporaryID {
    !env.objc.borrow::<ObjectId>(this).permanent
}
- (id)entity {
    env.objc.borrow::<ObjectId>(this).entity
}
- (id)copyWithZone:(NSZonePtr)_zone {
    retain(env, this);
    this
}
- (())dealloc {
    let entity = env.objc.borrow::<ObjectId>(this).entity;
    release(env, entity);
    env.objc.dealloc_object(this, &mut env.mem)
}
@end

@implementation NSManagedObject: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let class = env.objc.get_known_class("NSManagedObjectID", &mut env.mem);
    let object_id = env.objc.alloc_object(class, Box::<ObjectId>::default(), &mut env.mem);
    let host_object = Box::new(NSManagedObjectHostObject {
        object_id,
        entity: nil,
        managed_object_context: nil,
        attributes: msg_class![env; NSMutableDictionary new],
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithEntity:(id)entity                        // NSEntityDescription*
insertIntoManagedObjectContext:(id)context {           // NSManagedObjectContext*
    retain(env, entity);
    env.objc.borrow_mut::<NSManagedObjectHostObject>(this).entity = entity;
    let object_id = env.objc.borrow::<NSManagedObjectHostObject>(this).object_id;
    retain(env, entity);
    env.objc.borrow_mut::<ObjectId>(object_id).entity = entity;
    // context is weak.
    env.objc.borrow_mut::<NSManagedObjectHostObject>(this).managed_object_context = context;
    if context != nil {
        () = msg![env; context insertObject:this];
    }
    this
}

- (())dealloc {
    let object_id = env.objc.borrow::<NSManagedObjectHostObject>(this).object_id;
    release(env, object_id);
    let (entity, attributes) = {
        let host = env.objc.borrow::<NSManagedObjectHostObject>(this);
        (host.entity, host.attributes)
    };
    release(env, entity);
    release(env, attributes);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)entity {
    env.objc.borrow::<NSManagedObjectHostObject>(this).entity
}

- (id)managedObjectContext {
    env.objc.borrow::<NSManagedObjectHostObject>(this).managed_object_context
}

- (id)objectID {
    env.objc.borrow::<NSManagedObjectHostObject>(this).object_id
}

- (bool)isInserted   { true  }
- (bool)isUpdated    { false }
- (bool)isDeleted    { false }
- (bool)isFault      { false }
- (bool)hasChanges   { false }

- (id)valueForKey:(id)key {
    let attributes = env.objc.borrow::<NSManagedObjectHostObject>(this).attributes;
    let value: id = msg![env; attributes objectForKey:key];
    if value != nil {
        return value;
    }
    // Attributes that were never set are nil, unless the model has a default.
    let entity = env.objc.borrow::<NSManagedObjectHostObject>(this).entity;
    let properties: id = msg![env; entity propertiesByName];
    let property: id = msg![env; properties objectForKey:key];
    if property != nil {
        let class: Class = msg_class![env; NSAttributeDescription class];
        return if msg![env; property isKindOfClass:class] {
            msg![env; property defaultValue]
        } else {
            nil
        };
    }
    // Other keys, such as "objectID", are ordinary properties of the class.
    // Without the compiled model, an unknown key can also be an attribute.
    let name = ns_string::to_rust_string(env, key).into_owned();
    match env.objc.lookup_selector(&name) {
        Some(sel) if env.objc.object_has_method(&env.mem, this, sel) => {
            msg_super![env; this valueForKey:key]
        }
        _ => nil,
    }
}

- (())setValue:(id)value forKey:(id)key {
    let attributes = env.objc.borrow::<NSManagedObjectHostObject>(this).attributes;
    if value == nil {
        () = msg![env; attributes removeObjectForKey:key];
    } else {
        () = msg![env; attributes setObject:value forKey:key];
    }
}

- (())willAccessValueForKey:(id)_key  {}
- (())didAccessValueForKey:(id)_key   {}
- (())willChangeValueForKey:(id)_key  {}
- (())didChangeValueForKey:(id)_key   {}

- (id)primitiveValueForKey:(id)key {
    msg![env; this valueForKey:key]
}
- (())setPrimitiveValue:(id)value forKey:(id)key {
    () = msg![env; this setValue:value forKey:key];
}

- (id)changedValues         { msg_class![env; NSDictionary new] }
- (id)changedValuesForCurrentEvent { msg_class![env; NSDictionary new] }
- (id)committedValuesForKeys:(id)_keys { msg_class![env; NSDictionary new] }

- (())validateForInsert:(id)_error {}
- (())validateForUpdate:(id)_error {}
- (())validateForDelete:(id)_error {}
- (())awakeFromInsert {}
- (())awakeFromFetch  {}
- (())prepareForDeletion {}
- (())willSave  {}
- (())didSave   {}
- (())willTurnIntoFault {}
- (())didTurnIntoFault  {}

@end

// =========================================================================
// NSEntityDescription
// =========================================================================

@implementation NSEntityDescription: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let props = msg_class![env; NSMutableDictionary new];
    let host_object = Box::new(NSEntityDescriptionHostObject {
        name: nil,
        managed_object_class_name: nil,
        properties_by_name: props,
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (id)entityForName:(id)name                        // NSString*
    inManagedObjectContext:(id)context {             // NSManagedObjectContext*
    entity_named(env, name, context)
}

+ (id)insertNewObjectForEntityForName:(id)name     // NSString*
             inManagedObjectContext:(id)context {  // NSManagedObjectContext*
    // Returning nil here used to make guests give up on their save data: they
    // insert rows during launch and treat a nil object as a fatal data-layer
    // error, so the rows they wanted to read back never existed.
    let entity = entity_named(env, name, context);
    let object: id = msg_class![env; NSManagedObject alloc];
    let object: id = msg![env; object initWithEntity:entity
                     insertIntoManagedObjectContext:context];
    autorelease(env, object)
}

- (())dealloc {
    let host = env.objc.borrow::<NSEntityDescriptionHostObject>(this);
    let (name, class_name, props) = (
        host.name, host.managed_object_class_name, host.properties_by_name
    );
    release(env, name);
    release(env, class_name);
    release(env, props);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)name {
    env.objc.borrow::<NSEntityDescriptionHostObject>(this).name
}

- (())setName:(id)name {
    let old = env.objc.borrow::<NSEntityDescriptionHostObject>(this).name;
    release(env, old);
    retain(env, name);
    env.objc.borrow_mut::<NSEntityDescriptionHostObject>(this).name = name;
}

- (id)managedObjectClassName {
    env.objc.borrow::<NSEntityDescriptionHostObject>(this).managed_object_class_name
}

- (())setManagedObjectClassName:(id)name {
    let old = env.objc.borrow::<NSEntityDescriptionHostObject>(this).managed_object_class_name;
    release(env, old);
    retain(env, name);
    env.objc.borrow_mut::<NSEntityDescriptionHostObject>(this).managed_object_class_name = name;
}

- (id)propertiesByName {
    env.objc.borrow::<NSEntityDescriptionHostObject>(this).properties_by_name
}

- (id)properties {
    let props = env.objc.borrow::<NSEntityDescriptionHostObject>(this).properties_by_name;
    msg![env; props allValues]
}

- (())setProperties:(id)properties {
    let dict: id = msg_class![env; NSMutableDictionary new];
    let count: NSUInteger = msg![env; properties count];
    for i in 0..count {
        let property: id = msg![env; properties objectAtIndex:i];
        let name: id = msg![env; property name];
        if name != nil {
            () = msg![env; dict setObject:property forKey:name];
        }
    }
    let host = env.objc.borrow_mut::<NSEntityDescriptionHostObject>(this);
    let old = std::mem::replace(&mut host.properties_by_name, dict);
    release(env, old);
}

- (id)subentities   { msg_class![env; NSArray new] }
- (id)subentitiesByName { msg_class![env; NSDictionary new] }
- (id)superentity   { nil }
- (bool)isAbstract  { false }
- (id)userInfo      { nil }

@end

// =========================================================================
// NSFetchRequest
// =========================================================================

@implementation NSFetchRequest: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(NSFetchRequestHostObject {
        entity: nil,
        entity_name: nil,
        predicate: nil,
        sort_descriptors: nil,
        fetch_limit: 0,
        fetch_offset: 0,
        fetch_batch_size: 0,
        returns_objects_as_faults: true,
        includes_subentities: true,
        properties_to_fetch: nil,
        result_type: 0,
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (id)fetchRequestWithEntityName:(id)name { // NSString*
    let req: id = msg_class![env; NSFetchRequest alloc];
    let req: id = msg![env; req initWithEntityName:name];
    autorelease(env, req)
}

- (id)initWithEntityName:(id)name { // NSString*
    retain(env, name);
    env.objc.borrow_mut::<NSFetchRequestHostObject>(this).entity_name = name;
    this
}

- (())dealloc {
    let host = env.objc.borrow::<NSFetchRequestHostObject>(this);
    let (entity, entity_name, predicate, sort, properties) = (
        host.entity, host.entity_name, host.predicate, host.sort_descriptors,
        host.properties_to_fetch
    );
    release(env, properties);
    release(env, entity);
    release(env, entity_name);
    release(env, predicate);
    release(env, sort);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)entity {
    env.objc.borrow::<NSFetchRequestHostObject>(this).entity
}

- (())setEntity:(id)entity {
    let old = env.objc.borrow::<NSFetchRequestHostObject>(this).entity;
    release(env, old);
    retain(env, entity);
    env.objc.borrow_mut::<NSFetchRequestHostObject>(this).entity = entity;
}

- (id)entityName {
    env.objc.borrow::<NSFetchRequestHostObject>(this).entity_name
}

- (id)predicate {
    env.objc.borrow::<NSFetchRequestHostObject>(this).predicate
}

- (())setPredicate:(id)predicate {
    let old = env.objc.borrow::<NSFetchRequestHostObject>(this).predicate;
    release(env, old);
    retain(env, predicate);
    env.objc.borrow_mut::<NSFetchRequestHostObject>(this).predicate = predicate;
}

- (id)sortDescriptors {
    env.objc.borrow::<NSFetchRequestHostObject>(this).sort_descriptors
}

- (())setSortDescriptors:(id)descs {
    let old = env.objc.borrow::<NSFetchRequestHostObject>(this).sort_descriptors;
    release(env, old);
    retain(env, descs);
    env.objc.borrow_mut::<NSFetchRequestHostObject>(this).sort_descriptors = descs;
}

- (NSUInteger)fetchLimit {
    env.objc.borrow::<NSFetchRequestHostObject>(this).fetch_limit as NSUInteger
}

- (())setFetchLimit:(NSUInteger)limit {
    env.objc.borrow_mut::<NSFetchRequestHostObject>(this).fetch_limit = limit as u64;
}

- (NSUInteger)fetchOffset {
    env.objc.borrow::<NSFetchRequestHostObject>(this).fetch_offset as NSUInteger
}

- (())setFetchOffset:(NSUInteger)offset {
    env.objc.borrow_mut::<NSFetchRequestHostObject>(this).fetch_offset = offset as u64;
}

- (NSUInteger)fetchBatchSize {
    env.objc.borrow::<NSFetchRequestHostObject>(this).fetch_batch_size as NSUInteger
}

- (())setFetchBatchSize:(NSUInteger)size {
    env.objc.borrow_mut::<NSFetchRequestHostObject>(this).fetch_batch_size = size as u64;
}

- (bool)returnsObjectsAsFaults {
    env.objc.borrow::<NSFetchRequestHostObject>(this).returns_objects_as_faults
}

- (())setReturnsObjectsAsFaults:(bool)value {
    env.objc.borrow_mut::<NSFetchRequestHostObject>(this).returns_objects_as_faults = value;
}

- (bool)includesSubentities {
    env.objc.borrow::<NSFetchRequestHostObject>(this).includes_subentities
}

- (())setIncludesSubentities:(bool)value {
    env.objc.borrow_mut::<NSFetchRequestHostObject>(this).includes_subentities = value;
}

- (bool)includesPendingChanges    { true  }
- (())setIncludesPendingChanges:(bool)_v {}

- (bool)returnsDistinctResults    { false }
- (())setReturnsDistinctResults:(bool)_v {}

- (id)propertiesToFetch {
    env.objc.borrow::<NSFetchRequestHostObject>(this).properties_to_fetch
}
- (())setPropertiesToFetch:(id)properties { // NSArray*
    let properties: id = msg![env; properties copy];
    let host = env.objc.borrow_mut::<NSFetchRequestHostObject>(this);
    let old = std::mem::replace(&mut host.properties_to_fetch, properties);
    release(env, old);
}

- (id)propertiesToGroupBy         { nil }
- (())setPropertiesToGroupBy:(id)_v {}

- (id)havingPredicate             { nil }
- (())setHavingPredicate:(id)_v   {}

- (NSInteger)resultType {
    env.objc.borrow::<NSFetchRequestHostObject>(this).result_type
}
- (())setResultType:(NSInteger)value {
    env.objc.borrow_mut::<NSFetchRequestHostObject>(this).result_type = value;
}

@end

// =========================================================================
// NSPropertyDescription (abstract base for NSAttributeDescription,
// NSRelationshipDescription, NSFetchedPropertyDescription)
// =========================================================================

@implementation NSPropertyDescription: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(NSPropertyDescriptionHostObject {
        name: nil,
        optional: true,
        ..Default::default()
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (())dealloc {
    let host = env.objc.borrow::<NSPropertyDescriptionHostObject>(this);
    let (name, user_info, value) = (host.name, host.user_info, host.default_value);
    release(env, value);
    release(env, name);
    release(env, user_info);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)name {
    env.objc.borrow::<NSPropertyDescriptionHostObject>(this).name
}

- (())setName:(id)name {
    let old = env.objc.borrow::<NSPropertyDescriptionHostObject>(this).name;
    release(env, old);
    retain(env, name);
    env.objc.borrow_mut::<NSPropertyDescriptionHostObject>(this).name = name;
}

- (bool)isOptional {
    env.objc.borrow::<NSPropertyDescriptionHostObject>(this).optional
}

- (())setOptional:(bool)optional {
    env.objc.borrow_mut::<NSPropertyDescriptionHostObject>(this).optional = optional;
}

- (bool)isTransient {
    env.objc.borrow::<NSPropertyDescriptionHostObject>(this).transient
}

- (())setTransient:(bool)transient {
    env.objc.borrow_mut::<NSPropertyDescriptionHostObject>(this).transient = transient;
}

- (id)userInfo {
    env.objc.borrow::<NSPropertyDescriptionHostObject>(this).user_info
}

- (())setUserInfo:(id)info {
    let old = env.objc.borrow::<NSPropertyDescriptionHostObject>(this).user_info;
    release(env, old);
    retain(env, info);
    env.objc.borrow_mut::<NSPropertyDescriptionHostObject>(this).user_info = info;
}

- (id)entity { nil }
- (id)validationPredicates { msg_class![env; NSArray new] }
- (id)validationWarnings { msg_class![env; NSArray new] }
- (bool)isIndexed { false }
- (())setIndexed:(bool)_v {}
- (bool)isIndexedBySpotlight { false }
- (())setIndexedBySpotlight:(bool)_v {}
- (bool)isStoredInExternalRecord { false }
- (())setStoredInExternalRecord:(bool)_v {}

@end

// =========================================================================
// NSAttributeDescription
// Per Apple: <https://developer.apple.com/documentation/coredata/nsattributedescription>
// Describes a Core Data entity attribute (its type, default value, etc.).
// =========================================================================

@implementation NSAttributeDescription: NSPropertyDescription

- (NSInteger)attributeType {
    env.objc.borrow::<NSPropertyDescriptionHostObject>(this).attribute_type
}

- (())setAttributeType:(NSInteger)attr_type {
    env.objc.borrow_mut::<NSPropertyDescriptionHostObject>(this).attribute_type = attr_type;
}

- (id)defaultValue {
    env.objc.borrow::<NSPropertyDescriptionHostObject>(this).default_value
}

- (())setDefaultValue:(id)value {
    let old = env.objc.borrow::<NSPropertyDescriptionHostObject>(this).default_value;
    release(env, old);
    retain(env, value);
    env.objc.borrow_mut::<NSPropertyDescriptionHostObject>(this).default_value = value;
}

- (id)attributeValueClassName { nil }
- (())setAttributeValueClassName:(id)_name {}

- (id)valueTransformerName { nil }
- (())setValueTransformerName:(id)_name {}

- (bool)allowsExternalBinaryDataStorage {
    env.objc.borrow::<NSPropertyDescriptionHostObject>(this).allows_external_binary_data_storage
}

- (())setAllowsExternalBinaryDataStorage:(bool)value {
    env.objc.borrow_mut::<NSPropertyDescriptionHostObject>(this).allows_external_binary_data_storage = value;
}

@end

// =========================================================================
// NSRelationshipDescription
// =========================================================================

@implementation NSRelationshipDescription: NSPropertyDescription

- (id)destinationEntity { nil }
- (())setDestinationEntity:(id)_entity {}
- (id)inverseRelationship { nil }
- (())setInverseRelationship:(id)_rel {}
- (NSInteger)deleteRule { 0 } // NSNoActionDeleteRule
- (())setDeleteRule:(NSInteger)_rule {}
- (bool)isToMany { false }
- (NSUInteger)maxCount { 0 }
- (())setMaxCount:(NSUInteger)_count {}
- (NSUInteger)minCount { 0 }
- (())setMinCount:(NSUInteger)_count {}
- (bool)isOrdered { false }
- (())setOrdered:(bool)_v {}

@end

};
