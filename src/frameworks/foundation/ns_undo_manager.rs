/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `NSUndoManager`.
//!
//! Resources:
//! - Apple's [Undo Architecture](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/UndoArchitecture/UndoArchitecture.html)
//! - Apple's [class reference](https://developer.apple.com/documentation/foundation/undomanager)

use super::ns_string::{from_rust_string, get_static_str, to_rust_string};
use super::{NSInteger, NSUInteger};
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, objc_exception_throw, release, retain,
    ClassExports, HostObject, NSZonePtr, SEL,
};
use crate::Environment;

/// A message that undoes (or redoes) something.
struct Operation {
    /// Weak reference: apps have to call `removeAllActionsWithTarget:`.
    target: id,
    /// Strong reference to an `NSInvocation` with retained arguments, but
    /// without a target.
    invocation: id,
}

/// What a single `undo` undoes. Operations of nested groups are part of the
/// outermost group, because only that can be undone.
#[derive(Default)]
struct Group {
    operations: Vec<Operation>,
    /// `NSString*`
    action_name: id,
}

#[derive(Copy, Clone, Default, Debug, PartialEq, Eq)]
enum Direction {
    #[default]
    Normal,
    Undoing,
    Redoing,
}

#[derive(Default)]
struct NSUndoManagerHostObject {
    undo_stack: Vec<Group>,
    redo_stack: Vec<Group>,
    open_group: Group,
    grouping_level: NSInteger,
    direction: Direction,
    disable_count: u32,
    levels_of_undo: NSUInteger,
    groups_by_event: bool,
}
impl HostObject for NSUndoManagerHostObject {}

/// What `prepareWithInvocationTarget:` returns: it records the next message.
#[derive(Default)]
struct ProxyHostObject {
    manager: id,
    target: id,
}
impl HostObject for ProxyHostObject {}

fn host(env: &mut Environment, manager: id) -> &mut NSUndoManagerHostObject {
    env.objc.borrow_mut(manager)
}

fn post(env: &mut Environment, manager: id, name: &'static str) {
    let name: id = get_static_str(env, name);
    let center: id = msg_class![env; NSNotificationCenter defaultCenter];
    () = msg![env; center postNotificationName:name object:manager];
}

fn raise(env: &mut Environment, reason: &'static str) {
    let name = get_static_str(env, "NSInternalInconsistencyException");
    let reason = get_static_str(env, reason);
    let exception: id =
        msg_class![env; NSException exceptionWithName:name reason:reason userInfo:nil];
    objc_exception_throw(env, exception);
}

fn release_group(env: &mut Environment, group: Group) {
    for operation in group.operations {
        release(env, operation.invocation);
    }
    release(env, group.action_name);
}

fn release_groups(env: &mut Environment, groups: Vec<Group>) {
    for group in groups {
        release_group(env, group);
    }
}

fn open_group(env: &mut Environment, manager: id) {
    post(env, manager, "NSUndoManagerCheckpointNotification");
    host(env, manager).grouping_level += 1;
    post(env, manager, "NSUndoManagerDidOpenUndoGroupNotification");
}

/// With `groupsByEvent`, everything during one pass of the run loop is one
/// group.
fn open_event_group_if_needed(env: &mut Environment, manager: id) {
    let state = host(env, manager);
    if state.grouping_level == 0 && state.groups_by_event && state.direction == Direction::Normal {
        open_group(env, manager);
        let selector = env
            .objc
            .register_host_selector("_touchHLE_closeEventGroup".to_string(), &mut env.mem);
        () = msg![env; manager performSelector:selector withObject:nil afterDelay:0.0f64];
    }
}

/// Close the outermost group and put it on the stack it belongs to.
fn close_outermost_group(env: &mut Environment, manager: id) {
    let state = host(env, manager);
    let group = std::mem::take(&mut state.open_group);
    if group.operations.is_empty() {
        release_group(env, group);
        return;
    }
    let limit = match state.levels_of_undo {
        0 => usize::MAX,
        limit => limit as usize,
    };
    let stack = if state.direction == Direction::Undoing {
        &mut state.redo_stack
    } else {
        &mut state.undo_stack
    };
    stack.push(group);
    let excess = stack.len().saturating_sub(limit);
    let discarded = stack.drain(..excess).collect();
    release_groups(env, discarded);
}

fn register(env: &mut Environment, manager: id, target: id, invocation: id) {
    if host(env, manager).disable_count > 0 {
        return;
    }
    open_event_group_if_needed(env, manager);
    if host(env, manager).grouping_level == 0 {
        raise(env, "must begin a group before registering undo");
        return;
    }
    () = msg![env; invocation setTarget:nil];
    () = msg![env; invocation retainArguments];
    retain(env, invocation);
    let state = host(env, manager);
    state
        .open_group
        .operations
        .push(Operation { target, invocation });
    if state.direction == Direction::Normal {
        let discarded = std::mem::take(&mut state.redo_stack);
        release_groups(env, discarded);
    }
}

/// The messages sent for undoing register the operations for redoing, and the
/// other way around.
fn undo_or_redo(env: &mut Environment, manager: id, direction: Direction) {
    let state = host(env, manager);
    let stack = match direction {
        Direction::Undoing => &mut state.undo_stack,
        _ => &mut state.redo_stack,
    };
    let Some(group) = stack.pop() else {
        return;
    };
    let previous = std::mem::replace(&mut state.direction, direction);
    let (will, did) = match direction {
        Direction::Undoing => (
            "NSUndoManagerWillUndoChangeNotification",
            "NSUndoManagerDidUndoChangeNotification",
        ),
        _ => (
            "NSUndoManagerWillRedoChangeNotification",
            "NSUndoManagerDidRedoChangeNotification",
        ),
    };
    retain(env, manager);
    post(env, manager, will);
    open_group(env, manager);
    if group.action_name != nil {
        () = msg![env; manager setActionName:(group.action_name)];
    }
    for operation in group.operations.iter().rev() {
        let &Operation { target, invocation } = operation;
        () = msg![env; invocation invokeWithTarget:target];
    }
    release_group(env, group);
    () = msg![env; manager endUndoGrouping];
    host(env, manager).direction = previous;
    post(env, manager, did);
    release(env, manager);
}

/// Name of the action that would be undone or redone, or nil if there is none.
fn action_name(env: &mut Environment, manager: id, direction: Direction) -> Option<id> {
    let state = host(env, manager);
    let group = match direction {
        Direction::Redoing => state.redo_stack.last(),
        _ if !state.open_group.operations.is_empty() => Some(&state.open_group),
        _ => state.undo_stack.last(),
    }?;
    Some(group.action_name)
}

fn menu_item_title(env: &mut Environment, verb: &str, action_name: id) -> id {
    let name = if action_name == nil {
        String::new()
    } else {
        to_rust_string(env, action_name).to_string()
    };
    let title = from_rust_string(env, format!("{verb} {name}").trim_end().to_string());
    autorelease(env, title)
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSUndoManager: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(NSUndoManagerHostObject {
        undo_stack: Vec::new(),
        redo_stack: Vec::new(),
        open_group: Group::default(),
        grouping_level: 0,
        direction: Direction::Normal,
        disable_count: 0,
        levels_of_undo: 0,
        groups_by_event: true,
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (())dealloc {
    let state = host(env, this);
    let mut groups = std::mem::take(&mut state.undo_stack);
    groups.append(&mut state.redo_stack);
    groups.push(std::mem::take(&mut state.open_group));
    release_groups(env, groups);
    env.objc.dealloc_object(this, &mut env.mem)
}

// Registering

- (())registerUndoWithTarget:(id)target
                    selector:(SEL)selector
                      object:(id)object {
    let types = env.mem.alloc_and_write_cstr(b"v@:@");
    let signature: id = msg_class![env; NSMethodSignature
        signatureWithObjCTypes:(types.cast_void())];
    env.mem.free(types.cast());
    let invocation: id =
        msg_class![env; NSInvocation invocationWithMethodSignature:signature];
    () = msg![env; invocation setSelector:selector];
    let argument = env.mem.alloc_and_write(object);
    () = msg![env; invocation setArgument:(argument.cast_void()) atIndex:(2 as NSInteger)];
    env.mem.free(argument.cast());
    register(env, this, target, invocation);
}

- (id)prepareWithInvocationTarget:(id)target {
    let class = env.objc.get_known_class("_touchHLE_NSUndoManagerProxy", &mut env.mem);
    retain(env, this);
    let host_object = Box::new(ProxyHostObject { manager: this, target });
    let proxy = env.objc.alloc_object(class, host_object, &mut env.mem);
    autorelease(env, proxy)
}

- (())disableUndoRegistration {
    host(env, this).disable_count += 1;
}
- (())enableUndoRegistration {
    if host(env, this).disable_count == 0 {
        raise(env, "enableUndoRegistration may only be invoked with matching call to disableUndoRegistration");
        return;
    }
    host(env, this).disable_count -= 1;
}
- (bool)isUndoRegistrationEnabled {
    host(env, this).disable_count == 0
}

- (())removeAllActions {
    let state = host(env, this);
    let mut groups = std::mem::take(&mut state.undo_stack);
    groups.append(&mut state.redo_stack);
    groups.push(std::mem::take(&mut state.open_group));
    state.disable_count = 0;
    release_groups(env, groups);
}
- (())removeAllActionsWithTarget:(id)target {
    let state = host(env, this);
    let mut removed = Vec::new();
    let NSUndoManagerHostObject { undo_stack, redo_stack, open_group, .. } = state;
    for group in undo_stack.iter_mut().chain(redo_stack.iter_mut()).chain([open_group]) {
        let (matching, others) = std::mem::take(&mut group.operations)
            .into_iter()
            .partition(|operation| operation.target == target);
        group.operations = others;
        removed.push(Group { operations: matching, action_name: nil });
    }
    for stack in [undo_stack, redo_stack] {
        let (empty, others) = std::mem::take(stack)
            .into_iter()
            .partition(|group| group.operations.is_empty());
        *stack = others;
        removed.extend::<Vec<Group>>(empty);
    }
    release_groups(env, removed);
}

// Grouping

- (())beginUndoGrouping {
    open_event_group_if_needed(env, this);
    open_group(env, this);
}
- (())endUndoGrouping {
    if host(env, this).grouping_level == 0 {
        raise(env, "endUndoGrouping called with no matching begin");
        return;
    }
    post(env, this, "NSUndoManagerCheckpointNotification");
    post(env, this, "NSUndoManagerWillCloseUndoGroupNotification");
    let state = host(env, this);
    state.grouping_level -= 1;
    if state.grouping_level == 0 {
        close_outermost_group(env, this);
    }
    post(env, this, "NSUndoManagerDidCloseUndoGroupNotification");
}
- (())_touchHLE_closeEventGroup {
    // `undo` may have closed it already.
    if host(env, this).grouping_level == 1 {
        () = msg![env; this endUndoGrouping];
    }
}
- (NSInteger)groupingLevel {
    host(env, this).grouping_level
}
- (bool)groupsByEvent {
    host(env, this).groups_by_event
}
- (())setGroupsByEvent:(bool)groups_by_event {
    host(env, this).groups_by_event = groups_by_event;
}
- (NSUInteger)levelsOfUndo {
    host(env, this).levels_of_undo
}
- (())setLevelsOfUndo:(NSUInteger)levels {
    let state = host(env, this);
    state.levels_of_undo = levels;
    if levels == 0 {
        return;
    }
    let mut discarded = Vec::new();
    for stack in [&mut state.undo_stack, &mut state.redo_stack] {
        let excess = stack.len().saturating_sub(levels as usize);
        discarded.extend(stack.drain(..excess));
    }
    release_groups(env, discarded);
}

// Our run loop doesn't distinguish modes.
- (id)runLoopModes {
    let mode = get_static_str(env, super::ns_run_loop::NSDefaultRunLoopMode);
    msg_class![env; NSArray arrayWithObject:mode]
}
- (())setRunLoopModes:(id)_modes {}

// Undoing and redoing

- (bool)canUndo {
    let state = host(env, this);
    !state.undo_stack.is_empty() || !state.open_group.operations.is_empty()
}
- (bool)canRedo {
    post(env, this, "NSUndoManagerCheckpointNotification");
    !host(env, this).redo_stack.is_empty()
}
- (bool)isUndoing {
    host(env, this).direction == Direction::Undoing
}
- (bool)isRedoing {
    host(env, this).direction == Direction::Redoing
}

- (())undo {
    if host(env, this).grouping_level == 1 {
        () = msg![env; this endUndoGrouping];
    }
    () = msg![env; this undoNestedGroup];
}
- (())undoNestedGroup {
    post(env, this, "NSUndoManagerCheckpointNotification");
    if host(env, this).grouping_level != 0 {
        raise(env, "undo was called with too many nested undo groups");
        return;
    }
    undo_or_redo(env, this, Direction::Undoing);
}
- (())redo {
    post(env, this, "NSUndoManagerCheckpointNotification");
    if host(env, this).grouping_level == 1 {
        () = msg![env; this endUndoGrouping];
    }
    if host(env, this).grouping_level != 0 {
        raise(env, "redo was called with too many nested undo groups");
        return;
    }
    undo_or_redo(env, this, Direction::Redoing);
}

// Action names

- (())setActionName:(id)name { // NSString*
    let name: id = msg![env; name copy];
    let state = host(env, this);
    let group = if state.grouping_level > 0 {
        Some(&mut state.open_group)
    } else {
        state.undo_stack.last_mut()
    };
    let old = match group {
        Some(group) => std::mem::replace(&mut group.action_name, name),
        None => name,
    };
    release(env, old);
}
- (id)undoActionName {
    match action_name(env, this, Direction::Undoing) {
        Some(name) if name == nil => get_static_str(env, ""),
        Some(name) => name,
        None => nil,
    }
}
- (id)redoActionName {
    match action_name(env, this, Direction::Redoing) {
        Some(name) if name == nil => get_static_str(env, ""),
        Some(name) => name,
        None => nil,
    }
}
- (id)undoMenuItemTitle {
    let name: id = msg![env; this undoActionName];
    msg![env; this undoMenuTitleForUndoActionName:name]
}
- (id)redoMenuItemTitle {
    let name: id = msg![env; this redoActionName];
    msg![env; this redoMenuTitleForUndoActionName:name]
}
- (id)undoMenuTitleForUndoActionName:(id)name {
    menu_item_title(env, "Undo", name)
}
- (id)redoMenuTitleForUndoActionName:(id)name {
    menu_item_title(env, "Redo", name)
}

@end

@implementation _touchHLE_NSUndoManagerProxy: NSProxy

- (id)methodSignatureForSelector:(SEL)selector {
    let target = env.objc.borrow::<ProxyHostObject>(this).target;
    msg![env; target methodSignatureForSelector:selector]
}

- (())forwardInvocation:(id)invocation {
    let &ProxyHostObject { manager, target } = env.objc.borrow(this);
    register(env, manager, target, invocation);
}

- (())dealloc {
    let manager = env.objc.borrow::<ProxyHostObject>(this).manager;
    release(env, manager);
    env.objc.dealloc_object(this, &mut env.mem)
}

@end

};
