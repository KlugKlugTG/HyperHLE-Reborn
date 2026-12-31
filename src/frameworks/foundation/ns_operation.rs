/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! `NSOperation`, `NSOperationQueue` and friends.
//!
//! The life cycle follows GNUstep's `NSOperation.m`: a queue keeps an
//! operation until it reports `isFinished`, which subclasses that manage their
//! own state do through KVO. Only then does the completion block run and do
//! dependent operations become ready.
//!
//! Difference from iOS: an operation that is ready when it's added starts on
//! the adding thread, before `addOperation:` returns.

use super::ns_string::{get_static_str, to_rust_string};
use super::NSUInteger;
use crate::environment::ThreadId;
use crate::objc::{
    autorelease, id, msg, msg_class, msg_super, nil, objc_classes, release, retain, ClassExports,
    HostObject, NSZonePtr, SEL,
};
use crate::Environment;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum OperationState {
    #[default]
    Ready,
    Executing,
    Finished,
}

#[derive(Debug, Default)]
pub(crate) struct NSOperationHostObject {
    // State tracking
    state: OperationState,
    cancelled: bool,
    /// The queue this was added to, retained until the operation finishes.
    queue: id,
    /// Whether the queue has sent `start`. Subclasses can manage
    /// `isExecuting` themselves, so `state` doesn't tell.
    started: bool,
    /// Whether finishing has been handled, which must happen only once.
    completed: bool,

    // Dependencies
    dependencies: id,

    // Completion block
    completion_block: id,

    // NSBlockOperation: retained NSMutableArray of execution blocks, or nil
    execution_blocks: id,

    // Properties
    name: id,
    queue_priority: i32,

    // NSInvocationOperation specific fields
    target: id,
    selector: Option<SEL>,
    arg: id,
    invocation: id,
}

impl HostObject for NSOperationHostObject {}

#[derive(Debug, Default)]
struct NSOperationQueueHostObject {
    operations: id, // NSMutableArray of operations
    suspended: bool,
    max_concurrent_operations: i32,
    name: id,
    underlying_queue: id,
    /// Threads that are in [run_ready_operations] for this queue.
    running_on: Vec<ThreadId>,
}

impl HostObject for NSOperationQueueHostObject {}

#[derive(Default)]
pub struct State {
    main_queue: Option<id>,
    /// Queues of operations that haven't finished, once per operation. These
    /// are kept alive by the operations' references.
    busy_queues: Vec<id>,
}
impl State {
    fn get(env: &mut Environment) -> &mut Self {
        &mut env.framework_state.foundation.ns_operation
    }
}

/// Snapshot an NSArray, or nil, as retained and autoreleased objects.
fn array_objects(env: &mut Environment, array: id) -> Vec<id> {
    if array == nil {
        return Vec::new();
    }
    let count: NSUInteger = msg![env; array count];
    (0..count)
        .map(|i| {
            let object: id = msg![env; array objectAtIndex:i];
            retain(env, object);
            autorelease(env, object)
        })
        .collect()
}

fn pending_operations(env: &mut Environment, queue: id) -> Vec<id> {
    let operations = env
        .objc
        .borrow::<NSOperationQueueHostObject>(queue)
        .operations;
    array_objects(env, operations)
}

/// `operations` and `operationCount` are documented to be KVO-compliant. Apps
/// observe them to learn when a queue has become empty.
fn change_operations(env: &mut Environment, queue: id, change: impl FnOnce(&mut Environment, id)) {
    let keys = ["operations", "operationCount"].map(|key| get_static_str(env, key));
    for key in keys {
        () = msg![env; queue willChangeValueForKey:key];
    }
    let operations = env
        .objc
        .borrow::<NSOperationQueueHostObject>(queue)
        .operations;
    change(env, operations);
    for key in keys.into_iter().rev() {
        () = msg![env; queue didChangeValueForKey:key];
    }
}

/// The next operation the queue may start now, if any.
fn next_startable_operation(env: &mut Environment, queue: id) -> Option<id> {
    let host = env.objc.borrow::<NSOperationQueueHostObject>(queue);
    if host.suspended {
        return None;
    }
    let limit = host.max_concurrent_operations;
    let (started, waiting): (Vec<id>, Vec<id>) = pending_operations(env, queue)
        .into_iter()
        .partition(|&op| env.objc.borrow::<NSOperationHostObject>(op).started);
    if limit >= 0 && started.len() >= limit as usize {
        return None;
    }
    waiting.into_iter().find(|&op| msg![env; op isReady])
}

/// Start operations on this thread until the queue has none that may start.
fn run_ready_operations(env: &mut Environment, queue: id) {
    let thread = env.current_thread;
    retain(env, queue);
    env.objc
        .borrow_mut::<NSOperationQueueHostObject>(queue)
        .running_on
        .push(thread);
    while let Some(op) = next_startable_operation(env, queue) {
        env.objc.borrow_mut::<NSOperationHostObject>(op).started = true;
        retain(env, op);
        () = msg![env; op start];
        // A subclass can finish within `start` without a KVO notification.
        operation_changed(env, op);
        release(env, op);
    }
    let running_on = &mut env
        .objc
        .borrow_mut::<NSOperationQueueHostObject>(queue)
        .running_on;
    if let Some(index) = running_on.iter().rposition(|&other| other == thread) {
        running_on.remove(index);
    }
    release(env, queue);
}

/// Start operations that became ready outside of `addOperation:`, on a thread
/// that is right for the queue.
fn schedule_ready_operations(env: &mut Environment, queue: id) {
    let thread = env.current_thread;
    if env
        .objc
        .borrow::<NSOperationQueueHostObject>(queue)
        .running_on
        .contains(&thread)
    {
        // The loop further up the stack will see them.
        return;
    }
    if next_startable_operation(env, queue).is_none() {
        return;
    }
    let selector = env
        .objc
        .register_host_selector("_touchHLE_runReadyOperations".to_string(), &mut env.mem);
    if State::get(env).main_queue == Some(queue) {
        () = msg![env; queue performSelectorOnMainThread:selector
                                              withObject:nil
                                           waitUntilDone:false];
    } else {
        () = msg![env; queue performSelectorInBackground:selector withObject:nil];
    }
}

/// Handle an operation that may have finished.
fn operation_changed(env: &mut Environment, op: id) {
    if env.objc.borrow::<NSOperationHostObject>(op).completed {
        return;
    }
    let finished: bool = msg![env; op isFinished];
    if !finished {
        return;
    }
    retain(env, op);
    let host = env.objc.borrow_mut::<NSOperationHostObject>(op);
    host.completed = true;
    let completion = host.completion_block;
    let queue = std::mem::replace(&mut host.queue, nil);
    if completion != nil {
        retain(env, completion);
        () = msg![env; completion invoke];
        release(env, completion);
    }
    if queue != nil {
        change_operations(env, queue, |env, operations| {
            () = msg![env; operations removeObject:op];
        });
    }
    // This can make operations ready in any queue: dependent ones, and in
    // this queue also those held back by its concurrency limit.
    let mut queues = State::get(env).busy_queues.clone();
    queues.sort_by_key(|queue| queue.to_bits());
    queues.dedup();
    for &queue in &queues {
        retain(env, queue);
    }
    if queue != nil {
        let busy_queues = &mut State::get(env).busy_queues;
        if let Some(index) = busy_queues.iter().position(|&other| other == queue) {
            busy_queues.remove(index);
        }
        release(env, queue);
    }
    for queue in queues {
        schedule_ready_operations(env, queue);
        release(env, queue);
    }
    release(env, op);
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSOperation: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(NSOperationHostObject::default());
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)init {
    this
}

- (())dealloc {
    // Extract all properties to temporary variables to avoid borrow checker
    // conflicts
    let (deps, completion, execution_blocks, name, target, arg, invocation) = {
        let host_object = env.objc.borrow::<NSOperationHostObject>(this);
        (
            host_object.dependencies,
            host_object.completion_block,
            host_object.execution_blocks,
            host_object.name,
            host_object.target,
            host_object.arg,
            host_object.invocation,
        )
    };

    release(env, deps);
    release(env, completion);
    release(env, execution_blocks);
    release(env, name);
    release(env, target);
    release(env, arg);
    release(env, invocation);

    env.objc.dealloc_object(this, &mut env.mem)
}

// MARK: - Execution

- (())start {
    // Check if already executing or finished
    let state = env.objc.borrow::<NSOperationHostObject>(this).state;
    if state != OperationState::Ready {
        return;
    }

    // Check if cancelled before starting
    let cancelled = env.objc.borrow::<NSOperationHostObject>(this).cancelled;
    if cancelled {
        let finished_str: id = get_static_str(env, "isFinished");

        () = msg![env; this willChangeValueForKey:finished_str];
        env.objc.borrow_mut::<NSOperationHostObject>(this).state = OperationState::Finished;
        () = msg![env; this didChangeValueForKey:finished_str];
        return;
    }

    // Wait for dependencies
    let deps = env.objc.borrow::<NSOperationHostObject>(this).dependencies;
    if deps != nil {
        let count: usize = msg![env; deps count];
        for i in 0..count {
            let dep: id = msg![env; deps objectAtIndex:i];
            if dep != nil {
                let is_finished: bool = msg![env; dep isFinished];
                if !is_finished {
                    log!("Warning: NSOperation starting with unfinished dependency");
                }
            }
        }
    }

    // Transition to executing
    let executing_str: id = get_static_str(env, "isExecuting");

    () = msg![env; this willChangeValueForKey:executing_str];
    env.objc.borrow_mut::<NSOperationHostObject>(this).state = OperationState::Executing;
    () = msg![env; this didChangeValueForKey:executing_str];

    // Execute main
    () = msg![env; this main];

    // Transition to finished
    let finished_str: id = get_static_str(env, "isFinished");
    let executing_str_2: id = get_static_str(env, "isExecuting");

    () = msg![env; this willChangeValueForKey:executing_str_2];
    () = msg![env; this willChangeValueForKey:finished_str];
    env.objc.borrow_mut::<NSOperationHostObject>(this).state = OperationState::Finished;
    () = msg![env; this didChangeValueForKey:executing_str_2];
    // This also runs the completion block, see below.
    () = msg![env; this didChangeValueForKey:finished_str];
}

// Subclasses that manage their own state announce it this way.
// https://developer.apple.com/documentation/foundation/operation#1661262
- (())didChangeValueForKey:(id)key {
    () = msg_super![env; this didChangeValueForKey:key];
    if key == nil {
        return;
    }
    let key = to_rust_string(env, key);
    match &*key {
        "isFinished" | "finished" => operation_changed(env, this),
        "isReady" | "ready" => {
            let queue = env.objc.borrow::<NSOperationHostObject>(this).queue;
            if queue != nil {
                schedule_ready_operations(env, queue);
            }
        }
        _ => (),
    }
}

- (())main {
    // Base implementation does nothing - subclasses override this
}

// MARK: - Cancellation

- (())cancel {
    let was_cancelled = env.objc.borrow::<NSOperationHostObject>(this).cancelled;
    if !was_cancelled {
        let cancelled_str: id = get_static_str(env, "isCancelled");

        () = msg![env; this willChangeValueForKey:cancelled_str];
        env.objc.borrow_mut::<NSOperationHostObject>(this).cancelled = true;
        () = msg![env; this didChangeValueForKey:cancelled_str];
        // The queue still has to start it, so that it can finish.
        let queue = env.objc.borrow::<NSOperationHostObject>(this).queue;
        if queue != nil {
            schedule_ready_operations(env, queue);
        }
    }
}

- (bool)isCancelled {
    env.objc.borrow::<NSOperationHostObject>(this).cancelled
}

// MARK: - State queries

- (bool)isReady {
    let state = env.objc.borrow::<NSOperationHostObject>(this).state;
    if state != OperationState::Ready {
        return false;
    }
    // A cancelled operation doesn't wait for its dependencies.
    let cancelled: bool = msg![env; this isCancelled];
    if cancelled {
        return true;
    }

    // Check if all dependencies are finished
    let deps = env.objc.borrow::<NSOperationHostObject>(this).dependencies;
    if deps != nil {
        let count: usize = msg![env; deps count];
        for i in 0..count {
            let dep: id = msg![env; deps objectAtIndex:i];
            if dep != nil {
                let is_finished: bool = msg![env; dep isFinished];
                if !is_finished {
                    return false;
                }
            }
        }
    }

    true
}

- (bool)isExecuting {
    env.objc.borrow::<NSOperationHostObject>(this).state == OperationState::Executing
}

- (bool)isFinished {
    env.objc.borrow::<NSOperationHostObject>(this).state == OperationState::Finished
}

- (bool)isConcurrent {
    false // We don't support concurrent operations in HLE
}

- (bool)isAsynchronous {
    false // We don't support async operations in HLE
}

// MARK: - Dependencies

- (())addDependency:(id)op {
    if op == nil {
        return;
    }

    // Don't add dependency if already executing or finished
    let state = env.objc.borrow::<NSOperationHostObject>(this).state;
    if state != OperationState::Ready {
        log!("Warning: Attempting to add dependency to operation that is not ready");
        return;
    }

    let deps = env.objc.borrow::<NSOperationHostObject>(this).dependencies;

    let deps_arr = if deps == nil {
        let new_arr: id = msg_class![env; NSMutableArray alloc];
        let new_arr: id = msg![env; new_arr init];
        env.objc.borrow_mut::<NSOperationHostObject>(this).dependencies = new_arr;
        new_arr
    } else {
        deps
    };

    // Check if dependency already exists
    let contains: bool = msg![env; deps_arr containsObject:op];
    if !contains {
        let _: () = msg![env; deps_arr addObject:op];
    }
}

- (())removeDependency:(id)op {
    if op == nil {
        return;
    }
    let deps = env.objc.borrow::<NSOperationHostObject>(this).dependencies;
    if deps != nil {
        let _: () = msg![env; deps removeObject:op];
    }
    let queue = env.objc.borrow::<NSOperationHostObject>(this).queue;
    if queue != nil {
        schedule_ready_operations(env, queue);
    }
}

- (id)dependencies {
    let deps = env.objc.borrow::<NSOperationHostObject>(this).dependencies;
    if deps == nil {
        msg_class![env; NSArray array]
    } else {
        let copy: id = msg![env; deps copy];
        autorelease(env, copy)
    }
}

// MARK: - Completion block

- (())setCompletionBlock:(id)block {
    // It's usually on the stack of the caller, and a copy of the property.
    // https://developer.apple.com/documentation/foundation/operation/completionblock
    let block: id = msg![env; block copy];
    let host = env.objc.borrow_mut::<NSOperationHostObject>(this);
    let old_block = std::mem::replace(&mut host.completion_block, block);
    release(env, old_block);
}

- (id)completionBlock {
    let block = env.objc.borrow::<NSOperationHostObject>(this).completion_block;
    block // Already retained in our object
}

// MARK: - Properties

- (())setName:(id)name {
    let old_name = env.objc.borrow::<NSOperationHostObject>(this).name;
    release(env, old_name);

    if name != nil {
        retain(env, name);
    }
    env.objc.borrow_mut::<NSOperationHostObject>(this).name = name;
}

- (id)name {
    env.objc.borrow::<NSOperationHostObject>(this).name
}

- (())setQueuePriority:(i32)priority {
    env.objc.borrow_mut::<NSOperationHostObject>(this).queue_priority = priority;
}

- (i32)queuePriority {
    env.objc.borrow::<NSOperationHostObject>(this).queue_priority
}

// MARK: - Waiting

- (())waitUntilFinished {
    loop {
        let finished: bool = msg![env; this isFinished];
        if finished {
            break;
        }
        env.sleep_guest(Duration::from_millis(2));
    }
}

@end

@implementation NSInvocationOperation: NSOperation

// allocWithZone: and dealloc are now inherited from NSOperation

- (id)initWithTarget:(id)target selector:(SEL)sel object:(id)arg {
    let this: id = msg![env; this init];
    if this != nil {
        retain(env, target);
        if arg != nil {
            retain(env, arg);
        }

        let host_object = env.objc.borrow_mut::<NSOperationHostObject>(this);
        host_object.target = target;
        host_object.selector = Some(sel);
        host_object.arg = arg;
    }
    this
}

- (id)initWithInvocation:(id)invocation {
    let this: id = msg![env; this init];
    if this != nil && invocation != nil {
        retain(env, invocation);
        env.objc.borrow_mut::<NSOperationHostObject>(this).invocation = invocation;
    }
    this
}

- (())main {
    // Check for cancellation
    let cancelled = env.objc.borrow::<NSOperationHostObject>(this).cancelled;
    if cancelled {
        return;
    }

    let (target, sel_opt, arg, invocation) = {
        let host_object = env.objc.borrow::<NSOperationHostObject>(this);
        (
            host_object.target,
            host_object.selector,
            host_object.arg,
            host_object.invocation,
        )
    };

    if invocation != nil {
        () = msg![env; invocation invoke];
        return;
    }

    if target != nil {
        if let Some(sel) = sel_opt {
            if arg != nil {
                let _: id = msg![env; target performSelector:sel withObject:arg];
            } else {
                let _: id = msg![env; target performSelector:sel];
            }
        }
    }
}

- (id)result {
    // Would need to store the result from the invocation
    nil
}

@end

// Implementation per Apple's documentation for NSBlockOperation:
// - `blockOperationWithBlock:` returns a new operation whose `main`
//   executes the given block.
// - `addExecutionBlock:` appends a block; execution blocks run in the
//   order they were added.
// - `executionBlocks` returns a copy of the list of blocks.
// Per the docs, adding a block after execution has started or finished
// raises NSInvalidArgumentException; in HLE that would abort the guest
// process, so adding after start logs a warning and ignores the block.
@implementation NSBlockOperation: NSOperation

+ (id)blockOperationWithBlock:(id)block {
    let op: id = msg_class![env; NSBlockOperation alloc];
    () = msg![env; op init];
    if block != nil {
        () = msg![env; op addExecutionBlock:block];
    }
    autorelease(env, op)
}

- (())addExecutionBlock:(id)block {
    if block == nil {
        return;
    }

    let state = env.objc.borrow::<NSOperationHostObject>(this).state;
    if state != OperationState::Ready {
        log!(
            "Warning: [NSBlockOperation addExecutionBlock:] called after execution started; ignoring"
        );
        return;
    }

    let blocks = if env
        .objc
        .borrow::<NSOperationHostObject>(this)
        .execution_blocks
        == nil
    {
        let new_arr: id = msg_class![env; NSMutableArray alloc];
        let new_arr: id = msg![env; new_arr init];
        env.objc
            .borrow_mut::<NSOperationHostObject>(this)
            .execution_blocks = new_arr;
        new_arr
    } else {
        env.objc
            .borrow::<NSOperationHostObject>(this)
            .execution_blocks
    };
    // As above: only a copy outlives the function that made the block.
    let block: id = msg![env; block copy];
    () = msg![env; blocks addObject:block];
    release(env, block);
}

- (id)executionBlocks {
    let blocks = env.objc.borrow::<NSOperationHostObject>(this).execution_blocks;
    if blocks == nil {
        msg_class![env; NSArray array]
    } else {
        let copy: id = msg![env; blocks copy];
        autorelease(env, copy)
    }
}

- (())main {
    // Check for cancellation
    let cancelled = env.objc.borrow::<NSOperationHostObject>(this).cancelled;
    if cancelled {
        return;
    }

    let blocks = env.objc.borrow::<NSOperationHostObject>(this).execution_blocks;

    if blocks == nil {
        return;
    }

    // Per the docs, the execution blocks run in the order they were added.
    let count: usize = msg![env; blocks count];
    for i in 0..count {
        // Re-check cancellation before each block, like a well-behaved
        // operation should.
        let cancelled = env.objc.borrow::<NSOperationHostObject>(this).cancelled;
        if cancelled {
            return;
        }

        let block: id = msg![env; blocks objectAtIndex:i];
        if block != nil {
            let _: () = msg![env; block invoke];
        }
    }
}

@end

@implementation NSOperationQueue: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(NSOperationQueueHostObject::default());
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (id)mainQueue {
    if let Some(queue) = State::get(env).main_queue {
        return queue;
    }
    let queue: id = msg_class![env; NSOperationQueue alloc];
    let queue: id = msg![env; queue init];
    let name: id = get_static_str(env, "NSOperationQueue Main Queue");
    () = msg![env; queue setName:name];
    env.objc
        .borrow_mut::<NSOperationQueueHostObject>(queue)
        .max_concurrent_operations = 1;
    // The initial reference belongs to the state.
    State::get(env).main_queue = Some(queue);
    queue
}

+ (id)currentQueue {
    // In HLE, we don't track thread-local queues, so return nil
    nil
}

- (id)init {
    let operations: id = msg_class![env; NSMutableArray alloc];
    let operations: id = msg![env; operations init];
    env.objc.borrow_mut::<NSOperationQueueHostObject>(this).operations = operations;
    env.objc.borrow_mut::<NSOperationQueueHostObject>(this).max_concurrent_operations = -1; // Default: unlimited
    this
}

- (())dealloc {
    let (operations, name, queue) = {
        let host_object = env.objc.borrow::<NSOperationQueueHostObject>(this);
        (host_object.operations, host_object.name, host_object.underlying_queue)
    };

    release(env, operations);
    release(env, name);
    release(env, queue);

    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)underlyingQueue {
    env.objc.borrow::<NSOperationQueueHostObject>(this).underlying_queue
}
- (())setUnderlyingQueue:(id)queue {
    retain(env, queue);
    let old = env.objc.borrow::<NSOperationQueueHostObject>(this).underlying_queue;
    env.objc.borrow_mut::<NSOperationQueueHostObject>(this).underlying_queue = queue;
    release(env, old);
    // Operations remain synchronous in this HLE.
}

// MARK: - Adding operations

- (())addOperation:(id)op {
    if op == nil {
        return;
    }

    let host = env.objc.borrow_mut::<NSOperationHostObject>(op);
    let finished: bool = if host.queue != nil || host.started || host.completed {
        true
    } else {
        msg![env; op isFinished]
    };
    if finished {
        // iOS raises NSInvalidArgumentException.
        log!(
            "Warning: [(NSOperationQueue*){:?} addOperation:{:?}] already queued or finished; ignoring",
            this,
            op
        );
        return;
    }
    retain(env, this);
    env.objc.borrow_mut::<NSOperationHostObject>(op).queue = this;
    State::get(env).busy_queues.push(this);
    change_operations(env, this, |env, operations| {
        () = msg![env; operations addObject:op];
    });

    if State::get(env).main_queue == Some(this) && env.current_thread != 0 {
        schedule_ready_operations(env, this);
    } else {
        run_ready_operations(env, this);
    }
}

- (())_touchHLE_runReadyOperations {
    run_ready_operations(env, this);
}

- (())addOperations:(id)ops waitUntilFinished:(bool)wait {
    if ops == nil {
        return;
    }

    let ops = array_objects(env, ops);
    for &op in &ops {
        () = msg![env; this addOperation:op];
    }
    if wait {
        for op in ops {
            () = msg![env; op waitUntilFinished];
        }
    }
}

- (())addOperationWithBlock:(id)block {
    if block == nil {
        return;
    }

    let op: id = msg_class![env; NSBlockOperation blockOperationWithBlock:block];
    () = msg![env; this addOperation:op];
}

// MARK: - Queue control

- (())setSuspended:(bool)suspended {
    env.objc.borrow_mut::<NSOperationQueueHostObject>(this).suspended = suspended;

    if !suspended {
        schedule_ready_operations(env, this);
    }
}

- (bool)isSuspended {
    env.objc.borrow::<NSOperationQueueHostObject>(this).suspended
}

- (())setMaxConcurrentOperationCount:(i32)count {
    env.objc.borrow_mut::<NSOperationQueueHostObject>(this).max_concurrent_operations = count;
    schedule_ready_operations(env, this);
}

- (i32)maxConcurrentOperationCount {
    env.objc.borrow::<NSOperationQueueHostObject>(this).max_concurrent_operations
}

// MARK: - Cancellation

- (())cancelAllOperations {
    for op in pending_operations(env, this) {
        () = msg![env; op cancel];
    }
}

// MARK: - Waiting

- (())waitUntilAllOperationsAreFinished {
    loop {
        let count: NSUInteger = msg![env; this operationCount];
        if count == 0 {
            break;
        }
        env.sleep_guest(Duration::from_millis(2));
    }
}

// MARK: - Properties

- (id)operations {
    let operations = env.objc.borrow::<NSOperationQueueHostObject>(this).operations;
    let copy: id = msg![env; operations copy];
    autorelease(env, copy)
}

- (usize)operationCount {
    let operations = env.objc.borrow::<NSOperationQueueHostObject>(this).operations;
    msg![env; operations count]
}

- (())setName:(id)name {
    let old_name = env.objc.borrow::<NSOperationQueueHostObject>(this).name;
    release(env, old_name);

    if name != nil {
        retain(env, name);
    }
    env.objc.borrow_mut::<NSOperationQueueHostObject>(this).name = name;
}

- (id)name {
    env.objc.borrow::<NSOperationQueueHostObject>(this).name
}

// MARK: - Quality of service (stub)

- (())setQualityOfService:(i32)_qos {
    // Ignored in HLE
}

- (i32)qualityOfService {
    0 // NSQualityOfServiceDefault
}

@end

};

#[cfg(test)]
mod tests {
    use super::*;

    fn with_env(test: impl FnOnce(&mut Environment)) {
        let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
        let options = crate::options::Options {
            headless: true,
            popup_errors: false,
            ..Default::default()
        };
        let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
        let env = &mut Environment::new_without_app(options, icon).unwrap();
        let pool: id = msg_class![env; NSAutoreleasePool new];
        test(env);
        release(env, pool);
    }

    fn is_finished(env: &mut Environment, op: id) -> bool {
        msg![env; op isFinished]
    }

    #[test]
    fn queue_keeps_operations_that_wait_for_a_dependency() {
        with_env(|env| {
            let queue: id = msg_class![env; NSOperationQueue new];
            let first: id = msg_class![env; NSOperation new];
            let second: id = msg_class![env; NSOperation new];
            () = msg![env; second addDependency:first];

            () = msg![env; queue addOperation:second];
            let count: NSUInteger = msg![env; queue operationCount];
            assert_eq!(count, 1);
            assert!(!is_finished(env, second));

            // The dependent operation was added first, but runs second.
            () = msg![env; queue addOperation:first];
            assert!(is_finished(env, first));
            assert!(is_finished(env, second));
            let count: NSUInteger = msg![env; queue operationCount];
            assert_eq!(count, 0);

            release(env, first);
            release(env, second);
            release(env, queue);
            assert!(State::get(env).busy_queues.is_empty());
        });
    }

    #[test]
    fn suspended_queue_keeps_operations() {
        with_env(|env| {
            let queue: id = msg_class![env; NSOperationQueue new];
            () = msg![env; queue setSuspended:true];
            let op: id = msg_class![env; NSOperation new];
            () = msg![env; queue addOperation:op];
            assert!(!is_finished(env, op));
            env.objc
                .borrow_mut::<NSOperationQueueHostObject>(queue)
                .suspended = false;
            run_ready_operations(env, queue);
            assert!(is_finished(env, op));
            release(env, op);
            release(env, queue);
        });
    }
}
