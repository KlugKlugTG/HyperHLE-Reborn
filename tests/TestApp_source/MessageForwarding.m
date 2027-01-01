/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
// Tests for messages an object has no method for, and what builds on them.
//
// https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/ObjCRuntimeGuide/Articles/ocrtForwarding.html
// https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/UndoArchitecture/UndoArchitecture.html

#import "system_headers.h"

@interface NSObject (ForwardingTests)
+ (BOOL)resolveInstanceMethod:(SEL)selector;
- (NSMethodSignature *)methodSignatureForSelector:(SEL)selector;
- (id)forwardingTargetForSelector:(SEL)selector;
- (void)forwardInvocation:(NSInvocation *)invocation;
- (void)setValue:(id)value forKey:(NSString *)key;
- (id)valueForKey:(NSString *)key;
@end
@interface NSInvocation (ForwardingTests)
- (SEL)selector;
@end

// Only declared, so that messages can be sent to any class.
@interface NSObject (ForwardingTestMessages)
- (id)forwardedObject;
- (double)forwardedSum:(signed char)a
                      :(double)b
                      :(short)c
                      :(long long)d
                      :(float)e;
- (CGRect)forwardedRect:(CGPoint)origin size:(CGSize)size;
- (float)resolvedHalf:(float)value;
- (int)missingEverywhere;
@end

@interface ForwardingTarget : NSObject {
@public
  id object;
}
@end
@implementation ForwardingTarget
- (id)forwardedObject {
  return self;
}
- (double)forwardedSum:(signed char)a
                      :(double)b
                      :(short)c
                      :(long long)d
                      :(float)e {
  return a + b * 10 + c * 100 + d * 1000.0 + e * 10000;
}
- (CGRect)forwardedRect:(CGPoint)origin size:(CGSize)size {
  return (CGRect){origin, size};
}
@end

static int check_forwarded_messages(id receiver, id target) {
  if ([receiver forwardedObject] != target)
    return -1;
  if ([receiver forwardedSum:-1:2.5:-3:4:0.5f] != 8724)
    return -2;
  CGRect rect = [receiver forwardedRect:(CGPoint) { 1, 2 }
                                   size:(CGSize) { 3, 4 }];
  if (rect.origin.x != 1 || rect.origin.y != 2 || rect.size.width != 3 ||
      rect.size.height != 4)
    return -3;
  return 0;
}

@interface TargetForwarder : NSObject {
@public
  id target;
}
@end
@implementation TargetForwarder
- (id)forwardingTargetForSelector:(SEL)selector {
  if ([target respondsToSelector:selector])
    return target;
  return [super forwardingTargetForSelector:selector];
}
@end

@interface InvocationForwarder : NSObject {
@public
  id target;
  int count;
}
@end
@implementation InvocationForwarder
- (NSMethodSignature *)methodSignatureForSelector:(SEL)selector {
  NSMethodSignature *signature = [super methodSignatureForSelector:selector];
  return signature ? signature : [target methodSignatureForSelector:selector];
}
- (void)forwardInvocation:(NSInvocation *)invocation {
  count++;
  [invocation invokeWithTarget:target];
}
@end

int test_message_forwarding(void) {
  ForwardingTarget *target = [ForwardingTarget new];
  TargetForwarder *simple = [TargetForwarder new];
  InvocationForwarder *full = [InvocationForwarder new];
  simple->target = target;
  full->target = target;
  int result = check_forwarded_messages(simple, target);
  if (result == 0) {
    result = check_forwarded_messages(full, target);
    if (result != 0)
      result -= 10;
    else if (full->count != 3)
      result = -20;
  }
  // From one forwarder to the next one
  if (result == 0) {
    full->target = simple;
    simple->target = nil;
    // No method signature is found anywhere, so this isn't forwarded.
    if ([full respondsToSelector:@selector(missingEverywhere)])
      result = -21;
  }
  [full release];
  [simple release];
  [target release];
  return result;
}

__attribute__((objc_root_class))
@interface NSProxy {
  Class isa;
}
+ (id)alloc;
- (void)release;
@end
@interface InvocationGrabber : NSProxy {
@public
  id target;
  NSInvocation *grabbed;
}
@end
@implementation InvocationGrabber
- (NSMethodSignature *)methodSignatureForSelector:(SEL)selector {
  return [target methodSignatureForSelector:selector];
}
- (void)forwardInvocation:(NSInvocation *)invocation {
  [invocation retainArguments];
  grabbed = [invocation retain];
}
@end

// A proxy only has the methods of the NSObject protocol: messages that
// NSObject has methods for have to be forwarded, too.
int test_NSProxy_grabs_invocations(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  ForwardingTarget *target = [[ForwardingTarget new] autorelease];
  InvocationGrabber *proxy = [InvocationGrabber alloc];
  proxy->target = target;
  int result = 0;

  id value = [NSString stringWithUTF8String:"value"];
  id key = [NSString stringWithUTF8String:"object"];
  [(id)proxy setValue:value forKey:key];
  if (proxy->grabbed == nil ||
      [proxy->grabbed selector] != @selector(setValue:forKey:) ||
      target->object != nil) {
    result = -1;
  } else {
    [proxy->grabbed invokeWithTarget:target];
    if (target->object != value)
      result = -2;
  }
  [proxy->grabbed release];
  [proxy release];
  [pool drain];
  return result;
}

static float resolved_half(id self, SEL sel, float value) { return value / 2; }

@interface MethodResolver : NSObject
@end
static int resolve_count;
@implementation MethodResolver
+ (BOOL)resolveInstanceMethod:(SEL)selector {
  if (selector != @selector(resolvedHalf:))
    return [super resolveInstanceMethod:selector];
  resolve_count++;
  class_addMethod(self, selector, (IMP)resolved_half, "f@:f");
  return YES;
}
@end

int test_dynamic_method_resolution(void) {
  MethodResolver *resolver = [[MethodResolver new] autorelease];
  if ([resolver resolvedHalf:3] != 1.5f)
    return -1;
  if ([resolver resolvedHalf:5] != 2.5f || resolve_count != 1)
    return -2;
  if (![resolver respondsToSelector:@selector(resolvedHalf:)] ||
      [resolver respondsToSelector:@selector(missingEverywhere)])
    return -3;
  return 0;
}

@interface NSObject (UndoManagerMethods)
- (void)registerUndoWithTarget:(id)target
                      selector:(SEL)selector
                        object:(id)object;
- (id)prepareWithInvocationTarget:(id)target;
- (void)beginUndoGrouping;
- (void)endUndoGrouping;
- (void)setGroupsByEvent:(BOOL)value;
- (void)setLevelsOfUndo:(NSUInteger)levels;
- (void)disableUndoRegistration;
- (void)enableUndoRegistration;
- (void)setActionName:(NSString *)name;
- (NSString *)undoActionName;
- (NSString *)redoMenuItemTitle;
- (void)removeAllActionsWithTarget:(id)target;
- (BOOL)canUndo;
- (BOOL)canRedo;
- (BOOL)isUndoing;
- (void)undo;
- (void)redo;
@end

@interface UndoDocument : NSObject {
@public
  id manager;
  int number;
  NSString *title;
}
@end
@implementation UndoDocument
- (void)setNumber:(int)value scale:(double)scale {
  [[manager prepareWithInvocationTarget:self] setNumber:number scale:scale];
  number = value;
}
- (void)setTitle:(NSString *)value {
  [manager registerUndoWithTarget:self
                         selector:@selector(setTitle:)
                           object:title];
  [value retain];
  [title release];
  title = value;
}
- (void)dealloc {
  [title release];
  [super dealloc];
}
@end

int test_NSUndoManager(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  id manager = [[objc_getClass("NSUndoManager") new] autorelease];
  UndoDocument *document = [[UndoDocument new] autorelease];
  document->manager = manager;
  NSString *title = [NSString stringWithUTF8String:"title"];
  NSString *name = [NSString stringWithUTF8String:"Change"];
  int result = 0;

  if ([manager canUndo] || [manager canRedo])
    result = -1;

  // Everything in one event is one group.
  [document setNumber:1 scale:1];
  [document setNumber:2 scale:1];
  [document setTitle:title];
  [manager setActionName:name];
  if (result == 0 &&
      (![manager canUndo] || ![[manager undoActionName] isEqualToString:name]))
    result = -2;
  [manager undo];
  if (result == 0 && (document->number != 0 || document->title != nil))
    result = -3;
  if (result == 0 && ([manager canUndo] || ![manager canRedo]))
    result = -4;
  if (result == 0 &&
      ![[manager redoMenuItemTitle]
          isEqualToString:[NSString stringWithUTF8String:"Redo Change"]])
    result = -5;
  [manager redo];
  if (result == 0 && (document->number != 2 || document->title != title ||
                      ![manager canUndo] || [manager canRedo]))
    result = -6;
  [manager undo];
  if (result == 0 && document->number != 0)
    result = -7;

  // Explicit groups, and a limit
  [manager setGroupsByEvent:NO];
  [manager setLevelsOfUndo:2];
  int i;
  for (i = 1; i <= 3; i++) {
    [manager beginUndoGrouping];
    [document setNumber:i scale:1];
    [manager endUndoGrouping];
  }
  if (result == 0 && [manager canRedo])
    result = -8;
  [manager undo];
  if (result == 0 && document->number != 2)
    result = -9;
  [manager undo];
  [manager undo];
  if (result == 0 && (document->number != 1 || [manager canUndo]))
    result = -10;

  [manager redo];
  [manager disableUndoRegistration];
  [document setNumber:7 scale:1];
  [manager enableUndoRegistration];
  if (result == 0 && ![manager canUndo])
    result = -11;
  [manager removeAllActionsWithTarget:document];
  if (result == 0 && ([manager canUndo] || [manager canRedo]))
    result = -12;

  [pool drain];
  return result;
}
