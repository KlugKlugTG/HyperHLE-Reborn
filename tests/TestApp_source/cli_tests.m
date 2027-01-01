/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

// This file contains the command-line automated tests. tests/integration.rs
// runs these automatically.

#include <CoreFoundation/CFBase.h>
#include <CoreFoundation/CFBundle.h>
#include <CoreFoundation/CFDictionary.h>
#include <CoreFoundation/CFNumber.h>
#include <CoreFoundation/CFRunLoop.h>
#include <CoreFoundation/CFString.h>
#include <CoreFoundation/CFTimeZone.h>
#include <CoreFoundation/CFURL.h>
#include <CoreFoundation/CFURLAccess.h>
#include <CoreFoundation/CFUUID.h>
#include <arpa/inet.h>
#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <fenv.h>
#include <fnmatch.h>
#include <glob.h>
#include <limits.h>
#include <locale.h>
#include <mach/kern_return.h>
#include <mach/mach_time.h>
#include <mach/thread_info.h>
#include <malloc/malloc.h>
#include <math.h>
#include <poll.h>
#include <pthread.h>
#include <sched.h>
#include <semaphore.h>
#include <setjmp.h>
#include <signal.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <netdb.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/sysctl.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/utsname.h>
#include <time.h>
#include <unistd.h>
#include <wchar.h>

#import "SyncTester.h"

int test_archived_view_properties(void);
int test_web_view_delegate_decides(void);
int test_table_touch_and_progress(void);
int test_UITableViewCell_nib_controls(void);
int test_ObjC_exception_catch_rethrow_cleanup(void);
int test_ObjC_exception_nested_message_dispatch(void);
int test_NSString_range_exceptions(void);
int test_GLKViewController_render_loop(void);
int test_CFHost_result_ownership(void);
int test_CFBitVector_operations(void);
int test_CGFontGetFontBBox(void);

@interface NSObject (PerformSelectorOnMainThreadTest)
- (void)performSelector:(SEL)selector withObject:(id)object afterDelay:(NSTimeInterval)delay;
+ (void)cancelPreviousPerformRequestsWithTarget:(id)target selector:(SEL)selector object:(id)object;
+ (void)cancelPreviousPerformRequestsWithTarget:(id)target;
- (void)performSelectorOnMainThread:(SEL)selector
                         withObject:(id)object
                      waitUntilDone:(BOOL)wait;
@end

@interface NSRunLoop : NSObject
+ (instancetype)currentRunLoop;
+ (instancetype)mainRunLoop;
- (BOOL)runMode:(id)mode beforeDate:(id)limitDate;
@end

@interface NSDate : NSObject
+ (instancetype)dateWithTimeIntervalSinceNow:(NSTimeInterval)seconds;
@end

extern NSString *const NSDefaultRunLoopMode;

@interface NSURL (AVPlayerItemStatusTest)
+ (instancetype)fileURLWithPath:(NSString *)path;
@end

@interface AVPlayerItem : NSObject
- (instancetype)initWithURL:(NSURL *)url;
- (NSInteger)status;
- (void)addObserver:(id)observer
         forKeyPath:(NSString *)keyPath
            options:(NSUInteger)options
            context:(void *)context;
- (void)removeObserver:(id)observer forKeyPath:(NSString *)keyPath;
@end

@interface AVPlayer : NSObject
- (instancetype)initWithPlayerItem:(AVPlayerItem *)item;
- (void)replaceCurrentItemWithPlayerItem:(AVPlayerItem *)item;
@end

@interface PlayerItemStatusObserver : NSObject {
@public
  NSUInteger changes;
  NSInteger lastStatus;
  BOOL matchingChangeValue;
}
@end

@implementation PlayerItemStatusObserver
- (void)observeValueForKeyPath:(NSString *)keyPath
                     ofObject:(AVPlayerItem *)item
                       change:(NSDictionary *)change
                      context:(void *)context {
  changes++;
  lastStatus = [item status];
  matchingChangeValue = [[change objectForKey:@"new"]
      isEqual:[NSNumber numberWithInt:lastStatus]];
}
@end

// https://developer.apple.com/documentation/avfoundation/avplayeritem/status-swift.property
@interface AVPlayerLayer : NSObject
+ (instancetype)playerLayerWithPlayer:(AVPlayer *)player;
- (NSString *)videoGravity;
- (void)setVideoGravity:(NSString *)gravity;
@end
extern NSString *const AVLayerVideoGravityResizeAspect;
extern NSString *const AVLayerVideoGravityResizeAspectFill;

// https://developer.apple.com/documentation/avfoundation/avplayerlayer/videogravity
int test_AVPlayerLayer_videoGravity(void) {
  AVPlayerLayer *layer = [AVPlayerLayer playerLayerWithPlayer:nil];
  if (![[layer videoGravity] isEqualToString:AVLayerVideoGravityResizeAspect])
    return -1;
  [layer setVideoGravity:AVLayerVideoGravityResizeAspectFill];
  if (![[layer videoGravity]
          isEqualToString:AVLayerVideoGravityResizeAspectFill])
    return -2;
  return 0;
}

int test_AVPlayerItem_preparation(void) {
  // Two mono 16-bit PCM frames at 8 kHz.
  static const uint8_t wav[] = {
      'R', 'I', 'F', 'F', 40, 0, 0, 0, 'W', 'A', 'V', 'E',
      'f', 'm', 't', ' ', 16, 0, 0, 0, 1, 0, 1, 0,
      0x40, 0x1f, 0, 0, 0x80, 0x3e, 0, 0, 2, 0, 16, 0,
      'd', 'a', 't', 'a', 4, 0, 0, 0, 0, 0, 0, 0,
  };
  char path[1024];
  const char *tmpdir = getenv("TMPDIR");
  if (!tmpdir)
    return -1;
  const int length = snprintf(path, sizeof(path), "%s/player-item-status.wav", tmpdir);
  if (length < 0 || (size_t)length >= sizeof(path))
    return -1;
  FILE *file = fopen(path, "wb");
  if (!file)
    return -2;
  const size_t written = fwrite(wav, 1, sizeof(wav), file);
  const int close_result = fclose(file);
  if (written != sizeof(wav) || close_result != 0) {
    unlink(path);
    return -3;
  }

  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSString *filename = [NSString stringWithUTF8String:path];
  NSURL *url = [NSURL fileURLWithPath:filename];
  AVPlayerItem *item = [[AVPlayerItem alloc] initWithURL:url];
  PlayerItemStatusObserver *observer = [PlayerItemStatusObserver new];
  const NSUInteger initialAndNew = (1 << 2) | (1 << 0);
  [item addObserver:observer forKeyPath:@"status" options:initialAndNew context:NULL];
  AVPlayer *player = [[AVPlayer alloc] initWithPlayerItem:item];
  int result = 0;
  if ([item status] != 0 || observer->changes != 1 ||
      observer->lastStatus != 0 || !observer->matchingChangeValue)
    result = -4;
  [[NSRunLoop mainRunLoop] runMode:NSDefaultRunLoopMode
                       beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.01]];
  if (!result && ([item status] != 1 || observer->changes != 2 ||
                  observer->lastStatus != 1 || !observer->matchingChangeValue))
    result = -5;

  [item removeObserver:observer forKeyPath:@"status"];
  NSURL *missingURL = [NSURL fileURLWithPath:
      [NSString stringWithFormat:@"%@-missing", filename]];
  AVPlayerItem *missing = [[AVPlayerItem alloc] initWithURL:missingURL];
  observer->changes = 0;
  [missing addObserver:observer forKeyPath:@"status" options:initialAndNew context:NULL];
  [player replaceCurrentItemWithPlayerItem:missing];
  if (!result && ([missing status] != 0 || observer->changes != 1 ||
                  observer->lastStatus != 0 || !observer->matchingChangeValue))
    result = -6;
  [[NSRunLoop mainRunLoop] runMode:NSDefaultRunLoopMode
                       beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.01]];
  if (!result && ([missing status] != 2 || observer->changes != 2 ||
                  observer->lastStatus != 2 || !observer->matchingChangeValue))
    result = -7;

  [missing removeObserver:observer forKeyPath:@"status"];
  [player release];
  [missing release];
  [item release];
  [observer release];
  [pool drain];
  unlink(path);
  return result;
}

// NSDecimal.h on 32-bit iOS. Exercise the structure return, by-value
// argument and in-place rounding through the guest ABI.
typedef struct {
  uint32_t flags;
  uint16_t limbs[8];
} GuestDecimal;

@interface NSNumber (DecimalProbe)
+ (id)decimalNumberWithString:(NSString *)value;
+ (id)decimalNumberWithDecimal:(GuestDecimal)value;
- (GuestDecimal)decimalValue;
@end

static int test_calculate_expression(void) {
  void *library = dlopen("/System/Library/PrivateFrameworks/Calculate.framework/"
                         "Calculate", RTLD_LAZY);
  if (!library)
    return -1;
  int (*evaluate)(const char *, int, int, char *) =
      dlsym(library, "CalculatePerformExpression");
  char answer[1024] = {0};
  int result = 0;
  if (!evaluate || !evaluate("(2+3)*4", 12, 1, answer) ||
      strcmp(answer, "20") != 0)
    result = -2;
  else if (evaluate("1/0", 12, 1, answer) || answer[0] != 0)
    result = -3;
  dlclose(library);
  return result;
}

static int test_decimal_round_trip(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  Class cls = objc_getClass("NSDecimalNumber");
  void (*roundDecimal)(GuestDecimal *, const GuestDecimal *, int, unsigned) =
      dlsym(RTLD_DEFAULT, "NSDecimalRound");
  NSString *(*stringDecimal)(const GuestDecimal *, id) =
      dlsym(RTLD_DEFAULT, "NSDecimalString");
  int result = -1;
  if (cls && roundDecimal && stringDecimal) {
    NSNumber *number = [cls decimalNumberWithString:@"123456789012345678.125"];
    GuestDecimal decimal = [number decimalValue];
    roundDecimal(&decimal, &decimal, 2, 3);
    NSNumber *copy = [cls decimalNumberWithDecimal:decimal];
    if ([stringDecimal(&decimal, nil) isEqual:@"123456789012345678.12"] &&
        [[copy stringValue] isEqual:@"123456789012345678.12"])
      result = 0;
  }
  [pool drain];
  return result;
}

@interface ApplicationStorageProbe : UIApplication {
@public
  void *engine;
  unsigned long marker;
  unsigned char bytes[48];
}
@end
@implementation ApplicationStorageProbe
@end

// Even a singleton's guest subclass needs zeroed storage for its own ivars.
// https://developer.apple.com/documentation/uikit/uiapplicationmain(_:_:_:_:)
int test_UIApplication_subclass_storage(void) {
  ApplicationStorageProbe *app = [ApplicationStorageProbe alloc];
  NSObject *neighbour = [NSObject new];
  int result = 0;
  if (app->engine != NULL || app->marker != 0)
    result = -1;
  for (unsigned i = 0; i < sizeof(app->bytes); i++) {
    if (app->bytes[i] != 0)
      result = -2;
  }
  app->engine = app;
  app->marker = 0x12345678;
  memset(app->bytes, 0xa5, sizeof(app->bytes));
  if ([neighbour class] != [NSObject class] || app->engine != app ||
      app->marker != 0x12345678)
    result = -3;
  [neighbour release];
  [app release];
  return result;
}

@interface UITextField : UIControl
- (void)setDelegate:(id)delegate;
- (void)insertText:(NSString *)text;
- (NSString *)text;
- (void)setText:(NSString *)text;
- (void)selectAll:(id)sender;
- (BOOL)isEditing;
@end

// A field's value is still readable if an editing-ended callback replaces it.
static int test_UITextField_text_snapshot_and_selection(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UITextField *field = [[UITextField alloc] initWithFrame:(CGRect){{0, 0}, {160, 22}}];
  [field insertText:@"first"];
  NSString *snapshot = [field text];
  [field selectAll:nil];
  [field insertText:@"second"];
  int result = [snapshot isEqual:@"first"] && [[field text] isEqual:@"second"] ? 0 : -1;
  [field release];
  [pool drain];
  return result;
}

@interface UIAlertView : UIView
- (instancetype)initWithTitle:(NSString *)title
                      message:(NSString *)message
                     delegate:(id)delegate
            cancelButtonTitle:(NSString *)cancelTitle
            otherButtonTitles:(NSString *)otherTitle, ...;
- (void)show;
- (BOOL)isVisible;
@end

@interface TextAlertDelegate : NSObject {
@public
  BOOL allowReturn;
  NSUInteger returnCount;
  NSInteger clickedIndex;
}
@end

@implementation TextAlertDelegate
- (BOOL)textFieldShouldReturn:(UITextField *)field {
  returnCount++;
  return allowReturn && [[field text] isEqualToString:@"Profile"];
}
- (void)alertView:(UIAlertView *)alert clickedButtonAtIndex:(NSInteger)index {
  clickedIndex = index;
}
@end

// https://developer.apple.com/documentation/uikit/uitextfielddelegate/textfieldshouldreturn(_:)
int test_UITextField_return_in_alert(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  TextAlertDelegate *delegate = [TextAlertDelegate new];
  delegate->clickedIndex = -1;
  UIAlertView *alert = [[UIAlertView alloc] initWithTitle:@"Enter name"
                                                 message:@""
                                                delegate:delegate
                                       cancelButtonTitle:@"Cancel"
                                       otherButtonTitles:@"Save", nil];
  UITextField *field = [[UITextField alloc]
      initWithFrame:(CGRect){{0, 0}, {200, 30}}];
  [field setDelegate:delegate];
  [alert addSubview:field];
  [alert show];
  [field insertText:@"Profile\n"];
  int result = 0;
  if (delegate->returnCount != 1 || delegate->clickedIndex != -1 ||
      ![alert isVisible] || ![field isEditing] ||
      ![[field text] isEqualToString:@"Profile"])
    result = -1;
  delegate->allowReturn = YES;
  [field insertText:@"\n"];
  if (result == 0 &&
      (delegate->returnCount != 2 || delegate->clickedIndex != 1 ||
       [alert isVisible] || [field isEditing]))
    result = -2;
  [alert release];
  [field release];
  [delegate release];
  [pool drain];
  return result;
}

@interface UIAlertView (AlertTest)
- (NSInteger)numberOfButtons;
- (NSString *)buttonTitleAtIndex:(NSInteger)index;
- (NSInteger)firstOtherButtonIndex;
- (NSInteger)cancelButtonIndex;
- (void)dismissWithClickedButtonIndex:(NSInteger)index animated:(BOOL)animated;
@end

@interface AlertDelegate : NSObject {
@public
  int clicks;
  NSInteger willDismiss, didDismiss;
}
@end
@implementation AlertDelegate
- (void)alertView:(UIAlertView *)alert clickedButtonAtIndex:(NSInteger)index {
  clicks++;
}
- (void)alertView:(UIAlertView *)alert willDismissWithButtonIndex:(NSInteger)index {
  willDismiss = index;
}
- (void)alertView:(UIAlertView *)alert didDismissWithButtonIndex:(NSInteger)index {
  didDismiss = index;
}
@end

// -show returns at once, all of the "other" titles count, and an app that
// dismisses the alert itself isn't told about a click.
// https://developer.apple.com/documentation/uikit/uialertview
// The messages that a view gets when its superview or window changes.
// https://developer.apple.com/documentation/uikit/uiview/didmovetosuperview()
static NSMutableString *moveLog;
@interface MoveProbeView : UIView
@end
@implementation MoveProbeView
- (void)willMoveToSuperview:(UIView *)view {
  [moveLog appendString:view ? @"s+" : @"s-"];
}
- (void)didMoveToSuperview {
  [moveLog appendString:[self superview] ? @"S+" : @"S-"];
}
- (void)willMoveToWindow:(UIWindow *)window {
  [moveLog appendString:window ? @"w+" : @"w-"];
}
- (void)didMoveToWindow {
  [moveLog appendString:[self window] ? @"W+" : @"W-"];
}
- (void)didAddSubview:(UIView *)view {
  [moveLog appendString:[view superview] == self ? @"A" : @"?"];
}
- (void)willRemoveSubview:(UIView *)view {
  [moveLog appendString:[view superview] == self ? @"R" : @"?"];
}
@end

int test_UIView_move_notifications(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  CGRect frame = {{0, 0}, {10, 10}};
  moveLog = [NSMutableString string];
  UIWindow *window = [[UIWindow alloc] initWithFrame:frame];
  MoveProbeView *parent = [[MoveProbeView alloc] initWithFrame:frame];
  MoveProbeView *child = [[MoveProbeView alloc] initWithFrame:frame];
  UIView *plain = [[UIView alloc] initWithFrame:frame];
  int result = 0;
  if ([window window] != window)
    result = -1;
  // Without a window only the superview changes.
  [parent addSubview:child];
  if (![moveLog isEqualToString:@"s+S+A"])
    result = -2;
  // Moving within the superview isn't reported.
  [moveLog setString:@""];
  [parent insertSubview:plain atIndex:0];
  [moveLog setString:@""];
  [parent addSubview:child];
  [parent insertSubview:child belowSubview:plain];
  if (![moveLog isEqualToString:@""] ||
      [[parent subviews] objectAtIndex:0] != child)
    result = -3;
  // Everything inside learns about the window.
  [window insertSubview:parent atIndex:5];
  if (![moveLog isEqualToString:@"w+w+s+W+W+S+"])
    result = -4;
  [moveLog setString:@""];
  [child removeFromSuperview];
  if (![moveLog isEqualToString:@"Rw-s-W-S-"])
    result = -5;
  [moveLog setString:@""];
  [child removeFromSuperview];
  [parent insertSubview:child aboveSubview:plain];
  if (![moveLog isEqualToString:@"w+s+W+S+A"])
    result = -6;
  [parent removeFromSuperview];
  [child release];
  [plain release];
  [parent release];
  [window release];
  [pool drain];
  return result;
}

int test_UIAlertView(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  AlertDelegate *delegate = [AlertDelegate new];
  delegate->willDismiss = delegate->didDismiss = -1;
  UIAlertView *alert = [[UIAlertView alloc] initWithTitle:@"Title"
                                                 message:@"Message"
                                                delegate:delegate
                                       cancelButtonTitle:@"Cancel"
                                       otherButtonTitles:@"One", @"Two", nil];
  int result = 0;
  if ([alert numberOfButtons] != 3 ||
      ![[alert buttonTitleAtIndex:2] isEqualToString:@"Two"] ||
      [alert buttonTitleAtIndex:3] != nil || [alert cancelButtonIndex] != 0 ||
      [alert firstOtherButtonIndex] != 1)
    result = -1;
  if ([alert isVisible])
    result = -2;
  UIView *extra = [[UIView alloc] initWithFrame:(CGRect){{0, 0}, {10, 10}}];
  [alert addSubview:extra];
  [alert show];
  if (![alert isVisible] || [extra superview] != alert ||
      [alert bounds].size.width == 0)
    result = -3;
  [alert dismissWithClickedButtonIndex:2 animated:NO];
  if ([alert isVisible] || [alert superview] != nil || delegate->clicks != 0 ||
      delegate->willDismiss != 2 || delegate->didDismiss != 2)
    result = -4;
  [extra release];
  [alert release];
  [delegate release];
  [pool drain];
  return result;
}

@interface NSObject (IvarCodingTest)
- (void)setValue:(id)value forKey:(NSString *)key;
@end

@interface IvarCoding : NSObject {
@public
  float speed;
  int _count;
  BOOL isOpen;
  double exact;
  id object;
}
@end
@implementation IvarCoding
- (void)dealloc {
  [object release];
  [super dealloc];
}
@end

// Without a setter, key-value coding stores the unwrapped value.
// https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/KeyValueCoding/SearchImplementation.html
// An object pool like the one of the Sparrow framework: +allocWithZone: makes
// objects with NSAllocateObject, and -dealloc keeps them for later.
// https://github.com/PrimaryFeather/Sparrow-Framework/blob/v1.4/sparrow/src/Classes/SPPoolObject.m
id NSAllocateObject(Class, NSUInteger, void *);
void NSDeallocateObject(id);

@interface PoolObject : NSObject {
@public
  PoolObject *next;
  int value;
}
@end
static PoolObject *pool_object_free;
static int pool_object_created, pool_object_recycled;
@implementation PoolObject
+ (id)allocWithZone:(void *)zone {
  if (!pool_object_free) {
    pool_object_created++;
    return NSAllocateObject(self, 0, NULL);
  }
  PoolObject *object = pool_object_free;
  pool_object_free = object->next;
  object->next = nil;
  object->value = 0;
  return object;
}
- (void)dealloc {
  pool_object_recycled++;
  next = pool_object_free;
  pool_object_free = self;
  // -[super dealloc] is called when the pool is purged.
  if (0)
    [super dealloc];
}
@end

// The same for a class whose superclass is not NSObject.
@interface PooledData : NSMutableArray
@end
@implementation PooledData
+ (id)allocWithZone:(void *)zone {
  return NSAllocateObject(self, 0, NULL);
}
@end

int test_NSAllocateObject_pool(void) {
  PoolObject *first = [[PoolObject alloc] init];
  if (!first || first->value || [first retainCount] != 1)
    return -1;
  first->value = 5;
  for (int i = 1; i <= 3; i++) {
    [first retain];
    [first release];
    [first release];
    if (pool_object_recycled != i)
      return -2;
    PoolObject *again = [[PoolObject alloc] init];
    if (again != first || again->value || [again retainCount] != 1)
      return -3;
  }
  PoolObject *second = [[PoolObject alloc] init];
  if (second == first || pool_object_created != 2)
    return -4;
  NSDeallocateObject(second);
  return 0;
}

int test_NSAllocateObject_builtin_superclass(void) {
  PooledData *array = [[PooledData alloc] init];
  [array addObject:@"a"];
  int result = [array count] == 1 ? 0 : -1;
  [array release];
  return result;
}

// libpng 1.6 opens its stream with windowBits 0 and reuses it for the next
// image with inflateReset2.
// https://github.com/madler/zlib/blob/v1.2.5/zlib.h
int test_inflate_window_from_header(void) {
  struct {
    const unsigned char *next_in;
    unsigned avail_in;
    unsigned long total_in;
    unsigned char *next_out;
    unsigned avail_out;
    unsigned long total_out;
    const char *msg;
    void *state;
    void *(*zalloc)(void *, unsigned, unsigned);
    void (*zfree)(void *, void *);
    void *opaque;
    int data_type;
    unsigned long adler, reserved;
  } stream;
  void *zlib = dlopen("/usr/lib/libz.dylib", RTLD_LAZY);
  if (!zlib)
    return -1;
  int (*compress)(void *, unsigned long *, const void *, unsigned long) =
      dlsym(zlib, "compress");
  int (*init)(void *, int, const char *, int) = dlsym(zlib, "inflateInit2_");
  int (*reset)(void *, int) = dlsym(zlib, "inflateReset2");
  int (*inflate)(void *, int) = dlsym(zlib, "inflate");
  int (*end)(void *) = dlsym(zlib, "inflateEnd");
  if (!compress || !init || !reset || !inflate || !end)
    return -2;

  static unsigned char data[5000], packed[6000], unpacked[5000];
  for (int i = 0; i < sizeof(data); i++)
    data[i] = i * i >> 5;
  unsigned long packed_size = sizeof(packed);
  if (compress(packed, &packed_size, data, sizeof(data)))
    return -3;

  memset(&stream, 0, sizeof(stream));
  if (init(&stream, 0, "1.2.5", sizeof(stream)))
    return -4;
  // zlib stream, the same again, raw deflate, zlib stream
  const int window_bits[] = {0, 0, -12, 0};
  for (int i = 0; i < 4; i++) {
    if (i && reset(&stream, window_bits[i]))
      return -5;
    int raw = window_bits[i] < 0;
    memset(unpacked, 0, sizeof(unpacked));
    stream.next_in = packed + (raw ? 2 : 0);
    stream.avail_in = packed_size - (raw ? 2 : 0);
    stream.next_out = unpacked;
    // In two steps, so that the stream needs its window.
    stream.avail_out = 1000;
    if (inflate(&stream, 0))
      return -6;
    stream.avail_out = sizeof(unpacked) - 1000;
    if (inflate(&stream, 0) != 1 || stream.total_out != sizeof(data))
      return -7;
    if (memcmp(data, unpacked, sizeof(data)))
      return -8;
  }
  if (reset(&stream, 7) != -2 || reset(NULL, 0) != -2)
    return -9;
  return end(&stream);
}

// A string becomes a number for a scalar property, as Foundation asks the
// value for -floatValue and so on. Games set up objects from XML like that.
// https://github.com/cjwl/cocotron/blob/master/Foundation/NSKeyValueCoding/NSKeyValueCoding.m
@interface SetterCoding : NSObject {
@public
  float _size;
  double _exact;
  int _frames;
  unsigned short _small;
  BOOL _open, _closed;
  NSString *_title;
}
@end
@implementation SetterCoding
- (void)setSize:(float)value {
  _size = value * 2;
}
- (void)setExact:(double)value {
  _exact = value * 2;
}
- (void)setFrames:(int)value {
  _frames = value * 2;
}
- (void)setSmall:(unsigned short)value {
  _small = value * 2;
}
- (void)setOpen:(BOOL)value {
  _open = value;
}
- (void)setClosed:(BOOL)value {
  _closed = value;
}
- (void)setTitle:(NSString *)value {
  _title = value;
}
@end

int test_KVC_strings_for_scalar_setters(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  SetterCoding *coding = [SetterCoding new];
  coding->_closed = YES;
  [coding setValue:@"0.25" forKey:@"size"];
  [coding setValue:@"-1.5" forKey:@"exact"];
  [coding setValue:@"29" forKey:@"frames"];
  [coding setValue:@"7" forKey:@"small"];
  [coding setValue:@"YES" forKey:@"open"];
  [coding setValue:@"0" forKey:@"closed"];
  [coding setValue:@"12" forKey:@"title"];
  int result = 0;
  if (coding->_size != 0.5f || coding->_exact != -3)
    result = -1;
  else if (coding->_frames != 58 || coding->_small != 14)
    result = -2;
  else if (coding->_open != YES || coding->_closed != NO)
    result = -3;
  else if (![coding->_title isEqual:@"12"])
    result = -4;
  [coding release];
  [pool drain];
  return result;
}

// A signature is checked with the public key of a certificate, as GameSalad
// games do it with their license. Both made with "openssl".
// https://developer.apple.com/documentation/security/1618123-seckeyrawverify
static const char testCertificate[] =
    "MIICUjCCAbugAwIBAgIUCxsTzLAMb8ppvg5fpsj1XnOtG4EwDQYJKoZIhvcNAQEFBQAw"
    "OzELMAkGA1UEBhMCVVMxETAPBgNVBAoMCEh5cGVySExFMRkwFwYDVQQDDBBUZXN0IGNl"
    "cnRpZmljYXRlMB4XDTI2MTIzMTA3MTMxNloXDTM2MTIyODA3MTMxNlowOzELMAkGA1UE"
    "BhMCVVMxETAPBgNVBAoMCEh5cGVySExFMRkwFwYDVQQDDBBUZXN0IGNlcnRpZmljYXRl"
    "MIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQCnxb3j+a0rFm7GLhQd4E4TT0Wb7CPc"
    "OZOv0UwPbAb8jBLPqQ4sMLWS0wh3Tx80ggu/a68vmKIWz4A735zHDq2u1Yf7rvF8Ljte"
    "eopgcIlQNYvNzmTBBqo+8BkSLuTMFNh+sUREqs0PCevkiRcHTfpj6oqMnIuugv+vz5AF"
    "jsC6hwIDAQABo1MwUTAdBgNVHQ4EFgQU5TZvRpgQ4vQlHcwcm0gRff1ZxwgwHwYDVR0j"
    "BBgwFoAU5TZvRpgQ4vQlHcwcm0gRff1ZxwgwDwYDVR0TAQH/BAUwAwEB/zANBgkqhkiG"
    "9w0BAQUFAAOBgQAkfpYVjL4fTOOvC3T8kMATS7fgSepKaTWdAbB6suzQ4El3Awfy3+jD"
    "p50PhiO0HnleBBlGcBrNQYW0M5xcep6/QaKPLIdL7hbouYERr1yM5QdDDdJWdASzQYP5"
    "Kloc4bx+PnhGZo/jq+nFMyGIRweJfVesuI+ki1m2VV5PSxLOBA==";
static const char testSignature[] =
    "bsJELd2MDD0GCaD5PtJusB3qxcpc5jGEpajgUuAdz31AucgPHRhFRkKBn1MyuIyzM8pc"
    "6xQGbmf/mHsEw8zXhCOoyFrImrigm4uc2VQS7cD/qiqe1+kVaz6/n55EsrMvvJ4yIV3g"
    "tUxVUHtLuPnkVHUCD/bJLN4p7mx/rrtuxlU=";

@interface NSData (SignatureTest)
- (id)initWithBase64Encoding:(NSString *)string;
@end

int test_SecKeyRawVerify(void) {
  void *security = dlopen("/System/Library/Frameworks/Security.framework/"
                          "Security",
                          RTLD_LAZY);
  void *(*createCertificate)(void *, NSData *) =
      dlsym(security, "SecCertificateCreateWithData");
  NSString *(*copySummary)(void *) =
      dlsym(security, "SecCertificateCopySubjectSummary");
  int (*createTrust)(void *, void *, void **) =
      dlsym(security, "SecTrustCreateWithCertificates");
  int (*evaluate)(void *, unsigned *) = dlsym(security, "SecTrustEvaluate");
  void *(*copyKey)(void *) = dlsym(security, "SecTrustCopyPublicKey");
  unsigned long (*blockSize)(void *) = dlsym(security, "SecKeyGetBlockSize");
  int (*verify)(void *, unsigned, const void *, unsigned long, const void *,
                unsigned long) = dlsym(security, "SecKeyRawVerify");
  if (!createCertificate || !copySummary || !createTrust || !evaluate ||
      !copyKey || !blockSize || !verify)
    return -1;

  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSData *data = [[NSData alloc]
      initWithBase64Encoding:[NSString
                                 stringWithUTF8String:testCertificate]];
  NSData *signature = [[NSData alloc]
      initWithBase64Encoding:[NSString stringWithUTF8String:testSignature]];
  void *certificate = createCertificate(NULL, data);
  if (!certificate || createCertificate(NULL, signature))
    return -2;
  NSString *summary = copySummary(certificate);
  if (![summary isEqual:@"Test certificate"])
    return -3;
  [summary release];
  void *trust = NULL;
  id certificates = [NSArray arrayWithObjects:(id)certificate, nil];
  if (createTrust(certificates, NULL, &trust) || !trust)
    return -4;
  unsigned trustResult;
  if (evaluate(trust, &trustResult))
    return -5;
  void *key = copyKey(trust);
  if (!key || blockSize(key) != 128)
    return -6;
  // SHA-1 of "license", kSecPaddingPKCS1SHA1
  unsigned char hash[20];
  unsigned char *(*sha1)(const void *, unsigned, unsigned char *) =
      dlsym(RTLD_DEFAULT, "CC_SHA1");
  sha1("license", 7, hash);
  if (verify(key, 0x8002, hash, 20, [signature bytes], [signature length]))
    return -7;
  hash[3] ^= 1;
  if (verify(key, 0x8002, hash, 20, [signature bytes], [signature length]) !=
      -9809)
    return -8;
  [(id)key release];
  [(id)trust release];
  [(id)certificate release];
  [signature release];
  [data release];
  [pool drain];
  return 0;
}

int test_KVC_instance_variables(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  IvarCoding *coding = [IvarCoding new];
  [coding setValue:[NSNumber numberWithFloat:2.5f] forKey:@"speed"];
  [coding setValue:[NSNumber numberWithInt:-7] forKey:@"count"];
  [coding setValue:[NSNumber numberWithBool:YES] forKey:@"open"];
  [coding setValue:[NSNumber numberWithDouble:0.1] forKey:@"exact"];
  int result = 0;
  if (coding->speed != 2.5f || coding->_count != -7 || coding->isOpen != YES ||
      coding->exact != 0.1)
    result = -1;
  if (![[coding valueForKey:@"speed"]
          isEqual:[NSNumber numberWithFloat:2.5f]])
    result = -2;
  NSObject *value = [NSObject new];
  [coding setValue:value forKey:@"object"];
  if (coding->object != value || [value retainCount] != 2)
    result = -3;
  [coding setValue:nil forKey:@"object"];
  if (coding->object != nil || [value retainCount] != 1)
    result = -4;
  [value release];
  [coding release];
  [pool drain];
  return result;
}

@interface NibTopLevelProbe : NSObject
- (id)initWithCoder:(id)coder;
@end
static int nibProbeAwakes;
static int nibOwnerAwakes;
@implementation NibTopLevelProbe
- (id)initWithCoder:(id)coder { return self; }
- (void)awakeFromNib { nibProbeAwakes++; }
@end

@interface NibOwnerProbe : NSObject
@end
@implementation NibOwnerProbe
- (void)awakeFromNib { nibOwnerAwakes++; }
@end

// A compiled nib's top-level array includes placeholder entries, but UIKit's
// returned array contains only the objects it instantiated. InAppSettingsKit
// expects the first returned object to be its cell, not File's Owner.
// https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/LoadingResources/CocoaNibs/CocoaNibs.html
int test_UINib_top_level_objects_exclude_proxies(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  NSObject *owner = [NibOwnerProbe new];
  nibProbeAwakes = nibOwnerAwakes = 0;
  NSArray *objects = [[NSBundle mainBundle] loadNibNamed:@"ProxyTopLevel" owner:owner options:nil];
  int result = 0;
  if ([objects count] != 1)
    result = -1;
  else if ([[objects objectAtIndex:0] class] != [NibTopLevelProbe class])
    result = -2;
  else if (nibProbeAwakes != 1 || nibOwnerAwakes != 0)
    result = -3;
  [owner release];
  [pool drain];
  return result;
}

@interface UIApplication (NibWindowTest)
- (UIWindow *)keyWindow;
@end
@interface UIWindow (NibWindowTest)
- (BOOL)isKeyWindow;
- (void)makeKeyWindow;
- (void)becomeKeyWindow;
- (void)resignKeyWindow;
@end
@interface UIWindow (RootViewControllerTest)
- (void)setRootViewController:(id)controller;
@end

static int windowBecameKey, windowResignedKey;
static int nibWindowAwakes;
static int nibWindowAwakeVisible;
@interface NibWindowProbe : UIWindow
@end
@implementation NibWindowProbe
- (void)becomeKeyWindow {
  [super becomeKeyWindow];
  if ([self isKeyWindow])
    windowBecameKey++;
}
- (void)resignKeyWindow {
  [super resignKeyWindow];
  if (![self isKeyWindow])
    windowResignedKey++;
}
- (void)awakeFromNib {
  nibWindowAwakes++;
  if (![self isHidden] || [self isKeyWindow])
    nibWindowAwakeVisible++;
}
@end

// Launch-visible windows must become key after outlets and awakeFromNib,
// while windows omitted from UINibVisibleWindowsKey must remain hidden.
// https://github.com/OdNairy/UINibDecoder/blob/1421faf6cfa6a2f47729e02c5a3d116b529d44d4/TestNib/TestNib/NibDecoder/AANib.m
int test_UINib_visible_windows_become_key(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  NSObject *owner = [NSObject new];
  windowBecameKey = windowResignedKey = 0;
  nibWindowAwakes = nibWindowAwakeVisible = 0;
  NSArray *objects = [[NSBundle mainBundle] loadNibNamed:@"LaunchWindows" owner:owner options:nil];
  int result = 0;
  if ([objects count] != 2) {
    result = -1;
  } else {
    UIWindow *visible = [objects objectAtIndex:0];
    UIWindow *hidden = [objects objectAtIndex:1];
    if ([visible isHidden] || ![visible isKeyWindow])
      result = -2;
    else if ([[UIApplication sharedApplication] keyWindow] != visible)
      result = -3;
    else if (![hidden isHidden] || [hidden isKeyWindow])
      result = -4;
    else if (nibWindowAwakes != 2 || nibWindowAwakeVisible != 0)
      result = -5;
    else {
      // https://developer.apple.com/documentation/uikit/uiwindow/resignkey()
      [visible makeKeyWindow];
      if (windowBecameKey != 1 || windowResignedKey != 0)
        result = -6;
      [hidden setHidden:NO];
      [hidden makeKeyWindow];
      if (windowBecameKey != 2 || windowResignedKey != 1)
        result = -7;
      [visible makeKeyWindow];
      [hidden setHidden:YES];
    }
  }
  [owner release];
  [pool drain];
  return result;
}

@interface UIViewController : NSObject
- (BOOL)shouldAutorotateToInterfaceOrientation:(int)orientation;
- (instancetype)initWithNibName:(id)name bundle:(id)bundle;
- (id)initWithCoder:(id)coder;
- (id)nibName;
- (UIView *)view;
- (void)setView:(UIView *)view;
- (BOOL)isViewLoaded;
- (void)setTitle:(NSString *)title;
- (NSString *)title;
- (id)navigationItem;
- (UIViewController *)parentViewController;
- (BOOL)wantsFullScreenLayout;
- (void)setWantsFullScreenLayout:(BOOL)wants;
- (void)presentModalViewController:(UIViewController *)controller animated:(BOOL)animated;
- (void)dismissModalViewControllerAnimated:(BOOL)animated;
@end

@interface ModalAppearanceProbe : UIViewController {
@public
  int transitions;
}
@end

@implementation ModalAppearanceProbe
- (void)viewWillDisappear:(BOOL)animated { transitions = 1; }
- (void)viewDidDisappear:(BOOL)animated { transitions = transitions * 10 + 2; }
- (void)viewWillAppear:(BOOL)animated { transitions = transitions * 10 + 3; }
- (void)viewDidAppear:(BOOL)animated { transitions = transitions * 10 + 4; }
@end

@interface WindowAppearanceProbe : UIViewController {
@public
  int transitions;
}
@end

@implementation WindowAppearanceProbe
- (void)viewWillAppear:(BOOL)animated { transitions = transitions * 10 + 1; }
- (void)viewDidAppear:(BOOL)animated {
  transitions = transitions * 10 + ([[self view] superview] ? 2 : 9);
}
- (void)viewWillDisappear:(BOOL)animated { transitions = transitions * 10 + 3; }
- (void)viewDidDisappear:(BOOL)animated {
  transitions = transitions * 10 + ([[self view] superview] ? 9 : 4);
}
@end

// Controllers are told when their view enters or leaves a window, also if an
// app put it in a container view of its own. Dragon's Lair stores the place for
// its other screens in -viewDidAppear:.
// https://developer.apple.com/documentation/uikit/uiviewcontroller/viewdidappear(_:)
// https://github.com/BigZaphod/Chameleon/blob/master/UIKit/Classes/UIView.m
int test_UIViewController_appearance_in_window(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UIWindow *window = [[UIWindow alloc] initWithFrame:CGRectMake(0, 0, 320, 480)];
  UIView *container = [[UIView alloc] initWithFrame:CGRectMake(0, 0, 320, 480)];
  WindowAppearanceProbe *outer = [[WindowAppearanceProbe alloc] initWithNibName:nil bundle:nil];
  WindowAppearanceProbe *inner = [[WindowAppearanceProbe alloc] initWithNibName:nil bundle:nil];
  int result = 0;

  [container addSubview:[outer view]];
  if (outer->transitions != 0)
    result = -1;
  // The container brings the view with it.
  [window addSubview:container];
  if (!result && outer->transitions != 12)
    result = -2;
  // Not a change of the window.
  [container addSubview:[outer view]];
  if (!result && outer->transitions != 12)
    result = -3;
  // The outer controller is responsible for this one.
  [[outer view] addSubview:[inner view]];
  if (!result && inner->transitions != 0)
    result = -4;
  [[inner view] removeFromSuperview];
  if (!result && (inner->transitions != 0 || outer->transitions != 12))
    result = -5;
  [[outer view] removeFromSuperview];
  if (!result && outer->transitions != 1234)
    result = -6;
  // Directly in the window, in all ways to add it, and only once.
  outer->transitions = 0;
  [window addSubview:[outer view]];
  [window addSubview:[outer view]];
  if (!result && outer->transitions != 12)
    result = -7;
  [[outer view] removeFromSuperview];
  if (!result && outer->transitions != 1234)
    result = -8;
  outer->transitions = 0;
  [window insertSubview:[outer view] atIndex:0];
  if (!result && outer->transitions != 12)
    result = -9;
  [[outer view] removeFromSuperview];

  [inner release];
  [outer release];
  [container release];
  [window release];
  [pool drain];
  return result;
}

@interface UINavigationController : UIViewController
- (instancetype)initWithRootViewController:(UIViewController *)controller;
- (UIViewController *)topViewController;
- (void)pushViewController:(UIViewController *)controller animated:(BOOL)animated;
- (UIViewController *)popViewControllerAnimated:(BOOL)animated;
- (id)navigationBar;
- (void)setNavigationBarHidden:(BOOL)hidden animated:(BOOL)animated;
@end

@interface UINavigationItem : NSObject
- (void)setRightBarButtonItem:(id)item;
@end

@interface UINavigationBar : UIView
- (id)topItem;
- (id)popNavigationItemAnimated:(BOOL)animated;
@end

@interface UIBarButtonItem : NSObject
- (instancetype)initWithBarButtonSystemItem:(NSInteger)item target:(id)target action:(SEL)action;
@end

// HyperHLE disables the ad SDKs apps contain. Their objects must exist all the
// same: a nil banner makes MonoTouch throw, and can't be put in an array.
@interface GADTestBanner : UIView
- (id)initWithAdSize:(int)size origin:(CGPoint)origin;
- (int)loadAd;
@end
@implementation GADTestBanner
- (id)initWithAdSize:(int)size origin:(CGPoint)origin {
  return nil;
}
- (int)loadAd {
  return 1;
}
@end
// A class of the app itself still works.
@interface OwnTestBanner : GADTestBanner {
@public
  int loaded;
}
@end
@implementation OwnTestBanner
- (id)init {
  if ((self = [super initWithAdSize:3 origin:CGPointMake(1, 2)]))
    loaded = 5;
  return self;
}
- (int)loadAd {
  return loaded + [super loadAd];
}
@end
@interface GADTestScreen : UIViewController
@end
@implementation GADTestScreen
@end

int test_disabled_ad_classes(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  GADTestBanner *banner =
      [[GADTestBanner alloc] initWithAdSize:3 origin:CGPointMake(1, 2)];
  if (banner == nil || [banner loadAd] != 0)
    return -1;
  [banner setFrame:CGRectMake(0, 0, 50, 50)];
  if ([banner frame].size.width != 50)
    return -2;
  UIView *parent = [[UIView alloc] initWithFrame:CGRectMake(0, 0, 100, 100)];
  [parent addSubview:banner];
  if ([banner superview] != parent)
    return -3;
  // Nothing can be seen there, so it isn't in the way of touches.
  if ([parent hitTest:CGPointMake(10, 10) withEvent:nil] != parent)
    return -4;
  // An empty screen could not be left.
  if ([[GADTestScreen alloc] init] != nil)
    return -5;
  OwnTestBanner *own = [[OwnTestBanner alloc] init];
  if (own == nil || [own loadAd] != 5)
    return -6;
  [own release];
  [banner removeFromSuperview];
  [banner release];
  [parent release];
  [pool drain];
  return 0;
}

@interface UIView (AutoresizingTest)
- (void)setAutoresizingMask:(NSUInteger)mask;
- (void)setNeedsLayout;
- (void)layoutIfNeeded;
@end

// https://developer.apple.com/documentation/uikit/uiview/autoresizingmask-swift.property
int test_UIView_flexible_margins(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UIView *parent = [[UIView alloc] initWithFrame:CGRectMake(0, 0, 300, 300)];
  UIView *child = [[UIView alloc] initWithFrame:CGRectMake(40, 160, 100, 100)];
  [child setAutoresizingMask:1 | 4 | 8 | 32];
  [parent addSubview:child];
  [parent setNeedsLayout];
  [parent layoutIfNeeded];
  int result = 0;
  CGRect frame = [child frame];
  if (frame.origin.x != 40 || frame.origin.y != 160)
    result = -1;
  [parent setBounds:CGRectMake(0, 0, 400, 400)];
  [parent layoutIfNeeded];
  [parent setNeedsLayout];
  [parent layoutIfNeeded];
  frame = [child frame];
  if (frame.origin.x != 60 || frame.origin.y != 240 ||
      frame.size.width != 100 || frame.size.height != 100)
    result = -2;
  if ([parent hitTest:CGPointMake(70, 250) withEvent:nil] != child)
    result = -3;
  [child release];
  [parent release];
  [pool release];
  return result;
}

@interface UIView (NavigationLayoutTest)
- (UIView *)superview;
@end

@interface LandscapeNavigationProbe : UIViewController
@end
@implementation LandscapeNavigationProbe
- (BOOL)shouldAutorotateToInterfaceOrientation:(int)orientation {
  return orientation == 4;
}
@end

// Before iOS 6, only the first view in a window is rotated with the interface.
// Apps like Red Ball add the next one, remove the first one, and rotate the
// view themselves, starting from the geometry in its nib.
// https://developer.apple.com/library/archive/qa/qa1688/_index.html
int test_UIWindow_app_rotates_next_view(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UIWindow *window = [[UIWindow alloc] initWithFrame:CGRectMake(0, 0, 320, 480)];
  LandscapeNavigationProbe *controllers[2];
  UIView *views[2];
  int i;
  for (i = 0; i < 2; i++) {
    controllers[i] = [[LandscapeNavigationProbe alloc] initWithNibName:nil bundle:nil];
    views[i] = [[UIView alloc] initWithFrame:CGRectMake(0, 0, 480, 320)];
    [controllers[i] setView:views[i]];
  }
  [window addSubview:views[0]];
  [window addSubview:views[1]];
  [views[0] removeFromSuperview];
  // Turn around the center, then move the center to that of the window.
  [views[1] setTransform:CGAffineTransformMake(0, -1, 1, 0, -80, 80)];
  CGRect frame = [views[1] frame];
  int result = fabsf(frame.origin.x) > 0.01 || fabsf(frame.origin.y) > 0.01 ||
               fabsf(frame.size.width - 320) > 0.01 || fabsf(frame.size.height - 480) > 0.01;
  for (i = 0; i < 2; i++) {
    [views[i] release];
    [controllers[i] release];
  }
  [window release];
  [pool drain];
  return result;
}

int test_UINavigationController_legacy_orientation(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  LandscapeNavigationProbe *child = [[LandscapeNavigationProbe alloc] initWithNibName:nil bundle:nil];
  UINavigationController *nav = [[UINavigationController alloc] initWithRootViewController:child];
  int result = [nav shouldAutorotateToInterfaceOrientation:1] ||
               ![nav shouldAutorotateToInterfaceOrientation:4];
  [nav release];
  [child release];
  [pool drain];
  return result;
}

// A controller can get another view while it is on screen, or get its view
// only after it was pushed. The container shows the new view.
// https://developer.apple.com/documentation/uikit/uiviewcontroller/view
int test_UINavigationController_replaced_view(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UIWindow *window = [[UIWindow alloc] initWithFrame:CGRectMake(0, 0, 320, 480)];
  UIViewController *root = [[UIViewController alloc] initWithNibName:nil bundle:nil];
  UINavigationController *nav = [[UINavigationController alloc] initWithRootViewController:root];
  [window addSubview:[nav view]];
  [[nav view] layoutIfNeeded];
  UIView *old = [root view];
  int result = 0;
  UIView *new_view = [[UIView alloc] initWithFrame:CGRectMake(0, 0, 10, 10)];
  if ([old superview] == nil)
    result = -1;
  [root setView:new_view];
  [[nav view] layoutIfNeeded];
  // The view is in a container below the bar, not directly in that of the
  // navigation controller.
  UIView *container = [new_view superview];
  if (!result && ([old superview] != nil || [container superview] != [nav view]))
    result = -2;
  if (!result && [new_view frame].size.width != 320)
    result = -3;
  if (!result && ([new_view frame].origin.y != 0 || [container frame].origin.y != 44))
    result = -4;
  [new_view release];
  [nav release];
  [root release];
  [window release];
  [pool drain];
  return result;
}

// Match the legacy navigation container contract, including presenting a
// controller after its nib-sized child was already loaded. This catches the
// clipped settings panel and missing Done button in early Minecraft PE.
// https://developer.apple.com/library/archive/documentation/WindowsViews/Conceptual/ViewControllerPGforiOSLegacy/NavigationControllers/NavigationControllers.html
// https://developer.apple.com/library/archive/featuredarticles/ViewControllerPGforiPhoneOS/PresentingaViewController.html
int test_UINavigationController_modal_layout(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UIWindow *window = [[UIWindow alloc] initWithFrame:CGRectMake(0, 0, 480, 320)];
  ModalAppearanceProbe *presenter = [[ModalAppearanceProbe alloc] initWithNibName:nil bundle:nil];
  UIView *presenterView = [[UIView alloc] initWithFrame:CGRectMake(0, 0, 480, 320)];
  [presenter setView:presenterView];
  [presenterView release];
  [window addSubview:[presenter view]];
  UIViewController *root = [[UIViewController alloc] initWithNibName:nil bundle:nil];
  [root setTitle:@"Preferences"];
  UINavigationController *navigation = [[UINavigationController alloc] initWithRootViewController:root];
  UIBarButtonItem *done = [[UIBarButtonItem alloc] initWithBarButtonSystemItem:0
                                                                    target:presenter
                                                                    action:@selector(dismissModalViewControllerAnimated:)];
  [[root navigationItem] setRightBarButtonItem:done];
  [presenter presentModalViewController:navigation animated:NO];
  UINavigationBar *bar = [navigation navigationBar];
  UIView *doneView = (UIView *)done;
  CGRect navigationFrame = [[navigation view] frame];
  CGRect childFrame = [[root view] convertRect:[[root view] bounds]
                                        toView:[navigation view]];
  CGRect buttonFrame = [doneView frame];
  int result = 0;
  if (navigationFrame.size.width != 480 || navigationFrame.size.height != 320)
    result = -1;
  else if ([root wantsFullScreenLayout] || childFrame.origin.y != 32 ||
           childFrame.size.width != 480 || childFrame.size.height != 288)
    result = -2;
  else if ([bar superview] != [navigation view] || [bar topItem] != [root navigationItem] ||
           [root parentViewController] != navigation)
    result = -3;
  else if ([doneView superview] != bar || buttonFrame.size.width <= 0)
    result = -4;
  else if ([bar hitTest:CGPointMake(buttonFrame.origin.x + buttonFrame.size.width / 2,
                                  buttonFrame.origin.y + buttonFrame.size.height / 2)
              withEvent:nil] != doneView)
    result = -5;

  UIViewController *second = [[UIViewController alloc] initWithNibName:nil bundle:nil];
  [second setTitle:@"Second"];
  [navigation pushViewController:second animated:NO];
  if (!result && ([[root view] superview] != nil || [bar topItem] != [second navigationItem]))
    result = -6;
  // The navigation bar's Back action must restore both the controller and
  // its buttons; it must not pop the bar's newly restored root item again.
  [bar popNavigationItemAnimated:NO];
  if (!result && ([navigation topViewController] != root || [doneView superview] != bar))
    result = -7;
  [navigation setNavigationBarHidden:YES animated:NO];
  childFrame = [[root view] frame];
  if (!result && (childFrame.origin.y != 0 || childFrame.size.height != 320))
    result = -8;
  [navigation setNavigationBarHidden:NO animated:NO];
  [[navigation view] setFrame:CGRectMake(0, 0, 320, 480)];
  childFrame = [[root view] convertRect:[[root view] bounds] toView:[navigation view]];
  if (!result && (childFrame.origin.y != 44 || childFrame.size.width != 320 ||
                  childFrame.size.height != 436))
    result = -9;
  [presenter dismissModalViewControllerAnimated:NO];
  if (!result && [[navigation view] superview] != nil)
    result = -10;
  if (!result && presenter->transitions != 1234)
    result = -11;
  [second release];
  [done release];
  [navigation release];
  [root release];
  [presenter release];
  [window release];
  [pool drain];
  return result;
}

@interface NibSearchViewController : UIViewController
@end
@implementation NibSearchViewController
@end

@interface NibSearchFullController : UIViewController
@end
@implementation NibSearchFullController
@end

@interface NibSearchPadViewController : UIViewController
@end
@implementation NibSearchPadViewController
@end

// These fixtures are only queried for their names; they are never unarchived.
// https://developer.apple.com/documentation/uikit/uiviewcontroller/nibname
int test_UIViewController_nib_name_selection(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  NSString *path = [[NSBundle mainBundle] pathForResource:@"TestResources" ofType:@"bundle"];
  NSBundle *bundle = [NSBundle bundleWithPath:path];
  UIViewController *shortName = [[NibSearchViewController alloc] initWithNibName:nil bundle:bundle];
  UIViewController *fullName = [[NibSearchFullController alloc] initWithNibName:nil bundle:bundle];
  UIViewController *padOnly = [[NibSearchPadViewController alloc] initWithNibName:nil bundle:bundle];
  UIViewController *explicitName = [[NibSearchViewController alloc] initWithNibName:@"ExplicitMissingNib" bundle:bundle];
  int result = 0;
  if (![[shortName nibName] isEqualToString:@"NibSearchView"])
    result = -1;
  else if (![[fullName nibName] isEqualToString:@"NibSearchFullController"])
    result = -2;
  else if ([padOnly nibName] != nil)
    result = -3;
  else if (![[explicitName nibName] isEqualToString:@"ExplicitMissingNib"])
    result = -4;
  else if ([shortName title] != nil)
    result = -5;
  [shortName release];
  [fullName release];
  [padOnly release];
  [explicitName release];
  [pool drain];
  return result;
}

// dlsym must find native P/Invoke entry points in the executable, including
// Thumb functions, as well as exported data. These symbols are deliberately
// non-static, just like MonoTouch's monotouch_register_delegates.
// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/dlsym.3.html
int hyperhle_dlsym_exported_value = 41;
int hyperhle_dlsym_exported_function(int value) { return value + 1; }
// Adjacent data symbols must remain distinct even when the second is odd.
extern char hyperhle_dladdr_even_data, hyperhle_dladdr_odd_data;
__asm__(".data\n.p2align 2\n.globl _hyperhle_dladdr_even_data\n"
        "_hyperhle_dladdr_even_data:\n.byte 0\n"
        ".globl _hyperhle_dladdr_odd_data\n"
        "_hyperhle_dladdr_odd_data:\n.byte 0\n.text\n");

int test_dlsym_executable_exports(void) {
  void *handle = dlopen(NULL, RTLD_LAZY);
  if (handle == NULL)
    return -1;
  int (*function)(int) = dlsym(handle, "hyperhle_dlsym_exported_function");
  int *value = dlsym(handle, "hyperhle_dlsym_exported_value");
  if (function != hyperhle_dlsym_exported_function ||
      value != &hyperhle_dlsym_exported_value)
    return -2;
  if (function(*value) != 42)
    return -3;
  if (dlsym(RTLD_DEFAULT, "hyperhle_dlsym_exported_function") != function)
    return -4;
  if (dlsym(handle, "hyperhle_nonexistent_export") != NULL)
    return -5;
  // A successful dlsym clears an earlier lookup error on Apple dyld.
  if (dlsym(handle, "hyperhle_dlsym_exported_function") != function ||
      dlerror() != NULL)
    return -6;
  return dlclose(handle);
}

// Marmalade uses dladdr's Mach-O header to locate and hash its embedded code.
// A failure here gives it the wrong key for decoding its constructor table.
// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/dladdr.3.html
// https://github.com/apple-oss-distributions/dyld/blob/dyld-210.2.3/src/ImageLoaderMachOClassic.cpp
int test_dladdr_image_and_symbols(void) {
  Dl_info function, data, interior, header;
  if (!dladdr(hyperhle_dlsym_exported_function, &function) ||
      !dladdr(&hyperhle_dlsym_exported_value, &data))
    return -1;
  if (function.dli_fbase == NULL ||
      *(const uint32_t *)function.dli_fbase != 0xfeedface ||
      data.dli_fbase != function.dli_fbase)
    return -2;
  if (strcmp(function.dli_sname, "hyperhle_dlsym_exported_function") ||
      function.dli_saddr != hyperhle_dlsym_exported_function ||
      strcmp(data.dli_sname, "hyperhle_dlsym_exported_value") ||
      data.dli_saddr != &hyperhle_dlsym_exported_value)
    return -3;
  uintptr_t instruction = (uintptr_t)hyperhle_dlsym_exported_function & ~1u;
  if (!dladdr((const void *)(instruction + 2), &interior) ||
      interior.dli_saddr != function.dli_saddr ||
      interior.dli_sname != function.dli_sname)
    return -4;
  if (!dladdr(function.dli_fbase, &header) ||
      header.dli_saddr != function.dli_fbase ||
      strcmp(header.dli_sname, "__dso_handle") ||
      header.dli_fname != function.dli_fname)
    return -5;
  void *heap = malloc(16);
  int found = dladdr(heap, &interior);
  free(heap);
  if (found || dladdr(NULL, &interior))
    return -6;
  Dl_info even, odd;
  if (&hyperhle_dladdr_odd_data != &hyperhle_dladdr_even_data + 1 ||
      !dladdr(&hyperhle_dladdr_even_data, &even) ||
      !dladdr(&hyperhle_dladdr_odd_data, &odd) ||
      even.dli_saddr != &hyperhle_dladdr_even_data ||
      odd.dli_saddr != &hyperhle_dladdr_odd_data ||
      strcmp(even.dli_sname, "hyperhle_dladdr_even_data") ||
      strcmp(odd.dli_sname, "hyperhle_dladdr_odd_data"))
    return -8;
  // The earlier symbol strings survive later calls.
  return strcmp(function.dli_sname, "hyperhle_dlsym_exported_function") ? -7 : 0;
}

extern uint32_t _dyld_image_count(void);
extern const char *_dyld_get_image_name(uint32_t);
extern const void *_dyld_get_image_header(uint32_t);
extern void _dyld_register_func_for_add_image(void (*)(const void *, intptr_t));
extern uint8_t *getsectiondata(const void *, const char *, const char *,
                               unsigned long *);
extern uint8_t *getsegmentdata(const void *, const char *, unsigned long *);

static uint32_t image_notifications;
static const void *last_notified_header;
static void record_image(const void *header, intptr_t slide) {
  image_notifications++;
  last_notified_header = header;
}

// libSystem re-exports functions from separate loaded images. The address
// returned by dlsym must also lie in the defining image's code section.
// https://github.com/apple-oss-distributions/Libsystem/blob/Libsystem-169.3/requiredlibs
// https://github.com/apple-oss-distributions/dyld/blob/dyld-210.2.3/src/dyldAPIs.cpp
int test_libsystem_images(void) {
  const char *paths[] = {"/usr/lib/system/libsystem_c.dylib",
                         "/usr/lib/system/libsystem_kernel.dylib"};
  const char *names[] = {"fopen", "getpid"};
  const void *functions[] = {fopen, getpid};
  void *system = dlopen("/usr/lib/libSystem.B.dylib", RTLD_LAZY | RTLD_FIRST);
  if (!system)
    return -1;
  for (int i = 0; i < 2; i++) {
    const void *header = NULL;
    for (uint32_t j = 0; j < _dyld_image_count(); j++) {
      const char *path = _dyld_get_image_name(j);
      if (path && !strcmp(path, paths[i])) {
        if (header || path != _dyld_get_image_name(j))
          return -2;
        header = _dyld_get_image_header(j);
      }
    }
    if (!header || *(const uint32_t *)header != 0xfeedface)
      return -3;
    void *lib = dlopen(paths[i], RTLD_LAZY | RTLD_FIRST);
    void *entry = dlsym(system, names[i]);
    if (!lib || !entry || entry != functions[i] || entry != dlsym(lib, names[i]))
      return -4;
    if (dlsym(lib, names[1 - i]) != NULL || dlclose(lib))
      return -5;
    unsigned long size = 0;
    uint8_t *text = getsectiondata(header, "__TEXT", "__text", &size);
    uintptr_t pc = (uintptr_t)entry & ~1u;
    if (!text || pc - (uintptr_t)text >= size)
      return -6;
    unsigned long segmentSize = 0;
    uint8_t *segment = getsegmentdata(header, "__TEXT", &segmentSize);
    if (segment != header || pc - (uintptr_t)segment >= segmentSize)
      return -7;
    Dl_info info;
    if (!dladdr((const void *)(pc + 2), &info) || info.dli_fbase != header ||
        !info.dli_sname || strcmp(info.dli_fname, paths[i]) ||
        strcmp(info.dli_sname, names[i]) || info.dli_saddr != entry)
      return -8;
  }
  int (*pid)(void) = dlsym(system, "getpid");
  if (!pid || pid() != getpid())
    return -9;

  // Subscribers see each image once, including later dlopen calls.
  _dyld_register_func_for_add_image(record_image);
  uint32_t count = _dyld_image_count();
  if (image_notifications != count)
    return -10;
  void *cache = dlopen("/usr/lib/system/libcache.dylib", RTLD_LAZY);
  if (!cache || image_notifications != count + 1 ||
      _dyld_image_count() != count + 1 ||
      last_notified_header != _dyld_get_image_header(count))
    return -11;
  if (cache != dlopen("/usr/lib/system/libcache.dylib", RTLD_LAZY) ||
      image_notifications != count + 1 || dlclose(cache) || dlclose(cache))
    return -12;
  return dlclose(system);
}

// dlopen owns its opaque handle; freeing the argument cannot invalidate it.
// Data lookups must return the same symbol storage as ordinary imports.
// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/dlopen.3.html
// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/dlsym.3.html
int test_dlopen_handle_lifetime_and_constants(void) {
  const char *foundation =
      "/System/Library/Frameworks/Foundation.framework/Foundation";
  char *path = strdup(foundation);
  void *handle = dlopen(path, RTLD_LAZY);
  memset(path, 0, strlen(path));
  free(path);
  if (handle == NULL)
    return -1;
  void *second = dlopen(foundation, RTLD_LAZY);
  if (second != handle || dlclose(second) != 0)
    return -2;
  NSString *const *mode = dlsym(handle, "NSDefaultRunLoopMode");
  if (mode != &NSDefaultRunLoopMode || *mode == nil)
    return -3;
  if (dlsym(RTLD_DEFAULT, "NSDefaultRunLoopMode") != mode)
    return -4;
  if (dlsym(handle, "hyperhle_dlsym_exported_function") != NULL)
    return -5;
  if (dlerror() == NULL || dlerror() != NULL)
    return -6;
  void *mainOnly = dlopen(NULL, RTLD_LAZY | RTLD_FIRST);
  if (dlsym(mainOnly, "hyperhle_dlsym_exported_function") !=
      hyperhle_dlsym_exported_function)
    return -7;
  if (dlsym(mainOnly, "malloc") != NULL)
    return -8;
  if (dlclose(handle) != 0 || dlsym(handle, "NSDefaultRunLoopMode") != NULL)
    return -9;
  if (dlerror() == NULL || dlerror() != NULL)
    return -10;
  return dlclose(mainOnly);
}

// Darwin's CRT registers another handler while probing __cxa_finalize.
// https://github.com/apple-oss-distributions/gcc/blob/24a5ff4087d09b1170bc4653c85bf2d8361b2320/gcc/config/darwin-crt3.c
struct ExitHandlerProbe {
  int (*registerHandler)(void (*)(void *), void *, void *);
  int sequence;
};

static void exit_probe_first(void *arg) {
  struct ExitHandlerProbe *probe = arg;
  probe->sequence = probe->sequence * 10 + 1;
}

static void exit_probe_second(void *arg) {
  struct ExitHandlerProbe *probe = arg;
  probe->sequence = probe->sequence * 10 + 2;
  if (probe->registerHandler(exit_probe_first, probe, probe) != 0)
    probe->sequence = -1;
}

static int test_cxa_finalize_callbacks(void) {
  void *libsystem = dlopen("/usr/lib/libSystem.B.dylib", RTLD_NOLOAD);
  if (!libsystem)
    return -1;
  struct ExitHandlerProbe probe = {dlsym(libsystem, "__cxa_atexit"), 0};
  void (*finalize)(void *) = dlsym(libsystem, "__cxa_finalize");
  if (!probe.registerHandler || !finalize) {
    dlclose(libsystem);
    return -2;
  }
  int otherDSO;
  int registered = probe.registerHandler(exit_probe_first, &probe, &otherDSO) |
                   probe.registerHandler(exit_probe_second, &probe, &probe);
  finalize(&probe);
  int firstPass = probe.sequence;
  finalize(&probe);
  finalize(&otherDSO);
  dlclose(libsystem);
  return registered == 0 && firstPass == 21 && probe.sequence == 211 ? 0 : -3;
}

// https://developer.apple.com/documentation/foundation/netservice/errorcode-swift.type.property
extern NSString *const NSNetServicesErrorCode;
extern NSString *const NSNetServicesErrorDomain;

@interface NSNetService : NSObject
- (instancetype)initWithDomain:(NSString *)domain
                          type:(NSString *)type
                          name:(NSString *)name
                          port:(int)port;
- (NSString *)name;
- (NSInteger)port;
@end

@interface NSNetServiceBrowser : NSObject
- (void)setDelegate:(id)delegate;
- (void)searchForServicesOfType:(NSString *)type inDomain:(NSString *)domain;
@end

@interface NetServiceErrorProbe : NSObject {
@public
  BOOL receivedError;
}
@end

@implementation NetServiceErrorProbe
- (void)netServiceBrowser:(NSNetServiceBrowser *)browser
             didNotSearch:(NSDictionary *)error {
  receivedError = [error count] == 2 &&
                  [[error objectForKey:NSNetServicesErrorCode]
                      isEqual:[NSNumber numberWithInt:-72004]] &&
                  [[error objectForKey:NSNetServicesErrorDomain]
                      isEqual:[NSNumber numberWithInt:10]];
}
@end

// https://developer.apple.com/documentation/foundation/netservicebrowserdelegate/netservicebrowser(_:didnotsearch:)
static int test_NSNetServices_error_keys(void) {
  NSNetService *service = [[NSNetService alloc] initWithDomain:@"local."
                                                         type:@"_test._tcp."
                                                         name:@"TestApp"
                                                         port:1234];
  BOOL initialized = [[service name] isEqualToString:@"TestApp"] &&
                     [service port] == 1234;
  [service release];

  NSNetServiceBrowser *browser = [[NSNetServiceBrowser alloc] init];
  NetServiceErrorProbe *probe = [[NetServiceErrorProbe alloc] init];
  [browser setDelegate:probe];
  [browser searchForServicesOfType:@"" inDomain:@"local."];
  BOOL receivedError = probe->receivedError;
  [browser release];
  [probe release];
  return initialized && receivedError ? 0 : -1;
}

@interface NSObject (ClassObjectCopyingTest)
+ (id)copy;
+ (id)copyWithZone:(void *)zone;
+ (id)mutableCopy;
+ (id)mutableCopyWithZone:(void *)zone;
@end

@interface NSMutableDictionary : NSDictionary
- (void)setObject:(id)object forKey:(id)key;
@end

// https://github.com/apple-oss-distributions/objc4/blob/fb265098298302243cd7eeaa1f63f0ba7786dd9a/runtime/NSObject.mm
static int test_dictionary_class_keys(void) {
  Class key = [NetServiceErrorProbe class];
  if ([NetServiceErrorProbe copy] != key ||
      [NetServiceErrorProbe copyWithZone:NULL] != key ||
      [NetServiceErrorProbe mutableCopy] != key ||
      [NetServiceErrorProbe mutableCopyWithZone:NULL] != key ||
      [(id)key autorelease] != key)
    return -1;

  Class other = [NSString class];
  NSMutableDictionary *dictionary = [[NSMutableDictionary alloc] init];
  [dictionary setObject:@"first" forKey:(id)key];
  [dictionary setObject:@"second" forKey:(id)other];
  BOOL found = [dictionary count] == 2 &&
               [[dictionary objectForKey:(id)key] isEqual:@"first"] &&
               [[dictionary objectForKey:(id)other] isEqual:@"second"];
  [dictionary release];
  return found ? 0 : -2;
}

// A UIView subclass opts in to EAGL by overriding the backing-layer class.
@interface HyperHLETestEAGLView : UIView
@end
@implementation HyperHLETestEAGLView
+ (Class)layerClass { return objc_getClass("CAEAGLLayer"); }
@end

// https://developer.apple.com/documentation/uikit/uiresponder/inputview
@interface UIResponder (TestFocus)
- (BOOL)becomeFirstResponder;
- (BOOL)isFirstResponder;
- (BOOL)resignFirstResponder;
@end

static unsigned keyboardShows;
static BOOL customInput;
@interface TestKeyReceiver : UIResponder
@end
@implementation TestKeyReceiver
- (BOOL)canBecomeFirstResponder { return YES; }
- (void)insertText:(NSString *)text {}
- (void)deleteBackward {}
- (BOOL)hasText { return NO; }
- (UIView *)inputView {
  return customInput ? [[[UIView alloc] initWithFrame:CGRectMake(0, 0, 0, 0)]
                           autorelease] : nil;
}
- (void)shown:(NSNotification *)notification { keyboardShows++; }
@end

int test_custom_input_view(void) {
  TestKeyReceiver *receiver = [[TestKeyReceiver alloc] init];
  NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
  [center addObserver:receiver selector:@selector(shown:)
                 name:@"UIKeyboardWillShowNotification" object:nil];
  keyboardShows = 0;
  customInput = YES;
  BOOL custom = [receiver becomeFirstResponder] && [receiver isFirstResponder] &&
                [receiver becomeFirstResponder] && [receiver resignFirstResponder] &&
                keyboardShows == 0;
  customInput = NO;
  BOOL standard = [receiver becomeFirstResponder] && keyboardShows == 1 &&
                  [receiver resignFirstResponder];
  [center removeObserver:receiver];
  [receiver release];
  return custom && standard ? 0 : -1;
}

// The keyboard notifications around an edit, in the order they arrive.
// https://developer.apple.com/documentation/uikit/uikeyboarddidhidenotification
@interface KeyboardOrderProbe : NSObject {
@public
  char log[16];
  BOOL completeInfo;
}
@end
@implementation KeyboardOrderProbe
- (void)note:(char)event {
  size_t length = strlen(log);
  if (length + 1 < sizeof(log))
    log[length] = event;
}
- (void)willShow:(NSNotification *)notification {
  NSDictionary *info = [notification userInfo];
  completeInfo = [info objectForKey:@"UIKeyboardBoundsUserInfoKey"] &&
                 [info objectForKey:@"UIKeyboardCenterBeginUserInfoKey"] &&
                 [info objectForKey:@"UIKeyboardCenterEndUserInfoKey"] &&
                 [info objectForKey:@"UIKeyboardFrameBeginUserInfoKey"] &&
                 [info objectForKey:@"UIKeyboardFrameEndUserInfoKey"] &&
                 [info objectForKey:@"UIKeyboardAnimationDurationUserInfoKey"];
  [self note:'s'];
}
- (void)didShow:(NSNotification *)notification { [self note:'S']; }
- (void)willHide:(NSNotification *)notification { [self note:'h']; }
- (void)didHide:(NSNotification *)notification { [self note:'H']; }
- (void)textFieldDidBeginEditing:(id)field { [self note:'b']; }
- (void)textFieldDidEndEditing:(id)field { [self note:'e']; }
@end

int test_keyboard_notification_order(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  KeyboardOrderProbe *probe = [[KeyboardOrderProbe new] autorelease];
  NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
  [center addObserver:probe selector:@selector(willShow:)
                 name:@"UIKeyboardWillShowNotification" object:nil];
  [center addObserver:probe selector:@selector(didShow:)
                 name:@"UIKeyboardDidShowNotification" object:nil];
  [center addObserver:probe selector:@selector(willHide:)
                 name:@"UIKeyboardWillHideNotification" object:nil];
  [center addObserver:probe selector:@selector(didHide:)
                 name:@"UIKeyboardDidHideNotification" object:nil];
  UITextField *field = [[[UITextField alloc]
      initWithFrame:(CGRect){{0, 0}, {160, 22}}] autorelease];
  [field setDelegate:probe];

  [field becomeFirstResponder];
  CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.4, false);
  [field resignFirstResponder];
  CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.4, false);
  BOOL complete = strcmp(probe->log, "sbSehH") == 0;

  // An interrupted animation has no did-show.
  memset(probe->log, 0, sizeof(probe->log));
  [field becomeFirstResponder];
  [field resignFirstResponder];
  CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.4, false);
  BOOL interrupted = strcmp(probe->log, "sbehH") == 0;

  [field setDelegate:nil];
  [center removeObserver:probe];
  BOOL info = probe->completeInfo;
  [pool drain];
  return !complete ? -1 : !interrupted ? -2 : !info ? -3 : 0;
}

// A player finishes when the sound has been played, not when the file has been
// read, and only once. Stopping keeps the position.
// https://developer.apple.com/documentation/avfaudio/avaudioplayer/stop()
// https://developer.apple.com/documentation/avfaudio/avaudioplayerdelegate
@interface NSObject (AudioPlayerTest)
- (id)initWithData:(NSData *)data error:(id *)error;
- (BOOL)prepareToPlay;
- (BOOL)play;
- (void)stop;
- (BOOL)isPlaying;
- (double)currentTime;
- (void)setCurrentTime:(double)time;
- (double)duration;
- (int)numberOfLoops;
- (void)setNumberOfLoops:(int)loops;
@end
@interface AudioPlayerProbe : NSObject {
@public
  int finished;
}
@end
@implementation AudioPlayerProbe
- (void)audioPlayerDidFinishPlaying:(id)player successfully:(BOOL)success {
  finished += success ? 1 : 100;
}
@end

int test_AVAudioPlayer_end_and_position(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  // 0.3 seconds of silence: 8 kHz, mono, 16-bit.
  struct {
    char riff[4];
    unsigned riff_size;
    char wave[8];
    unsigned fmt_size;
    unsigned short format, channels;
    unsigned rate, byte_rate;
    unsigned short block, bits;
    char data[4];
    unsigned data_size;
    short samples[2400];
  } wav = {{'R', 'I', 'F', 'F'}, 36 + 4800,
           {'W', 'A', 'V', 'E', 'f', 'm', 't', ' '}, 16, 1, 1,
           8000, 16000, 2, 16, {'d', 'a', 't', 'a'}, 4800, {0}};
  AudioPlayerProbe *probe = [[AudioPlayerProbe new] autorelease];
  id player = [[objc_getClass("AVAudioPlayer") alloc]
      initWithData:[NSData dataWithBytes:&wav length:sizeof(wav)]
             error:0];
  [player setDelegate:probe];
  double duration = [player duration];
  BOOL prepared = [player prepareToPlay] && probe->finished == 0 &&
                  duration > 0.29 && duration < 0.31 &&
                  [player currentTime] == 0.0;

  BOOL started = [player play];
  CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.1, false);
  double time = [player currentTime];
  BOOL playing = started && [player isPlaying] && probe->finished == 0 &&
                 time > 0.05 && time < 0.3;

  [player stop];
  double stopped = [player currentTime];
  BOOL kept = ![player isPlaying] && stopped >= time && stopped < 0.3;
  [player play];
  CFRunLoopRunInMode(kCFRunLoopDefaultMode, 1.0, false);
  BOOL finished = probe->finished == 1 && ![player isPlaying] &&
                  [player currentTime] == 0.0;

  // A repeated sound is one sound, and can be played again in the same way.
  [player setNumberOfLoops:1];
  [player play];
  CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.4, false);
  BOOL looped = [player isPlaying] && probe->finished == 1 &&
                [player currentTime] < 0.3;
  CFRunLoopRunInMode(kCFRunLoopDefaultMode, 1.0, false);
  looped = looped && probe->finished == 2 && [player numberOfLoops] == 1;

  [player setCurrentTime:0.2];
  time = [player currentTime];
  BOOL moved = time > 0.19 && time < 0.21 && ![player isPlaying];
  [player release];
  [pool drain];
  return !prepared ? -1 : !playing ? -2 : !kept ? -3 : !finished ? -4 :
         !looped ? -5 : !moved ? -6 : 0;
}

// URL loading reports in the delegate queue, whichever thread started it and
// whether or not that thread has a run loop. Unity's UnityWebRequest starts on
// a worker thread and waits for the response before it accepts any data.
// https://developer.apple.com/documentation/foundation/urlsession/delegatequeue
// https://developer.apple.com/documentation/foundation/nsurlconnection/setdelegatequeue(_:)
@interface NSURLSession : NSObject
+ (instancetype)sessionWithConfiguration:(id)configuration
                                delegate:(id)delegate
                           delegateQueue:(id)queue;
- (id)dataTaskWithURL:(NSURL *)url;
- (void)finishTasksAndInvalidate;
@end
@interface NSObject (URLLoadingTest)
- (void)resume;
- (void)start;
- (void)setDelegateQueue:(id)queue;
- (id)initWithRequest:(id)request
             delegate:(id)delegate
     startImmediately:(BOOL)startImmediately;
+ (id)requestWithURL:(NSURL *)url;
@end

@interface URLLoadingProbe : NSObject {
@public
  NSURL *url;
  id queue;
  volatile char log[16];
  volatile NSUInteger bytes;
  volatile BOOL done;
}
@end
@implementation URLLoadingProbe
- (void)note:(char)event {
  size_t length = strlen((const char *)log);
  if (length + 1 < sizeof(log))
    log[length] = event;
}
- (void)URLSession:(id)session
              dataTask:(id)task
    didReceiveResponse:(id)response
     completionHandler:(void (^)(NSInteger))handler {
  [self note:'r'];
  handler(1); // NSURLSessionResponseAllow
  [self note:'a'];
}
- (void)URLSession:(id)session dataTask:(id)task didReceiveData:(NSData *)data {
  [self note:'d'];
  bytes += [data length];
}
- (void)URLSession:(id)session task:(id)task didCompleteWithError:(id)error {
  [self note:error ? 'E' : 'c'];
}
- (void)URLSession:(id)session didBecomeInvalidWithError:(id)error {
  [self note:'i'];
  done = YES;
}
- (void)connection:(id)connection didReceiveResponse:(id)response {
  [self note:'r'];
}
- (void)connection:(id)connection didReceiveData:(NSData *)data {
  [self note:'d'];
  bytes += [data length];
}
- (void)connectionDidFinishLoading:(id)connection {
  [self note:'c'];
  done = YES;
}
@end

static void *start_url_session(void *context) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  URLLoadingProbe *probe = context;
  NSURLSession *session = [NSURLSession sessionWithConfiguration:nil
                                                        delegate:probe
                                                   delegateQueue:nil];
  [[session dataTaskWithURL:probe->url] resume];
  [session finishTasksAndInvalidate];
  [pool drain];
  return NULL;
}

static void *start_url_connection(void *context) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  URLLoadingProbe *probe = context;
  id request = [objc_getClass("NSURLRequest") requestWithURL:probe->url];
  id connection = [[objc_getClass("NSURLConnection") alloc]
       initWithRequest:request
              delegate:probe
      startImmediately:NO];
  [connection setDelegateQueue:probe->queue];
  [connection start];
  [connection release];
  [pool drain];
  return NULL;
}

extern NSString *NSTemporaryDirectory(void);
int test_url_loading_delegate_queue(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  // Apps cannot write to /tmp, where tmpnam() would put the file.
  NSString *name = [NSTemporaryDirectory()
      stringByAppendingPathComponent:@"url_loading_test"];
  const char *path = [name UTF8String];
  FILE *file = fopen(path, "wb");
  if (!file)
    return -2;
  fwrite("0123456789", 1, 10, file);
  fclose(file);

  URLLoadingProbe *probe = [[URLLoadingProbe new] autorelease];
  probe->url = [NSURL fileURLWithPath:name];
  probe->queue = [[objc_getClass("NSOperationQueue") new] autorelease];
  void *(*starts[])(void *) = {start_url_session, start_url_connection};
  const char *expected[] = {"radci", "rdc"};
  int result = 0;
  for (int i = 0; i < 2 && !result; i++) {
    memset((void *)probe->log, 0, sizeof(probe->log));
    probe->bytes = 0;
    probe->done = NO;
    pthread_t thread;
    if (pthread_create(&thread, NULL, starts[i], probe) != 0) {
      result = -3;
      break;
    }
    pthread_join(thread, NULL);
    // Nothing here runs a run loop.
    for (int tries = 0; tries < 2000 && !probe->done; tries++)
      usleep(1000);
    if (strcmp((const char *)probe->log, expected[i]) != 0 ||
        probe->bytes != 10) {
      printf("Unexpected callbacks: \"%s\", %u bytes\n",
             (const char *)probe->log,
             (unsigned)probe->bytes);
      result = -10 - i;
    }
  }
  unlink(path);
  [pool drain];
  return result;
}

Class NSClassFromString(NSString *);
@interface UIViewController (StateTests)
- (NSString *)title;
- (void)setTitle:(NSString *)title;
@end
// Every subclass keeps the state of its superclasses.
int test_state_of_uikit_superclasses(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSString *controllers[] = {
      @"UIImagePickerController",
      @"UISplitViewController",
      @"ABPeoplePickerNavigationController",
      @"MFMailComposeViewController",
      @"MFMessageComposeViewController",
      @"MPMediaPickerController",
      @"SKStoreProductViewController",
  };
  for (int i = 0; i < sizeof(controllers) / sizeof(controllers[0]); i++) {
    // Not every iOS version has all of them.
    UIViewController *controller =
        [NSClassFromString(controllers[i]) new];
    if (controller == nil)
      continue;
    [controller setTitle:@"Title"];
    if (![[controller title] isEqualToString:@"Title"])
      return -(i + 1);
    [controller release];
  }
  UIView *searchBar = [NSClassFromString(@"UISearchBar") new];
  [searchBar setFrame:CGRectMake(1, 2, 3, 4)];
  if ([searchBar frame].size.width != 3)
    return -10;
  [searchBar release];
  [pool drain];
  return 0;
}

int test_view_backing_layer(void) {
  UIViewController *controller = [[UIViewController alloc] init];
  BOOL portrait = [controller shouldAutorotateToInterfaceOrientation:1];
  [controller release];
  if (!portrait || [UIView layerClass] != objc_getClass("CALayer") ||
      [HyperHLETestEAGLView layerClass] != objc_getClass("CAEAGLLayer"))
    return -1;
  UIView *view = [[HyperHLETestEAGLView alloc] initWithFrame:(CGRect){{0, 0}, {3, 5}}];
  if ([view contentScaleFactor] != 1 || [[view layer] contentsScale] != 1)
    return -2;
  [view setContentScaleFactor:2];
  if ([[view layer] contentsScale] != 2)
    return -3;
  // The view has no value of its own.
  [[view layer] setContentsScale:3];
  if ([view contentScaleFactor] != 3)
    return -4;
  [view release];
  return 0;
}

// Core Data: an inserted object is returned by later fetches, keeps the values
// the guest set through KVC, and answers the attribute accessors Core Data
// generates from the entity description.
// https://developer.apple.com/documentation/coredata/nsmanagedobject
@interface NSManagedObject (TestIdentity)
- (id)objectID;
- (BOOL)isTemporaryID;
@end
@interface NSManagedObjectContext (TestIdentity)
- (BOOL)obtainPermanentIDsForObjects:(NSArray *)objects error:(id *)error;
- (id)objectRegisteredForID:(id)objectID;
@end
int test_NSManagedObject_attribute_accessors(void) {
  id model = [NSManagedObjectModel mergedModelFromBundles:nil];
  if (model == nil)
    return -1;
  id coordinator = [[NSPersistentStoreCoordinator alloc]
      initWithManagedObjectModel:model];
  id context = [[NSManagedObjectContext alloc] init];
  [context setPersistentStoreCoordinator:coordinator];

  id object = [NSEntityDescription
      insertNewObjectForEntityForName:@"SaveData"
               inManagedObjectContext:context];
  if (object == nil)
    return -2;
  if (![[object objectID] isTemporaryID])
    return -7;
  NSArray *objects = [NSArray arrayWithObjects:object, nil];
  if (![context obtainPermanentIDsForObjects:objects error:NULL] ||
      [[object objectID] isTemporaryID] ||
      [context objectRegisteredForID:[object objectID]] != object)
    return -8;
  // +insertNewObjectForEntityForName: inserts the object into the context.
  id request = [NSFetchRequest fetchRequestWithEntityName:@"SaveData"];
  NSUInteger count = [context countForFetchRequest:request error:NULL];
  if (count != 1)
    return -3;

  [object setValue:@"42" forKey:@"guitarSkill"];
  if (![[object valueForKey:@"guitarSkill"] isEqual:@"42"])
    return -4;
  // The generated accessor pair reads and writes the same storage as KVC.
  [object setBassSkill:@"7"];
  if (![[object valueForKey:@"bassSkill"] isEqual:@"7"])
    return -5;
  if (![[object guitarSkill] isEqual:@"42"])
    return -6;
  return 0;
}

@interface NSObject (TestFetch)
+ (id)entityForName:(NSString *)name inManagedObjectContext:(id)context;
+ (id)predicateWithFormat:(NSString *)format, ...;
+ (id)sortDescriptorWithKey:(NSString *)key
                  ascending:(BOOL)ascending
                 comparator:(id)comparator;
- (id)initWithKey:(NSString *)key ascending:(BOOL)ascending;
- (id)initWithConcurrencyType:(NSUInteger)type;
- (NSString *)name;
- (void)setEntity:(id)entity;
- (void)setPredicate:(id)predicate;
- (void)setSortDescriptors:(NSArray *)descriptors;
- (void)setFetchLimit:(NSUInteger)limit;
- (NSArray *)executeFetchRequest:(id)request error:(id *)error;
- (void)performBlockAndWait:(id)block;
- (NSArray *)sortedArrayUsingDescriptors:(NSArray *)descriptors;
@end
struct TestCountingBlock {
  void *isa;
  int flags, reserved;
  void (*invoke)(struct TestCountingBlock *);
  void *descriptor;
  int calls;
};
static void count_call(struct TestCountingBlock *block) { block->calls++; }
struct TestComparatorBlock {
  void *isa;
  int flags, reserved;
  NSInteger (*invoke)(struct TestComparatorBlock *, id, id);
  void *descriptor;
};
static NSInteger compare_lengths(struct TestComparatorBlock *block, id a,
                                 id b) {
  return (NSInteger)[(NSString *)a length] - (NSInteger)[(NSString *)b length];
}
// The old SDK doesn't have this class.
static void *global_block_class(void) {
  return dlsym(RTLD_DEFAULT, "_NSConcreteGlobalBlock");
}

// A fetch request selects, sorts and limits. An entity looked up by its name
// can be used for one.
// https://developer.apple.com/documentation/coredata/nsfetchrequest
// https://developer.apple.com/documentation/coredata/nsentitydescription/entity(forname:in:)
int test_NSFetchRequest_predicate_sort_and_limit(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  id model = [NSManagedObjectModel mergedModelFromBundles:nil];
  id coordinator = [[NSPersistentStoreCoordinator alloc]
      initWithManagedObjectModel:model];
  id context = [[NSManagedObjectContext alloc] initWithConcurrencyType:1];
  [context setPersistentStoreCoordinator:coordinator];
  NSString *skills[] = {@"2", @"3", @"1", @"2"};
  int i;
  for (i = 0; i < 4; i++) {
    id object = [NSEntityDescription
        insertNewObjectForEntityForName:@"SaveData"
                 inManagedObjectContext:context];
    [object setValue:skills[i] forKey:@"guitarSkill"];
    [object setValue:(i == 3 ? @"b" : @"a") forKey:@"bassSkill"];
  }
  id entity = [NSEntityDescription entityForName:@"SaveData"
                          inManagedObjectContext:context];
  if (![[entity name] isEqual:@"SaveData"])
    return -1;
  id request = [[NSFetchRequest new] autorelease];
  [request setEntity:entity];
  if ([[context executeFetchRequest:request error:NULL] count] != 4)
    return -2;
  Class predicate = NSClassFromString(@"NSPredicate");
  [request setPredicate:[predicate
                            predicateWithFormat:@"bassSkill == %@", @"a"]];
  id descriptor =
      [[NSClassFromString(@"NSSortDescriptor") alloc] initWithKey:@"guitarSkill"
                                                        ascending:NO];
  [request setSortDescriptors:[NSArray arrayWithObjects:descriptor, nil]];
  NSArray *found = [context executeFetchRequest:request error:NULL];
  if ([found count] != 3)
    return -3;
  for (i = 0; i < 3; i++) {
    NSString *expected = [NSString stringWithFormat:@"%d", 3 - i];
    id value = [[found objectAtIndex:i] valueForKey:@"guitarSkill"];
    if (![value isEqual:expected])
      return -4;
  }
  [request setFetchLimit:1];
  found = [context executeFetchRequest:request error:NULL];
  if ([found count] != 1 ||
      ![[[found objectAtIndex:0] guitarSkill] isEqual:@"3"])
    return -5;
  struct TestCountingBlock block = {global_block_class(), 1 << 28, 0,
                                    count_call};
  [context performBlockAndWait:(id)&block];
  if (block.calls != 1)
    return -6;
  [descriptor release];
  [context release];
  [coordinator release];
  [pool drain];
  return 0;
}

// Equal objects keep their order, and a comparator block decides if there is
// one.
// https://developer.apple.com/documentation/foundation/nssortdescriptor
int test_NSSortDescriptor_comparator(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  struct TestComparatorBlock block = {global_block_class(), 1 << 28, 0,
                                      compare_lengths};
  Class class = NSClassFromString(@"NSSortDescriptor");
  id descriptor = [class sortDescriptorWithKey:nil
                                     ascending:YES
                                    comparator:(id)&block];
  NSArray *words = [NSArray arrayWithObjects:@"ccc", @"b", @"aa", @"a", nil];
  NSArray *sorted = [words
      sortedArrayUsingDescriptors:[NSArray arrayWithObjects:descriptor, nil]];
  NSArray *expected = [NSArray arrayWithObjects:@"b", @"a", @"aa", @"ccc", nil];
  int result = [sorted isEqual:expected] ? 0 : -1;
  [pool drain];
  return result;
}

@interface UIView (TestCells)
- (UIView *)contentView;
- (UIView *)accessoryView;
- (void)setAccessoryView:(UIView *)view;
- (int)accessoryType;
- (void)setAccessoryType:(int)type;
- (void)setDataSource:(id)source;
- (void)reloadData;
- (CGSize)contentSize;
- (id)initWithFrame:(CGRect)frame style:(int)style;
@end
@interface AccessoryTestTable : NSObject {
@public
  UIView *cell;
}
@end
@implementation AccessoryTestTable
- (NSInteger)tableView:(id)table numberOfRowsInSection:(NSInteger)section {
  return 1;
}
- (id)tableView:(id)table cellForRowAtIndexPath:(id)path {
  cell = [[NSClassFromString(@"UITableViewCell") new] autorelease];
  return cell;
}
- (int)tableView:(id)table accessoryTypeForRowWithIndexPath:(id)path {
  return 1;
}
@end

// A new cell has the size of a row. The accessory is at its right, and the
// content view ends before it. Rows are as wide as the table.
// https://developer.apple.com/documentation/uikit/uitableviewcell/accessorytype
// https://developer.apple.com/documentation/uikit/uitableviewdelegate/tableview(_:accessorytypeforrowwith:)
int test_UITableViewCell_accessories(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UIView *cell = [[NSClassFromString(@"UITableViewCell") new] autorelease];
  CGSize size = [cell bounds].size;
  if (size.width != 320 || size.height != 44)
    return -1;
  if ([cell accessoryType] != 0 || [[cell contentView] bounds].size.width != 320)
    return -2;
  [cell setAccessoryType:3];
  if ([cell accessoryType] != 3 ||
      [[cell contentView] bounds].size.width >= 310)
    return -3;
  UIView *custom =
      [[[UIView alloc] initWithFrame:CGRectMake(0, 0, 50, 20)] autorelease];
  [cell setAccessoryView:custom];
  CGRect frame = [custom frame];
  if ([cell accessoryView] != custom || [custom superview] != cell ||
      frame.size.width != 50 || frame.size.height != 20 ||
      frame.origin.y != 12 || frame.origin.x < 250 || frame.origin.x > 270 ||
      [[cell contentView] bounds].size.width != frame.origin.x)
    return -4;
  [cell setAccessoryView:nil];
  [cell setAccessoryType:0];
  if ([custom superview] != nil || [[cell contentView] bounds].size.width != 320)
    return -5;

  AccessoryTestTable *source = [[AccessoryTestTable new] autorelease];
  UIView *table = [[[NSClassFromString(@"UITableView") alloc]
      initWithFrame:CGRectMake(0, 0, 300, 200)
              style:0] autorelease];
  [(id)table setDelegate:source];
  [table setDataSource:source];
  [table reloadData];
  if ([source->cell accessoryType] != 1 ||
      [source->cell frame].size.width != 300)
    return -6;
  [table setFrame:CGRectMake(0, 0, 200, 200)];
  if ([source->cell frame].size.width != 200 ||
      [[source->cell contentView] bounds].size.width >= 190)
    return -7;
  [table setDataSource:nil];
  [(id)table setDelegate:nil];
  [pool drain];
  return 0;
}

// A text view scrolls its text, which is as high as it needs to be, and breaks
// its lines again when the width changes.
// https://developer.apple.com/documentation/uikit/uitextview
int test_UITextView_content_size(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UIView *view = [[[NSClassFromString(@"UITextView") alloc]
      initWithFrame:CGRectMake(0, 0, 200, 50)] autorelease];
  [(id)view setText:@"One two three four five six seven eight nine ten eleven "
                    @"twelve thirteen fourteen fifteen sixteen seventeen"];
  CGSize narrow = [view contentSize];
  [view setFrame:CGRectMake(0, 0, 400, 50)];
  CGSize wide = [view contentSize];
  int result = 0;
  if (narrow.width != 200 || narrow.height <= 50)
    result = -1;
  else if (wide.width != 400 || wide.height >= narrow.height)
    result = -2;
  [pool drain];
  return result;
}

// +[UIImage imageNamed:] answers nil for a name the bundle does not contain.
// Guests use that nil as a loop terminator when walking numbered animation
// frames, so returning a placeholder image made them allocate forever.
// https://developer.apple.com/documentation/uikit/uiimage/imagenamed(_:)
int test_UIImage_imageNamed_missing_returns_nil(void) {
  // test_1x1_black_pixel.jpg ships inside TestApp.app itself.
  UIImage *present = [UIImage imageNamed:@"test_1x1_black_pixel.jpg"];
  if (present == nil)
    return -1;
  if ([UIImage imageNamed:@"HyperHLETestAppDefinitelyMissingAsset.png"] != nil)
    return -2;
  // The miss must not be cached as a hit either: a repeated lookup stays nil.
  if ([UIImage imageNamed:@"HyperHLETestAppDefinitelyMissingAsset.png"] != nil)
    return -3;
  return 0;
}

@interface UIImage (FileAndDataTests)
+ (instancetype)imageWithContentsOfFile:(NSString *)path;
+ (instancetype)imageWithData:(NSData *)data;
+ (instancetype)imageWithData:(NSData *)data scale:(CGFloat)scale;
@end

@interface NSData (ImageLoadingTests)
+ (instancetype)dataWithContentsOfFile:(NSString *)path;
@end

// An app that releases an image it doesn't own gets a new one the next time,
// not the deleted one. Fly Kiwi Fly! showed white squares.
int test_UIImage_imageNamed_after_overrelease(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UIImage *image = [UIImage imageNamed:@"test_1x1_black_pixel.jpg"];
  [pool drain];
  while ([image retainCount] > 1)
    [image release];
  [image release];
  image = [UIImage imageNamed:@"test_1x1_black_pixel.jpg"];
  if (image == nil || [image size].width != 1 || [image CGImage] == NULL)
    return -1;
  return 0;
}

int test_UIImage_failedInitialization(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSBundle *bundle = [NSBundle mainBundle];
  NSString *path = [bundle pathForResource:@"Info" ofType:@"plist"];
  NSData *bad = [NSData dataWithContentsOfFile:path];
  NSString *valid = [bundle pathForResource:@"test_1x1_black_pixel"
                                     ofType:@"jpg"];
  BOOL ok = bad && ![UIImage imageWithContentsOfFile:@"/missing.png"] &&
            ![UIImage imageWithContentsOfFile:path] &&
            ![UIImage imageNamed:@"Info.plist"] && ![UIImage imageWithData:bad] &&
            ![UIImage imageWithData:bad scale:2.0] &&
            [UIImage imageWithContentsOfFile:valid] &&
            [UIImage imageWithData:[NSData dataWithContentsOfFile:valid]];
  [pool drain];
  return ok ? 0 : -1;
}

// Legacy CoreSurface is opened dynamically on devices that provide it.
// Exercise data-symbol indirection, guest writes and the lifetime of global IDs.
// https://github.com/rileytestut/SNES4iOS/blob/master/CoreSurface/CoreSurface.h
int test_core_surface_buffer(void) {
  void *h = dlopen("/System/Library/PrivateFrameworks/CoreSurface.framework/"
                   "CoreSurface", RTLD_LAZY);
  if (!h)
    return -1;
  NSString **w = dlsym(h, "kCoreSurfaceBufferWidth");
  NSString **y = dlsym(h, "kCoreSurfaceBufferHeight");
  NSString **pitch = dlsym(h, "kCoreSurfaceBufferPitch");
  NSString **format = dlsym(h, "kCoreSurfaceBufferPixelFormat");
  NSString **global = dlsym(h, "kCoreSurfaceBufferGlobal");
  id (*create)(id) = dlsym(h, "CoreSurfaceBufferCreate");
  id (*lookup)(unsigned) = dlsym(h, "CoreSurfaceBufferLookup");
  unsigned (*get_id)(id) = dlsym(h, "CoreSurfaceBufferGetID");
  unsigned (*size)(id) = dlsym(h, "CoreSurfaceBufferGetAllocSize");
  unsigned (*stride)(id) = dlsym(h, "CoreSurfaceBufferGetBytesPerRow");
  unsigned (*get_width)(id) = dlsym(h, "CoreSurfaceBufferGetWidth");
  unsigned (*get_height)(id) = dlsym(h, "CoreSurfaceBufferGetHeight");
  unsigned (*get_format)(id) = dlsym(h, "CoreSurfaceBufferGetPixelFormatType");
  unsigned (*planes)(id) = dlsym(h, "CoreSurfaceBufferGetPlaneCount");
  unsigned char *(*base)(id) = dlsym(h, "CoreSurfaceBufferGetBaseAddress");
  int (*lock)(id, unsigned) = dlsym(h, "CoreSurfaceBufferLock");
  int (*unlock)(id) = dlsym(h, "CoreSurfaceBufferUnlock");
  if (!w || !y || !pitch || !format || !global || !create || !lookup ||
      !get_id || !size || !stride || !get_width || !get_height || !get_format ||
      !planes || !base || !lock || !unlock)
    return -2;
  // A row can have trailing padding.
  id s = create(@{*w : @2, *y : @3, *pitch : @12, *format : @0x42475241,
                  *global : @1});
  if (!s || !base(s) || size(s) < 36 || stride(s) != 12 || get_width(s) != 2 ||
      get_height(s) != 3 || get_format(s) != 0x42475241 || planes(s) != 0)
    return -3;
  NSString **client = dlsym(h, "kCoreSurfaceBufferClientAddress");
  int (*wrap)(id) = dlsym(h, "CoreSurfaceBufferWrapClientMemory");
  if (!client || !wrap || !wrap(nil))
    return -8;
  unsigned char source[36];
  memset(source, 0xa5, sizeof(source));
  for (int i = 0; i < 3; ++i)
    memcpy(source + 12 * i, "\0\0\xff\xff\xff\0\0\xff", 8);
  id borrowed = create(@{*w : @2, *y : @3, *pitch : @12, *format : @0x42475241,
                         *client : [NSNumber numberWithUnsignedInt:(unsigned)source]});
  if (!borrowed || wrap(borrowed) || base(borrowed) != source)
    return -9;
  unsigned char rendered[24] = {0};
  CGColorSpaceRef cs = CGColorSpaceCreateDeviceRGB();
  CGContextRef ctx = CGBitmapContextCreate(rendered, 2, 3, 8, 8, cs,
                                           kCGImageAlphaPremultipliedLast);
  CALayer *layer = [[CALayer alloc] init];
  [layer setFrame:(CGRect){{0, 0}, {2, 3}}];
  [layer setContents:borrowed];
  CFRelease(borrowed);
  [layer renderInContext:ctx];
  [layer release];
  CGContextRelease(ctx);
  CGColorSpaceRelease(cs);
  for (int i = 0; i < 3; ++i) {
    if (memcmp(rendered + 8 * i, "\xff\0\0\xff\0\0\xff\xff", 8))
      return -10;
  }
  unsigned number = get_id(s);
  id shared = lookup(number);
  if (!number || shared != s || lock(s, 3))
    return -4;
  base(s)[24] = 0x5a;
  if (unlock(s))
    return -5;
  CFRelease(s);
  if (base(shared)[24] != 0x5a)
    return -6;
  CFRelease(shared);
  if (lookup(number) || create(@{*w : @2, *y : @3, *pitch : @4,
                                  *format : @0x42475241}))
    return -7;
  return dlclose(h);
}

static id dynamic_runtime_echo(id self, SEL cmd, id value) {
  (void)self;
  (void)cmd;
  return value;
}

static id dynamic_runtime_echo_self(id self, SEL cmd, id value) {
  (void)cmd;
  (void)value;
  return self;
}

typedef struct {
  uint32_t a, b, c, marker;
} HyperHLESuperValues;

static HyperHLESuperValues dynamic_runtime_values(id self, SEL cmd, int a,
                                                 int b, int c) {
  (void)self;
  (void)cmd;
  HyperHLESuperValues values = {a, b, c, 0x12345678};
  return values;
}

struct HyperHLESuperContext {
  id receiver;
  Class superclass;
};

extern id objc_msgSendSuper(struct HyperHLESuperContext *, SEL, id);
extern HyperHLESuperValues objc_msgSendSuper_stret(struct HyperHLESuperContext *,
                                                  SEL, int, int, int);
static id (*const relocatedSuper)(struct HyperHLESuperContext *, SEL, id) =
    objc_msgSendSuper;
static HyperHLESuperValues (*const relocatedSuperStret)(
    struct HyperHLESuperContext *, SEL, int, int, int) = objc_msgSendSuper_stret;

// MonoTouch builds its AppDelegate through this public runtime sequence.
// Check the class/metaclass graph, publication, inherited dispatch and ivars.
// https://github.com/apple-oss-distributions/objc4/blob/objc4-532.2/runtime/objc-runtime-new.mm
// https://developer.apple.com/documentation/objectivec/class_addivar(_:_:_:_:_:)
int test_objc_dynamic_class_pair(void) {
  const char *name = "HyperHLEDynamicRuntimeProbe";
  Class parent = [NSObject class];
  Class cls = objc_allocateClassPair(parent, name, 16);
  if (cls == nil || objc_getClass(name) != nil)
    return -1;
  Class meta = object_getClass(cls);
  Class parentMeta = object_getClass(parent);
  if (!class_isMetaClass(meta) || class_isMetaClass(cls) ||
      class_getSuperclass(cls) != parent ||
      class_getSuperclass(meta) != parentMeta ||
      object_getClass(meta) != object_getClass(parentMeta))
    return -2;
  if (objc_allocateClassPair(cls, "HyperHLEPrematureSubclass", 0) != nil)
    return -3;
  if (class_addIvar(meta, "invalid", 4, 2, "@"))
    return -4;
  if (!class_addIvar(cls, "byte", 1, 0, "c"))
    return -5;
  char *ivarName = strdup("value");
  char *ivarType = strdup("@");
  BOOL added = class_addIvar(cls, ivarName, sizeof(id), 3, ivarType);
  memset(ivarName, 0, 5);
  memset(ivarType, 0, 1);
  free(ivarName);
  free(ivarType);
  if (!added || class_addIvar(cls, "value", sizeof(id), 2, "@"))
    return -6;
  SEL echo = sel_registerName("hyperhleEcho:");
  if (!class_addMethod(cls, echo, (IMP)dynamic_runtime_echo, "@@:@") ||
      !class_addMethod(meta, echo, (IMP)dynamic_runtime_echo, "@@:@"))
    return -7;
  uint32_t *classExtra = object_getIndexedIvars(cls);
  uint32_t *metaExtra = object_getIndexedIvars(meta);
  for (int i = 0; i < 4; i++) {
    classExtra[i] = 0x12345678;
    metaExtra[i] = 0x87654321;
  }
  if (object_getClass(cls) != meta ||
      object_getClass(meta) != object_getClass(parentMeta))
    return -8;
  objc_registerClassPair(cls);
  if (objc_getClass(name) != cls || objc_allocateClassPair(parent, name, 0) != nil)
    return -9;
  if (class_addIvar(cls, "late", 1, 0, "c"))
    return -10;
  Ivar byte = class_getInstanceVariable(cls, "byte");
  Ivar value = class_getInstanceVariable(cls, "value");
  size_t parentSize = class_getInstanceSize(parent);
  size_t valueOffset = (parentSize + 1 + 7) & ~(size_t)7;
  if (byte == NULL || value == NULL || ivar_getOffset(byte) != parentSize ||
      ivar_getOffset(value) != valueOffset ||
      class_getInstanceSize(cls) != valueOffset + sizeof(id))
    return -11;
  id object = [cls new];
  id sentinel = [NSObject new];
  if (object == nil || object_getClass(object) != cls ||
      ![object respondsToSelector:@selector(retain)])
    return -12;
  object_setIvar(object, value, sentinel);
  if (object_setInstanceVariable(object, "value", NULL) != value ||
      object_getIvar(object, value) != nil ||
      object_setInstanceVariable(object, "value", sentinel) != value ||
      object_setInstanceVariable(object, "missing", sentinel) != NULL)
    return -23;
  void *peer = NULL;
  if (object_getInstanceVariable(object, "value", &peer) != value || peer != sentinel)
    return -24;
  if (object_getIvar(object, value) != sentinel ||
      [object performSelector:echo withObject:sentinel] != sentinel ||
      [(id)cls performSelector:echo withObject:sentinel] != sentinel)
    return -13;
  Class child = objc_allocateClassPair(cls, "HyperHLEDynamicRuntimeChild", 0);
  if (child == nil || !class_addIvar(child, "tail", 2, 1, "s"))
    return -14;
  objc_registerClassPair(child);
  Ivar tail = class_getInstanceVariable(child, "tail");
  if (class_getInstanceVariable(child, "value") != value ||
      ivar_getOffset(tail) != class_getInstanceSize(cls))
    return -15;
  id childObject = [child new];
  if ([childObject performSelector:echo withObject:sentinel] != sentinel ||
      !class_addMethod(child, echo, (IMP)dynamic_runtime_echo_self, "@@:@") ||
      [childObject performSelector:echo withObject:sentinel] != childObject)
    return -16;
  // objc_msgSendSuper uses the supplied superclass directly; Super2 would
  // skip it. Check the original receiver and ordinary argument forwarding.
  // https://developer.apple.com/documentation/objectivec/objc_msgsendsuper
  id (*sendSuper)(struct HyperHLESuperContext *, SEL, id) =
      dlsym(RTLD_DEFAULT, "objc_msgSendSuper");
  struct HyperHLESuperContext context = {childObject, cls};
  if (sendSuper == NULL || sendSuper(&context, echo, sentinel) != sentinel ||
      relocatedSuper(&context, echo, sentinel) != sentinel)
    return -19;
  SEL valuesSelector = sel_registerName("hyperhleValues:second:third:");
  if (!class_addMethod(cls, valuesSelector, (IMP)dynamic_runtime_values,
                       "{HyperHLESuperValues=IIII}@:iii"))
    return -20;
  HyperHLESuperValues (*sendSuperStret)(struct HyperHLESuperContext *, SEL,
                                      int, int, int) =
      dlsym(RTLD_DEFAULT, "objc_msgSendSuper_stret");
  if (sendSuperStret == NULL)
    return -21;
  HyperHLESuperValues values = sendSuperStret(&context, valuesSelector, 11, 22, 33);
  if (values.a != 11 || values.b != 22 || values.c != 33 ||
      values.marker != 0x12345678)
    return -22;
  values = relocatedSuperStret(&context, valuesSelector, 44, 55, 66);
  if (values.a != 44 || values.b != 55 || values.c != 66 ||
      values.marker != 0x12345678)
    return -25;
  [childObject release];
  [object release];
  [sentinel release];
  objc_disposeClassPair(child);
  objc_disposeClassPair(cls);
  if (objc_getClass(name) != nil)
    return -17;
  Class root = objc_allocateClassPair(nil, "HyperHLEDynamicRuntimeRoot", 0);
  Class rootMeta = object_getClass(root);
  if (class_getSuperclass(root) != nil ||
      class_getSuperclass(rootMeta) != root || object_getClass(rootMeta) != rootMeta)
    return -18;
  objc_disposeClassPair(root);
  return 0;
}

static int perform_selector_on_main_thread_calls;

@interface MPMoviePlayerController : NSObject
- (instancetype)initWithContentURL:(NSURL *)url;
- (NSInteger)playbackState;
- (void)stop;
- (UIView *)view;
- (UIView *)backgroundView;
@end

// https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/MemoryMgmt/Articles/mmRules.html
static int test_movie_view_ownership(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  MPMoviePlayerController *player = [MPMoviePlayerController new];
  UIView *view = [[player view] retain];
  UIView *background = [[player backgroundView] retain];
  [player release];
  [pool drain];
  int result = [view retainCount] == 1 && [background retainCount] == 1 ? 0 : -1;
  [view release];
  [background release];
  return result;
}

static int movie_finish_count;

@interface MovieFinishProbe : NSObject
- (void)finished:(NSNotification *)notification;
@end

@implementation MovieFinishProbe
- (void)finished:(NSNotification *)notification {
  MPMoviePlayerController *player = [notification object];
  id reason = [[notification userInfo]
      objectForKey:@"MPMoviePlayerPlaybackDidFinishReasonUserInfoKey"];
  if ([player playbackState] != 0 || ![reason isEqual:[NSNumber numberWithInt:0]])
    movie_finish_count = -100;
  if (++movie_finish_count == 1) [player stop];
}
@end

// https://developer.apple.com/documentation/mediaplayer/mpmovieplayerplaybackdidfinishnotification
// https://stackoverflow.com/questions/11289401/
static int test_movie_stop_notification(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  // Exercise placeholder playback using a local file without a video track.
  NSURL *url = [NSURL fileURLWithPath:@"test_1x1_black_pixel.jpg"];
  MPMoviePlayerController *player =
      [[MPMoviePlayerController alloc] initWithContentURL:url];
  MovieFinishProbe *probe = [MovieFinishProbe new];
  NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
  movie_finish_count = 0;
  [center addObserver:probe selector:@selector(finished:)
                 name:@"MPMoviePlayerPlaybackDidFinishNotification" object:player];
  [player stop];
  [player stop];
  [center removeObserver:probe];
  [probe release];
  [player release];
  [pool drain];
  return movie_finish_count == 1 ? 0 : -1;
}

static pthread_t playback_thread;

@interface PerformSelectorOnMainThreadProbe : NSObject
- (void)play;
- (void)signal:(id)object;
@end

@implementation PerformSelectorOnMainThreadProbe
- (void)play {
  playback_thread = pthread_self();
}
- (void)signal:(id)object {
  (void)object;
  perform_selector_on_main_thread_calls++;
}
@end

// https://developer.apple.com/documentation/objectivec/nsobject-swift.class/perform(_:with:afterdelay:)
static void *queue_delayed_selectors(void *probe) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  [(id)probe performSelector:@selector(signal:) withObject:nil afterDelay:0];
  [NSObject cancelPreviousPerformRequestsWithTarget:(id)probe];
  [(id)probe performSelector:@selector(play) withObject:nil afterDelay:0];
  [(id)probe performSelector:@selector(signal:) withObject:(id)probe afterDelay:0];
  for (int i = 0; i < 2; i++)
    [(id)probe performSelector:@selector(signal:) withObject:nil afterDelay:0];
  [NSObject cancelPreviousPerformRequestsWithTarget:(id)probe
                                           selector:@selector(signal:)
                                             object:nil];
  if (!playback_thread && !perform_selector_on_main_thread_calls) {
    [[NSRunLoop currentRunLoop] runMode:NSDefaultRunLoopMode
                            beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.1]];
  } else {
    perform_selector_on_main_thread_calls = -10;
  }
  [pool drain];
  return NULL;
}

static int test_delayed_selector_worker(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  PerformSelectorOnMainThreadProbe *probe = [PerformSelectorOnMainThreadProbe new];
  playback_thread = NULL;
  perform_selector_on_main_thread_calls = 0;
  pthread_t worker;
  int result = pthread_create(&worker, NULL, queue_delayed_selectors, probe);
  if (!result) result = pthread_join(worker, NULL);
  if (!result && (playback_thread != worker || perform_selector_on_main_thread_calls != 1))
    result = -1;
  [probe release];
  [pool drain];
  return result;
}

static void *queue_playback(void *probe) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  [(id)probe performSelectorOnMainThread:@selector(play)
                             withObject:nil
                          waitUntilDone:NO];
  [pool drain];
  return NULL;
}

// https://developer.apple.com/documentation/objectivec/nsobject-swift.class/performselector(onmainthread:with:waituntildone:)
static int test_main_thread_playback(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  PerformSelectorOnMainThreadProbe *probe = [PerformSelectorOnMainThreadProbe new];
  pthread_t worker;
  playback_thread = NULL;
  int result = pthread_create(&worker, NULL, queue_playback, probe);
  if (!result) result = pthread_join(worker, NULL);
  if (!result && playback_thread != NULL) result = -1;
  if (!result) {
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:1.0];
    [[NSRunLoop mainRunLoop] runMode:NSDefaultRunLoopMode beforeDate:deadline];
    if (playback_thread != pthread_self()) result = -2;
  }
  [probe release];
  [pool drain];
  return result;
}

int test_performSelectorOnMainThread_mainThreadDeferred(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  PerformSelectorOnMainThreadProbe *probe =
      [[PerformSelectorOnMainThreadProbe alloc] init];
  perform_selector_on_main_thread_calls = 0;

  [probe performSelectorOnMainThread:@selector(signal:)
                          withObject:nil
                       waitUntilDone:YES];
  if (perform_selector_on_main_thread_calls != 1) {
    [probe release];
    [pool drain];
    return -1;
  }

  [probe performSelectorOnMainThread:@selector(signal:)
                          withObject:nil
                       waitUntilDone:NO];
  if (perform_selector_on_main_thread_calls != 1) {
    [probe release];
    [pool drain];
    return -2;
  }

  NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:1.0];
  [[NSRunLoop mainRunLoop] runMode:NSDefaultRunLoopMode beforeDate:deadline];
  int result = perform_selector_on_main_thread_calls == 2 ? 0 : -3;

  [probe release];
  [pool drain];
  return result;
}

int test_UIApplication_canOpenURL_own_registered_scheme(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  UIApplication **slot = dlsym(RTLD_DEFAULT, "UIApp");
  UIApplication *application = [[UIApplication alloc] init];
  if (!slot || *slot != application || [UIApplication sharedApplication] != application) {
    [pool drain];
    return -4;
  }
  NSURL *registered = [NSURL URLWithString:@"HYPERHLE-TEST://callback"];
  NSURL *unregistered =
      [NSURL URLWithString:@"hyperhle-unregistered://callback"];
  if (application == nil || registered == nil || unregistered == nil) {
    [pool drain];
    return -1;
  }
  if (![application canOpenURL:registered]) {
    [pool drain];
    return -2;
  }
  if ([application canOpenURL:unregistered]) {
    [pool drain];
    return -3;
  }
  [pool drain];
  return 0;
}

@interface NSFileManager : NSObject
+ (instancetype)defaultManager;
- (BOOL)fileExistsAtPath:(NSString *)path;
@end

// https://developer.apple.com/documentation/foundation/filemanager/default
int test_NSFileManager_sharedLifetime(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSFileManager *shared = [NSFileManager defaultManager];
  // Legacy clients sometimes release the borrowed process singleton.
  [shared release];
  [pool drain];

  pool = [NSAutoreleasePool new];
  NSObject *other = [NSObject new];
  NSFileManager *local = [NSFileManager new];
  NSFileManager *again = [NSFileManager defaultManager];
  BOOL ok = again && again == shared && again != local && again != other &&
            [again fileExistsAtPath:@"/"];
  [local release];
  [other release];
  [pool drain];
  return ok ? 0 : -1;
}

int test_NSBundle_subbundleCacheRetainsAutoreleasedBundle(void) {
  NSString *identifier = @"org.touchhle.TestResources";
  NSAutoreleasePool *innerPool = [[NSAutoreleasePool alloc] init];
  NSString *path = [[NSBundle mainBundle] pathForResource:@"TestResources"
                                                   ofType:@"bundle"];
  if (path == nil) {
    [innerPool drain];
    return -1;
  }
  NSBundle *created = [NSBundle bundleWithPath:path];
  if (created == nil) {
    [innerPool drain];
    return -2;
  }
  [innerPool drain];

  NSBundle *cached = [NSBundle bundleWithIdentifier:identifier];
  if (cached == nil)
    return -3;
  if (![[cached bundleIdentifier] isEqualToString:identifier])
    return -4;
  if ([cached pathForResource:@"marker" ofType:@"txt"] == nil)
    return -5;
  return 0;
}

// Test directory-scoped lookups with two resources that share a filename.
int test_NSBundle_resource_subdirectory(void) {
  NSBundle *mainBundle = [NSBundle mainBundle];
  NSBundle *bundle = [NSBundle
      bundleWithPath:[mainBundle pathForResource:@"TestResources" ofType:@"bundle"]];
  NSString *scene = [bundle pathForResource:@"transition"
                                    ofType:@"txt"
                               inDirectory:@"Scene"];
  if (![scene hasSuffix:@"/Scene/transition.txt"])
    return -1;
  NSString *cutscene = [bundle pathForResource:@"Cutscene/transition"
                                       ofType:@"txt"];
  if (![cutscene hasSuffix:@"/Cutscene/transition.txt"])
    return -2;

  if ([bundle pathForResource:@"transition"
                       ofType:@"txt"
                  inDirectory:@"Missing"] != nil)
    return -3;
  if ([bundle pathForResource:@"Missing/transition" ofType:@"txt"] != nil)
    return -4;
  if ([bundle pathForResource:@"transition" ofType:@"txt"] != nil)
    return -5;
  // https://developer.apple.com/documentation/foundation/bundle/path(forresource:oftype:indirectory:)-swift.type.method
  NSString *root = [bundle bundlePath];
  NSString *info = [NSBundle pathForResource:@"Info" ofType:@"plist" inDirectory:root];
  if (![info isEqualToString:[root stringByAppendingPathComponent:@"Info.plist"]])
    return -6;
  if ([NSBundle pathForResource:@"Info" ofType:@"plist" inDirectory:info] != nil)
    return -7;
  return 0;
}

// TODO: include from <mach/thread_act.h> once available in the common-sdk
extern kern_return_t thread_suspend(mach_port_t target_act);
extern kern_return_t thread_resume(mach_port_t target_act);
extern kern_return_t thread_get_state(mach_port_t target_act, int flavor,
                                      natural_t *old_state,
                                      natural_t *old_state_count);
extern kern_return_t thread_info(mach_port_t target_act, natural_t flavor,
                                 integer_t *thread_info_out,
                                 natural_t *thread_info_out_cnt);

// Declare test functions from other files.

@interface UIColor (ColorTests)
- (BOOL)isEqual:(id)other;
- (NSUInteger)hash;
- (BOOL)getRed:(CGFloat *)red green:(CGFloat *)green
          blue:(CGFloat *)blue alpha:(CGFloat *)alpha;
@end

// https://developer.apple.com/documentation/objectivec/nsobjectprotocol/isequal(_:)
static int test_UIColor_equality(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UIColor *black = [UIColor blackColor];
  NSAutoreleasePool *inner = [NSAutoreleasePool new];
  UIColor *copy = [UIColor colorWithWhite:-0.0f alpha:1];
  NSDictionary *colors = [@{copy : @"black"} retain];
  CGFloat alpha = 0;
  BOOL ok = ![black isEqual:@{}] && ![black isEqual:nil] &&
            ![black isEqual:[UIColor clearColor]] && [black isEqual:copy] &&
            [copy isEqual:black] && [black hash] == [copy hash] &&
            [copy getRed:NULL green:NULL blue:NULL alpha:&alpha] && alpha == 1;
  [inner drain];
  ok = ok && [[colors objectForKey:black] isEqualToString:@"black"];
  [colors release];
  [pool drain];
  return ok ? 0 : -1;
}

int test_AutoreleasePool(void);    // AutoReleasePoolTest.m
int test_CGAffineTransform(void);  // CGAffineTransform.c
int test_RespondsToSelector(void); // RespondsToSelector.m
int test_GKAchievement(void);             // AchievementTests.m
int test_GKScore_and_GKLeaderboard(void); // AchievementTests.m
int test_achievement_libraries(void);     // AchievementTests.m
int test_GKViewControllers(void);        // AchievementTests.m
int test_GKMatchmakerViewController(void); // AchievementTests.m
int test_achievement_library_screens(void); // AchievementTests.m
int test_message_forwarding(void);        // MessageForwarding.m
int test_NSProxy_grabs_invocations(void); // MessageForwarding.m
int test_dynamic_method_resolution(void); // MessageForwarding.m
int test_NSUndoManager(void);             // MessageForwarding.m
// FoundationCopyTests.m
int test_NSHashTable_copy_is_independent(void);
int test_NSData_base64_data(void);
int test_NSMutableArray_sortUsingDescriptors(void);
int test_Initialize(void);         // Initialize.m
int test_runtime_import_helpers(void);
int test_binary_heap_callbacks(void);
int test_value_transformer_registry(void);
int test_dispatch_objc_ownership(void);
int test_run_loop_block_modes(void);
int test_dispatch_main_queue_async(void);     // DispatchMainQueue.m
int test_operation_blocks(void);              // DispatchMainQueue.m
int test_dispatch_main_queue_serial(void);    // DispatchMainQueue.m
int test_dispatch_main_queue_sync(void);      // DispatchMainQueue.m
int test_dispatch_queue_thread_identity(void); // DispatchMainQueue.m
int test_dispatch_background_async(void);     // DispatchMainQueue.m
int test_dispatch_background_serial(void);    // DispatchMainQueue.m
int test_dispatch_background_deadline(void);  // DispatchMainQueue.m
int test_dispatch_background_group(void);     // DispatchMainQueue.m
int test_dispatch_background_barrier(void);   // DispatchMainQueue.m
int test_dispatch_sync_after_barrier(void);   // DispatchMainQueue.m
int test_dispatch_deferred_queue_lifetime(void); // DispatchMainQueue.m
int test_CADisplayLink_refresh_clock(void);    // DispatchMainQueue.m
int test_NSLock_deadlines(void);              // LockDeadlines.m

#ifndef DEFINE_ME_WHEN_BUILDING_ON_MACOS
int test_cpp_virtual_inheritance(void); // CppVirtualInheritance.cpp

// ARM C++ ABI §3.1.5. Explicitly use r0 after constructing a GNU COW
// string, as a compiler can do when chaining a call on a temporary.
// https://github.com/ARM-software/abi-aa/blob/main/cppabi32/cppabi32.rst
static int test_cpp_string_this_return(void) {
  typedef struct { const char *data; } String;
  extern String *_ZNSsC1EPKcRKSaIcE(String *, const char *, const void *);
  extern String *_ZNSsC1ERKSs(String *, const String *);
  extern String *_ZNSs6appendEmc(String *, unsigned long, char);
  extern String *_ZNSsD1Ev(String *);
  String source, copy;
  char allocator = 0;
  if (_ZNSsC1EPKcRKSaIcE(&source, "abc", &allocator) != &source)
    return -1;
  String *receiver = _ZNSsC1ERKSs(&copy, &source);
  if (receiver != &copy)
    return -2;
  if (_ZNSs6appendEmc(receiver, 1, '\n') != &copy ||
      strcmp(copy.data, "abc\n") || strcmp(source.data, "abc"))
    return -3;
  if (_ZNSsD1Ev(&copy) != &copy || _ZNSsD1Ev(&source) != &source)
    return -4;
  return 0;
}
#endif

// Exercise the 32-bit Blocks ABI directly, without requiring -fblocks or
// newer SDK headers. In particular, overwriting the stack literal must not
// destroy a callback retained for a later timer invocation.
extern void *_Block_copy(const void *);
extern void _Block_release(const void *);
extern void _Block_object_assign(void *, const void *, int);
extern void _Block_object_dispose(const void *, int);

struct TestBlock;
struct TestBlockDescriptor {
  unsigned long reserved, size;
  void (*copy)(struct TestBlock *, const struct TestBlock *);
  void (*dispose)(const struct TestBlock *);
};
struct TestBlock {
  void *isa;
  unsigned int flags, reserved;
  int (*invoke)(const struct TestBlock *);
  const struct TestBlockDescriptor *descriptor;
  int captured;
};
static int block_copies, block_disposals;
static int test_block_invoke(const struct TestBlock *block) {
  return block->captured;
}
static void test_block_copy_helper(struct TestBlock *dst,
                                   const struct TestBlock *src) {
  block_copies++;
  dst->captured = src->captured;
}
static void test_block_dispose_helper(const struct TestBlock *block) {
  (void)block;
  block_disposals++;
}
int test_Block_lifetime(void) {
  const struct TestBlockDescriptor descriptor = {
      0, sizeof(struct TestBlock), test_block_copy_helper,
      test_block_dispose_helper};
  struct TestBlock stack = {
      NULL, 1u << 25, 0, test_block_invoke, &descriptor, 42};
  block_copies = block_disposals = 0;
  struct TestBlock *heap = _Block_copy(&stack);
  if (heap == &stack || block_copies != 1) return 1;
  memset(&stack, 0, sizeof(stack));
  if (heap->invoke(heap) != 42) return 2;
  void *second = _Block_copy(heap);
  if (second != heap || block_copies != 1) return 3;
  void *captured_block = NULL;
  _Block_object_assign(&captured_block, heap, 7);
  if (captured_block != heap || block_copies != 1) return 8;
  _Block_object_dispose(captured_block, 7);
  _Block_release(heap);
  if (block_disposals != 0) return 4;
  _Block_release(second);
  if (block_disposals != 1) return 5;
  struct TestBlock global = {
      NULL, 1u << 28, 0, test_block_invoke, &descriptor, 7};
  if (_Block_copy(&global) != &global) return 6;
  _Block_release(&global);
  if (_Block_copy(NULL) != NULL) return 7;
  _Block_release(NULL);
  return 0;
}

int test_Block_autorelease(void) {
  const struct TestBlockDescriptor descriptor = {
      0, sizeof(struct TestBlock), test_block_copy_helper,
      test_block_dispose_helper};
  struct TestBlock stack = {
      NSClassFromString(@"_touchHLE_NSBlock"), 1u << 25, 0, test_block_invoke,
      &descriptor, 42};
  block_copies = block_disposals = 0;
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  id heap = _Block_copy(&stack);
  if ([heap autorelease] != heap || [(id)&stack autorelease] != (id)&stack)
    return 1;
  if (block_disposals != 0) return 2;
  [pool drain];
  if (block_copies != 1 || block_disposals != 1) return 3;
  return 0;
}

int test_Block_byref_lifetime(void) {
  struct TestByref {
    void *isa;
    struct TestByref *forwarding;
    unsigned int flags, size;
    int value;
  } stack = {NULL, NULL, 0, sizeof(struct TestByref), 42};
  stack.forwarding = &stack;
  struct TestByref *first = NULL, *second = NULL;
  _Block_object_assign(&first, &stack, 8);
  if (first == &stack || first->forwarding != first ||
      stack.forwarding != first || first->value != 42) return 1;
  _Block_object_assign(&second, &stack, 8);
  if (second != first) return 2;
  stack.forwarding->value = 77;
  _Block_object_dispose(&stack, 8); // leave the originating stack scope
  memset(&stack, 0, sizeof(stack));
  if (second->value != 77) return 3;
  _Block_object_dispose(first, 8);
  if (second->value != 77) return 4;
  _Block_object_dispose(second, 8);
  return 0;
}

// GKLocalPlayer keeps the app's authentication handlers and calls them on a
// later run-loop turn. Each handler below is a stack block (built by hand, as
// above) that retains an object; the stack literal is cleared before the run
// loop runs.
@interface GKLocalPlayer : NSObject
+ (GKLocalPlayer *)localPlayer;
- (BOOL)isAuthenticated;
- (void)authenticateWithCompletionHandler:(id)handler;
- (void)setAuthenticateHandler:(id)handler;
@end
extern NSString *const GKPlayerAuthenticationDidChangeNotificationName;

static int gk_calls, gk_ok, gk_gone, gk_clear_in_handler;

@interface GKTestProbe : NSObject
@end
@implementation GKTestProbe
- (void)dealloc {
  gk_gone = 1;
  [super dealloc];
}
@end

@interface GKTestObserver : NSObject
- (void)authChanged:(NSNotification *)notification;
@end
@implementation GKTestObserver
- (void)authChanged:(NSNotification *)notification {
  (void)notification;
  [[GKLocalPlayer localPlayer] setAuthenticateHandler:nil];
}
@end

struct GKTestHandler;
struct GKTestHandlerDescriptor {
  unsigned long reserved, size;
  void (*copy)(struct GKTestHandler *, const struct GKTestHandler *);
  void (*dispose)(const struct GKTestHandler *);
};
struct GKTestHandler {
  void *isa;
  unsigned int flags, reserved;
  void *invoke;
  const struct GKTestHandlerDescriptor *descriptor;
  id captured;
};
static void gk_handler_copy(struct GKTestHandler *dst,
                            const struct GKTestHandler *src) {
  _Block_object_assign(&dst->captured, src->captured, 3);
}
static void gk_handler_dispose(const struct GKTestHandler *block) {
  _Block_object_dispose(block->captured, 3);
}
static const struct GKTestHandlerDescriptor gk_handler_descriptor = {
    0, sizeof(struct GKTestHandler), gk_handler_copy, gk_handler_dispose};
// void (^)(NSError *error)
static void gk_completion_invoke(struct GKTestHandler *block, id error) {
  gk_calls++;
  gk_ok = error == nil && !gk_gone && [block->captured retainCount] == 1;
}
// void (^)(UIViewController *viewController, NSError *error)
static void gk_handler_invoke(struct GKTestHandler *block, id vc, id error) {
  gk_calls++;
  if (gk_clear_in_handler)
    [[GKLocalPlayer localPlayer] setAuthenticateHandler:nil];
  // The block and what it captured must live until it returns.
  gk_ok = vc == nil && error == nil && !gk_gone &&
          [block->captured retainCount] == 1;
}

enum { GK_COMPLETION, GK_HANDLER, GK_CLEAR_IN_HANDLER };
static int gk_run(int kind) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  struct GKTestHandler stack = {
      NULL,
      1u << 25,
      0,
      kind == GK_COMPLETION ? (void *)gk_completion_invoke
                            : (void *)gk_handler_invoke,
      &gk_handler_descriptor,
      nil};
  gk_calls = gk_ok = gk_gone = 0;
  gk_clear_in_handler = kind == GK_CLEAR_IN_HANDLER;
  stack.captured = [[GKTestProbe alloc] init];
  GKLocalPlayer *player = [GKLocalPlayer localPlayer];
  // Nobody is signed in before the app asks for it the first time.
  static BOOL asked;
  BOOL too_early = !asked && [player isAuthenticated];
  asked = YES;
  if (kind == GK_COMPLETION)
    [player authenticateWithCompletionHandler:(id)&stack];
  else
    [player setAuthenticateHandler:(id)&stack];
  [stack.captured release];
  int early = gk_calls; // GameKit returns before calling the handler
  memset(&stack, 0, sizeof(stack));
  for (int i = 0; i < 3 && !gk_calls; i++) {
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:0.05];
    [[NSRunLoop mainRunLoop] runMode:NSDefaultRunLoopMode beforeDate:deadline];
  }
  BOOL authenticated = [player isAuthenticated];
  // Once GameKit drops the handler, the captured object goes too.
  [player setAuthenticateHandler:nil];
  [pool drain];
  if (early != 0)
    return -1;
  if (gk_calls != 1)
    return -2;
  if (!gk_ok)
    return -3;
  if (!gk_gone)
    return -4;
  if (!authenticated)
    return -5;
  if (too_early)
    return -6;
  return 0;
}

int test_GKLocalPlayer_authenticateWithCompletionHandler(void) {
  return gk_run(GK_COMPLETION);
}

int test_GKLocalPlayer_authenticateHandler(void) { return gk_run(GK_HANDLER); }

int test_GKLocalPlayer_authenticateHandler_clearedByHandler(void) {
  return gk_run(GK_CLEAR_IN_HANDLER);
}

// GameKit posts the auth change notification before calling the handler.
// touchHLE still calls the handler it was delivering (not checked on iOS).
int test_GKLocalPlayer_authenticateHandler_clearedByObserver(void) {
  GKTestObserver *observer = [[GKTestObserver alloc] init];
  [[NSNotificationCenter defaultCenter]
      addObserver:observer
         selector:@selector(authChanged:)
             name:GKPlayerAuthenticationDidChangeNotificationName
           object:nil];
  int result = gk_run(GK_HANDLER);
  [[NSNotificationCenter defaultCenter] removeObserver:observer];
  [observer release];
  return result;
}

// === Main code ===

int test_CGGeometry() {
  CGRect testRect;
  testRect.origin.x = 2.0;
  testRect.origin.y = 3.0;
  testRect.size.width = 100.0;
  testRect.size.height = 200.0;

  if (!(CGRectGetMinX(testRect) == testRect.origin.x &&
        CGRectGetMinX(testRect) == 2.0))
    return -1;
  if (!(CGRectGetMaxX(testRect) == testRect.origin.x + testRect.size.width &&
        CGRectGetMaxX(testRect) == 102.0))
    return -2;

  if (!(CGRectGetMinY(testRect) == testRect.origin.y &&
        CGRectGetMinY(testRect) == 3.0))
    return -3;

  if (!(CGRectGetMaxY(testRect) == testRect.origin.y + testRect.size.height &&
        CGRectGetMaxY(testRect) == 203.0))
    return -4;

  if (!(CGRectGetHeight(testRect) == testRect.size.height))
    return -5;

  if (!(CGRectGetWidth(testRect) == testRect.size.width))
    return -6;

  return 0;
}

int int_compar(const void *a, const void *b) { return *(int *)a - *(int *)b; }

int sort_and_check(int nel, int *arr, int *expected_arr) {
  qsort(arr, nel, sizeof(int), &int_compar);
  return memcmp(arr, expected_arr, nel * sizeof(int));
}

int context_compar(void *context, const void *a, const void *b) {
  return *(int *)context * int_compar(a, b);
}

// The context comes before the comparator, as in BSD.
int test_qsort_r(void) {
  int descending = -1;
  int sorted[] = {3, 2, 1};
  int a[] = {2, 3, 1};
  qsort_r(a, 3, sizeof(int), &descending, context_compar);
  if (memcmp(a, sorted, sizeof(a)))
    return -1;
  int b[] = {2, 1, 3}, c[] = {3, 1, 2}, ascending[] = {1, 2, 3};
  if (heapsort(b, 3, sizeof(int), int_compar) ||
      memcmp(b, ascending, sizeof(b)))
    return -2;
  if (mergesort(c, 3, sizeof(int), int_compar) ||
      memcmp(c, ascending, sizeof(c)))
    return -3;
  return 0;
}

int test_qsort() {
  // empty
  int res = sort_and_check(0, (int[]){}, (int[]){});
  if (res != 0)
    return -1;
  // one element
  res = sort_and_check(1, (int[]){42}, (int[]){42});
  if (res != 0)
    return -1;
  // even size
  res = sort_and_check(4, (int[]){4, 3, 2, 1}, (int[]){1, 2, 3, 4});
  if (res != 0)
    return -1;
  // odd size
  res =
      sort_and_check(5, (int[]){1, -1, 2, 1024, 4}, (int[]){-1, 1, 2, 4, 1024});
  if (res != 0)
    return -1;
  return 0;
}

char *str_format(const char *format, ...) {
  char *str = malloc(256);
  if (str == NULL) {
    exit(EXIT_FAILURE);
  }
  va_list args;
  va_start(args, format);
  vsnprintf(str, 256, format, args);
  va_end(args);
  return str;
}

int test_vsnprintf() {
  char *str;

  // Test %s
  str = str_format("%s", "test");
  if (strcmp(str, "test") != 0) {
    free(str);
    return -1;
  }
  free(str);
  // Test %s NULL
  str = str_format("%s", NULL);
  if (strcmp(str, "(null)") != 0) {
    free(str);
    return -2;
  }
  free(str);
  // Test % without a specifier
  str = str_format("abc%");
  if (strcmp(str, "abc") != 0) {
    free(str);
    return -3;
  }
  free(str);
  // Test %x
  str = str_format("%x", 2042);
  if (strcmp(str, "7fa") != 0) {
    free(str);
    return -4;
  }
  free(str);
  str = str_format("0x%08x", 184638698);
  if (strcmp(str, "0x0b015cea") != 0) {
    free(str);
    return -5;
  }
  free(str);
  // Test %d
  str = str_format("%d|%8d|%08d|%.d|%8.d|%.3d|%8.3d|%08.3d|%*d|%0*d", 5, 5, 5,
                   5, 5, 5, 5, 5, 8, 5, 8, 5);
  if (strcmp(str, "5|       5|00000005|5|       5|005|     005|     005|       "
                  "5|00000005") != 0) {
    free(str);
    return -6;
  }
  free(str);
  // Test %d with alternative form
  str = str_format("%#.2d", 5);
  if (strcmp(str, "05") != 0) {
    free(str);
    return -7;
  }
  free(str);
  // Test %f
  str = str_format("%f|%8f|%08f|%.f|%8.f|%.3f|%8.3f|%08.3f|%*f|%0*f", 10.12345,
                   10.12345, 10.12345, 10.12345, 10.12345, 10.12345, 10.12345,
                   10.12345, 8, 10.12345, 8, 10.12345);
  if (strcmp(str, "10.123450|10.123450|10.123450|10|      10|10.123|  "
                  "10.123|0010.123|10.123450|10.123450") != 0) {
    free(str);
    return -8;
  }
  free(str);
  str = str_format("%f|%8f|%08f|%.f|%8.f|%.3f|%8.3f|%08.3f|%*f|%0*f", -10.12345,
                   -10.12345, -10.12345, -10.12345, -10.12345, -10.12345,
                   -10.12345, -10.12345, 8, -10.12345, 8, -10.12345);
  if (strcmp(str, "-10.123450|-10.123450|-10.123450|-10|     -10|-10.123| "
                  "-10.123|-010.123|-10.123450|-10.123450") != 0) {
    free(str);
    return -9;
  }
  free(str);
  // Test %e
  str = str_format("%e|%8e|%08e|%.e|%8.e|%.3e|%8.3e|%08.3e|%*e|%0*e", 10.12345,
                   10.12345, 10.12345, 10.12345, 10.12345, 10.12345, 10.12345,
                   10.12345, 8, 10.12345, 8, 10.12345);
  if (strcmp(str,
             "1.012345e+01|1.012345e+01|1.012345e+01|1e+01|   "
             "1e+01|1.012e+01|1.012e+01|1.012e+01|1.012345e+01|1.012345e+01") !=
      0) {
    free(str);
    return -10;
  }
  free(str);
  str = str_format("%e|%8e|%08e|%.e|%8.e|%.3e|%8.3e|%08.3e|%*e|%0*e", -10.12345,
                   -10.12345, -10.12345, -10.12345, -10.12345, -10.12345,
                   -10.12345, -10.12345, 8, -10.12345, 8, -10.12345);
  if (strcmp(str, "-1.012345e+01|-1.012345e+01|-1.012345e+01|-1e+01|  "
                  "-1e+01|-1.012e+01|-1.012e+01|-1.012e+01|-1.012345e+01|-1."
                  "012345e+01") != 0) {
    free(str);
    return -11;
  }
  free(str);
  // Test %g
  str = str_format("%g|%8g|%08g|%.g|%8.g|%.3g|%8.3g|%08.3g|%*g|%0*g", 10.12345,
                   10.12345, 10.12345, 10.12345, 10.12345, 10.12345, 10.12345,
                   10.12345, 8, 10.12345, 8, 10.12345);
  if (strcmp(str, "10.1235| 10.1235|010.1235|1e+01|   1e+01|10.1|    "
                  "10.1|000010.1| 10.1235|010.1235") != 0) {
    free(str);
    return -12;
  }
  free(str);
  str = str_format("%g|%8g|%08g|%.g|%8.g|%.3g|%8.3g|%08.3g|%*g|%0*g", -10.12345,
                   -10.12345, -10.12345, -10.12345, -10.12345, -10.12345,
                   -10.12345, -10.12345, 8, -10.12345, 8, -10.12345);
  if (strcmp(str, "-10.1235|-10.1235|-10.1235|-1e+01|  -1e+01|-10.1|   "
                  "-10.1|-00010.1|-10.1235|-10.1235") != 0) {
    free(str);
    return -13;
  }
  free(str);
  str = str_format("%f|%8f|%08f|%.f|%8.f|%.3f|%8.3f|%08.3f|%*f|%0*f", -10.12345,
                   -10.12345, -10.12345, -10.12345, -10.12345, -10.12345,
                   -10.12345, -10.12345, 8, -10.12345, 8, -10.12345);
  if (strcmp(str, "-10.123450|-10.123450|-10.123450|-10|     -10|-10.123| "
                  "-10.123|-010.123|-10.123450|-10.123450") != 0) {
    free(str);
    return -14;
  }
  free(str);
  // Test %e
  str = str_format("%e|%8e|%08e|%.e|%8.e|%.3e|%8.3e|%08.3e|%*e|%0*e", 10.12345,
                   10.12345, 10.12345, 10.12345, 10.12345, 10.12345, 10.12345,
                   10.12345, 8, 10.12345, 8, 10.12345);
  if (strcmp(str,
             "1.012345e+01|1.012345e+01|1.012345e+01|1e+01|   "
             "1e+01|1.012e+01|1.012e+01|1.012e+01|1.012345e+01|1.012345e+01") !=
      0) {
    free(str);
    return -15;
  }
  free(str);
  str = str_format("%e|%8e|%08e|%.e|%8.e|%.3e|%8.3e|%08.3e|%*e|%0*e", -10.12345,
                   -10.12345, -10.12345, -10.12345, -10.12345, -10.12345,
                   -10.12345, -10.12345, 8, -10.12345, 8, -10.12345);
  if (strcmp(str, "-1.012345e+01|-1.012345e+01|-1.012345e+01|-1e+01|  "
                  "-1e+01|-1.012e+01|-1.012e+01|-1.012e+01|-1.012345e+01|-1."
                  "012345e+01") != 0) {
    free(str);
    return -16;
  }
  free(str);
  str = str_format("%e|%8e|%08e|%.e|%8.e|%.3e|%8.3e|%08.3e|%*e|%0*e", 0.0, 0.0,
                   0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 16, 0.0, 16, 0.0);
  if (strcmp(str, "0.000000e+00|0.000000e+00|0.000000e+00|0e+00|   "
                  "0e+00|0.000e+00|0.000e+00|0.000e+00|    "
                  "0.000000e+00|00000.000000e+00") != 0) {
    free(str);
    return -17;
  }
  free(str);
  // Test %g
  str = str_format("%g|%8g|%08g|%.g|%8.g|%.3g|%8.3g|%08.3g|%*g|%0*g", 10.12345,
                   10.12345, 10.12345, 10.12345, 10.12345, 10.12345, 10.12345,
                   10.12345, 8, 10.12345, 8, 10.12345);
  if (strcmp(str, "10.1235| 10.1235|010.1235|1e+01|   1e+01|10.1|    "
                  "10.1|000010.1| 10.1235|010.1235") != 0) {
    free(str);
    return -18;
  }
  free(str);
  str = str_format("%g|%8g|%08g|%.g|%8.g|%.3g|%8.3g|%08.3g|%*g|%0*g", -10.12345,
                   -10.12345, -10.12345, -10.12345, -10.12345, -10.12345,
                   -10.12345, -10.12345, 8, -10.12345, 8, -10.12345);
  if (strcmp(str, "-10.1235|-10.1235|-10.1235|-1e+01|  -1e+01|-10.1|   "
                  "-10.1|-00010.1|-10.1235|-10.1235") != 0) {
    free(str);
    return -19;
  }
  free(str);
  str = str_format("%g|%8g|%08g|%.g|%8.g|%.3g|%8.3g|%08.3g|%*g|%0*g", 0.0, 0.0,
                   0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 16, 0.0, 16, 0.0);
  if (strcmp(
          str,
          "0|       0|00000000|0|       0|0|       0|00000000|               "
          "0|0000000000000000") != 0) {
    free(str);
    return -20;
  }
  free(str);
  // Test %g with trailing zeros
  str = str_format("%.14g", 1.0);
  if (strcmp(str, "1") != 0) {
    free(str);
    return -21;
  }
  free(str);
  // Test %g with big number
  str = str_format("%.14g", 10000000000.0);
  if (strcmp(str, "10000000000") != 0) {
    free(str);
    return -22;
  }
  free(str);
  // Test %g with a precision argument
  str = str_format("%.*g", 4, 10.234);
  if (strcmp(str, "10.23") != 0) {
    free(str);
    return -23;
  }
  free(str);
  // Test length modifiers
  str = str_format("%d %ld %lld %qd %u %lu %llu %qu %llu", 10, 100,
                   4294967296, 4294967296, 10, 100, 4294967296, 4294967296,
                   18446744073709551615ULL);
  if (strcmp(str,
             "10 100 4294967296 4294967296 10 100 4294967296 4294967296 "
             "18446744073709551615") !=
      0) {
    free(str);
    return -24;
  }
  free(str);
  // Test %.50s with a long string
  str = str_format("%.50s",
                   "ABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLMNOPQRSTUVWXYZ");
  if (strcmp(str, "ABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLMNOPQRSTUVWX") != 0) {
    free(str);
    return -25;
  }
  free(str);
  // Test precision for %x
  str = str_format("%.8x-%.8x-%.2x", 10, 9999999, 9999999);
  if (strcmp(str, "0000000a-0098967f-98967f") != 0) {
    free(str);
    return -26;
  }
  free(str);
  // Test unknown specifier skip
  str = str_format("%I");
  if (strcmp(str, "I") != 0) {
    free(str);
    return -27;
  }
  free(str);
  // Test %s with padding
  const char *s = "Hello";
  str = str_format("[%10s]", s);
  if (strcmp(str, "[     Hello]") != 0) {
    free(str);
    return -28;
  }
  free(str);
  str = str_format("[%-10s]", s);
  if (strcmp(str, "[Hello     ]") != 0) {
    free(str);
    return -29;
  }
  free(str);
  str = str_format("[%*s]", 10, s);
  if (strcmp(str, "[     Hello]") != 0) {
    free(str);
    return -30;
  }
  free(str);
  str = str_format("[%-*s]", 10, s);
  if (strcmp(str, "[Hello     ]") != 0) {
    free(str);
    return -31;
  }
  free(str);
  // Test %p with padding
  str = str_format("%90p", &str);
  if (strlen(str) != 90) {
    free(str);
    return -32;
  }
  free(str);
  // Test sign prepend
  str = str_format("%+08d", 31501);
  if (strcmp(str, "+0031501") != 0) {
    free(str);
    return -33;
  }
  free(str);
  str = str_format("%+08d", -31501);
  if (strcmp(str, "-0031501") != 0) {
    free(str);
    return -34;
  }
  free(str);
  // Test h length modifier (%hd, %hu, %hx, %ho)
  str = str_format("%hd", 42);
  if (strcmp(str, "42") != 0) {
    free(str);
    return -35;
  }
  free(str);
  str = str_format("%hd", -42);
  if (strcmp(str, "-42") != 0) {
    free(str);
    return -36;
  }
  free(str);
  // Truncation: 32768 wraps to -32768 as signed short
  str = str_format("%hd", 32768);
  if (strcmp(str, "-32768") != 0) {
    free(str);
    return -37;
  }
  free(str);
  // Truncation: 65535 is -1 as signed short
  str = str_format("%hd", 65535);
  if (strcmp(str, "-1") != 0) {
    free(str);
    return -38;
  }
  free(str);
  str = str_format("%hu", 65535);
  if (strcmp(str, "65535") != 0) {
    free(str);
    return -39;
  }
  free(str);
  // Truncation: 65536 wraps to 0 as unsigned short
  str = str_format("%hu", 65536);
  if (strcmp(str, "0") != 0) {
    free(str);
    return -40;
  }
  free(str);
  str = str_format("%hx", 0x1234);
  if (strcmp(str, "1234") != 0) {
    free(str);
    return -41;
  }
  free(str);
  // Truncation: upper bits dropped
  str = str_format("%hx", 0x12345);
  if (strcmp(str, "2345") != 0) {
    free(str);
    return -42;
  }
  free(str);
  // Test hh length modifier (%hhd, %hhu, %hhx, %hho)
  str = str_format("%hhd", 127);
  if (strcmp(str, "127") != 0) {
    free(str);
    return -43;
  }
  free(str);
  str = str_format("%hhd", -128);
  if (strcmp(str, "-128") != 0) {
    free(str);
    return -44;
  }
  free(str);
  // Truncation: 128 wraps to -128 as signed char
  str = str_format("%hhd", 128);
  if (strcmp(str, "-128") != 0) {
    free(str);
    return -45;
  }
  free(str);
  // Truncation: 255 is -1 as signed char
  str = str_format("%hhd", 255);
  if (strcmp(str, "-1") != 0) {
    free(str);
    return -46;
  }
  free(str);
  // Truncation: 256 wraps to 0
  str = str_format("%hhd", 256);
  if (strcmp(str, "0") != 0) {
    free(str);
    return -47;
  }
  free(str);
  str = str_format("%hhu", 255);
  if (strcmp(str, "255") != 0) {
    free(str);
    return -48;
  }
  free(str);
  // Truncation: 256 wraps to 0 as unsigned char
  str = str_format("%hhu", 256);
  if (strcmp(str, "0") != 0) {
    free(str);
    return -49;
  }
  free(str);
  // -1 as unsigned char is 255
  str = str_format("%hhu", -1);
  if (strcmp(str, "255") != 0) {
    free(str);
    return -50;
  }
  free(str);
  str = str_format("%hhx", 0xAB);
  if (strcmp(str, "ab") != 0) {
    free(str);
    return -51;
  }
  free(str);
  // Truncation: upper bits dropped
  str = str_format("%hhx", 0x1AB);
  if (strcmp(str, "ab") != 0) {
    free(str);
    return -52;
  }
  free(str);
  // Test %ls (wide string, C locale)
  str = str_format("%ls", L"hello");
  if (strcmp(str, "hello") != 0) {
    free(str);
    return -53;
  }
  free(str);
  // Test %ls with ASCII-only wide string
  str = str_format("%ls", L"foo bar");
  if (strcmp(str, "foo bar") != 0) {
    free(str);
    return -54;
  }
  free(str);
  // Test %ls with empty wide string
  str = str_format("%ls", L"");
  if (strcmp(str, "") != 0) {
    free(str);
    return -55;
  }
  free(str);
  // Test %ls NULL
  str = str_format("%ls", (wchar_t *)NULL);
  if (strcmp(str, "(null)") != 0) {
    free(str);
    return -56;
  }
  free(str);
  // Test %ls embedded in a larger format string
  str = str_format("pre-%ls-post", L"mid");
  if (strcmp(str, "pre-mid-post") != 0) {
    free(str);
    return -57;
  }
  free(str);

  return 0;
}

int test_sscanf() {
  int a, b;
  short c, d;
  float f;
  double lf;
  char str[256], str1[16];
  int matched = sscanf("1.23", "%d.%d", &a, &b);
  if (!(matched == 2 && a == 1 && b == 23))
    return -1;
  matched = sscanf("abc111.42", "abc%d.%d", &a, &b);
  if (!(matched == 2 && a == 111 && b == 42))
    return -2;
  matched = sscanf("abc", "%d.%d", &a, &b);
  if (matched != 0)
    return -3;
  matched = sscanf("abc,8", "%[^,],%d", str, &b);
  if (!(matched == 2 && strcmp(str, "abc") == 0 && b == 8))
    return -4;
  matched = sscanf("9,10", "%hi,%i", &c, &a);
  if (!(matched == 2 && c == 9 && a == 10))
    return -5;
  matched = sscanf("DUMMY", "%d", &a);
  if (matched != 0)
    return -6;
  matched = sscanf("+10 -10", "%d %d", &a, &b);
  if (!(matched == 2 && a == 10 && b == -10))
    return -7;
  matched = sscanf("+10 -10", "%hd %hd", &c, &d);
  if (!(matched == 2 && c == 10 && d == -10))
    return -9;
  matched = sscanf("3000\\t4", "%d %d", &a, &b);
  if (!(matched == 1 && a == 3000))
    return -10;
  matched = sscanf("0xFF0000", "%08x", &a);
  if (!(matched == 1 && a == 16711680))
    return -11;
  matched = sscanf("ABC\t1\t", "%s %f", str, &f);
  if (!(matched == 2 && strcmp(str, "ABC") == 0 && f == 1.0))
    return -12;
  matched = sscanf("ABC   1\t", "%s\t%f", str, &f);
  if (!(matched == 2 && strcmp(str, "ABC") == 0 && f == 1.0))
    return -13;
  matched = sscanf("MAX\t\t\t48.0\r\n", "%s %f", str, &f);
  if (!(matched == 2 && strcmp(str, "MAX") == 0 && f == 48.0))
    return -14;
  matched = sscanf("011", "%i", &a);
  if (!(matched == 1 && a == 9))
    return -15;
  matched = sscanf("09", "%i", &a);
  if (!(matched == 1 && a == 0))
    return -16;
  matched = sscanf("FF00", "%2x%2x", &a, &b);
  if (!(matched == 2 && a == 255 && b == 0))
    return -17;
  matched = sscanf("aa", "%10x", &a);
  if (!(matched == 1 && a == 170))
    return -18;
  matched = sscanf("3.14159265359", "%lf", &lf);
  if (!(matched == 1 && lf == 3.14159265359))
    return -19;
  matched = sscanf("hello123", "%[a-z]", str);
  if (!(matched == 1 && strcmp(str, "hello") == 0))
    return -20;
  matched = sscanf("abc123", "%[^0-9]", str);
  if (!(matched == 1 && strcmp(str, "abc") == 0))
    return -21;
  matched = sscanf("-123", "%[-0-9]", str);
  if (!(matched == 1 && strcmp(str, "-123") == 0))
    return -22;
  matched = sscanf("a-b", "%[a-z-]", str);
  if (!(matched == 1 && strcmp(str, "a-b") == 0))
    return -23;
  matched = sscanf("123", "%[^0-9]", str);
  if (matched != 0)
    return -24;
  matched = sscanf("Var_123 =", "%[A-Za-z0-9_]", str);
  if (!(matched == 1 && strcmp(str, "Var_123") == 0))
    return -25;
  matched = sscanf("NAME", "%s", str);
  if (!(matched == 1 && strcmp(str, "NAME") == 0))
    return -26;
  matched = sscanf("   NAME", "%s", str);
  if (!(matched == 1 && strcmp(str, "NAME") == 0))
    return -27;
  matched = sscanf("A B", "%s %s", str, str1);
  if (!(matched == 2 && strcmp(str, "A") == 0 && strcmp(str1, "B") == 0))
    return -28;
  matched = sscanf("numJoints 110\n", " numJoints %d", &a);
  if (!(matched == 1 && a == 110))
    return -29;
  float f1, f2, f3, f4, f5, f6;
  matched = sscanf(
      "	\"origin\"	-1 ( 0 0 0 ) ( -0.7071067095 0 0 )		// ",
      "%s %d ( %f %f %f ) ( %f %f %f )", str, &a, &f1, &f2, &f3, &f4, &f5, &f6);
  if (!(matched == 8 && strcmp(str, "\"origin\"") == 0 && a == -1 && f1 == 0 &&
        fabs(f4 + 0.7071067095) < 1e-10 && f6 == 0))
    return -30;
  // '%g' test cases
  matched = sscanf("123", "%g", &f);
  if (!(matched == 1 && f == 123.0f))
    return -31;
  matched = sscanf("1.23", "%g", &f);
  if (!(matched == 1 && fabs(f - 1.23f) < 1e-5f))
    return -32;
  matched = sscanf("1.23e-4", "%g", &f);
  if (!(matched == 1 && fabs(f - 1.23e-4f) < 1e-8f))
    return -33;
  matched = sscanf("1.23E4", "%g", &f);
  if (!(matched == 1 && fabs(f - 12300.0f) < 1e-5f))
    return -34;
  matched = sscanf("+1.23", "%g", &f);
  if (!(matched == 1 && fabs(f - 1.23f) < 1e-5f))
    return -35;
  matched = sscanf("-1.23", "%g", &f);
  if (!(matched == 1 && fabs(f - -1.23f) < 1e-5f))
    return -36;
  matched = sscanf(".5", "%g", &f);
  if (!(matched == 1 && fabs(f - 0.5f) < 1e-5f))
    return -37;
  matched = sscanf("-.5", "%g", &f);
  if (!(matched == 1 && fabs(f - -0.5f) < 1e-5f))
    return -38;
  matched = sscanf("1e5", "%g", &f);
  if (!(matched == 1 && fabs(f - 100000.0f) < 1e-5f))
    return -39;
  matched = sscanf("1.e5", "%g", &f);
  if (!(matched == 1 && fabs(f - 100000.0f) < 1e-5f))
    return -40;
  matched = sscanf("  1.23", "%g", &f);
  if (!(matched == 1 && fabs(f - 1.23f) < 1e-5f))
    return -41;
  matched = sscanf("+1.23e+4", "%g", &f);
  if (!(matched == 1 && fabs(f - 12300.0f) < 1e-5f))
    return -42;
  matched = sscanf("-1.23e-4", "%g", &f);
  if (!(matched == 1 && fabs(f - -0.000123f) < 1e-8f))
    return -43;
  matched = sscanf("123.", "%g", &f);
  if (!(matched == 1 && f == 123.0f))
    return -44;
  // max_width for %[ specifier
  matched = sscanf("hello", "%3[a-z]", str);
  if (!(matched == 1 && strcmp(str, "hel") == 0))
    return -45;
  matched = sscanf("abcXYZ", "%3[a-z]%3[A-Z]", str, str1);
  if (!(matched == 2 && strcmp(str, "abc") == 0 && strcmp(str1, "XYZ") == 0))
    return -46;
  matched = sscanf("abc,def", "%3[^,],%3[^,]", str, str1);
  if (!(matched == 2 && strcmp(str, "abc") == 0 && strcmp(str1, "def") == 0))
    return -47;
  matched = sscanf("abcdef", "%3[a-z]", str);
  if (!(matched == 1 && strcmp(str, "abc") == 0))
    return -48;
  matched = sscanf("ab", "%5[a-z]", str);
  if (!(matched == 1 && strcmp(str, "ab") == 0))
    return -49;
  // width of 1
  matched = sscanf("abc", "%1[a-z]", str);
  if (!(matched == 1 && strcmp(str, "a") == 0))
    return -50;
  // negated set stopped by width, not by excluded char
  matched = sscanf("abcde", "%3[^X]", str);
  if (!(matched == 1 && strcmp(str, "abc") == 0))
    return -51;
  // negated set stopped by excluded char before width is reached
  matched = sscanf("abXde", "%5[^X]", str);
  if (!(matched == 1 && strcmp(str, "ab") == 0))
    return -52;
  // input length exactly equals width
  matched = sscanf("abc", "%3[a-z]", str);
  if (!(matched == 1 && strcmp(str, "abc") == 0))
    return -53;
  // width limits %[ leaving remainder for next conversion
  matched = sscanf("abcdef", "%3[a-z]%s", str, str1);
  if (!(matched == 2 && strcmp(str, "abc") == 0 && strcmp(str1, "def") == 0))
    return -54;
  // first char not in set with width: no match
  matched = sscanf("123", "%3[a-z]", str);
  if (matched != 0)
    return -55;
  // %hu (unsigned short) edge cases
  unsigned short us, us2;
  matched = sscanf("0", "%hu", &us);
  if (!(matched == 1 && us == 0))
    return -56;
  matched = sscanf("65535", "%hu", &us);
  if (!(matched == 1 && us == 65535))
    return -57;
  // Truncation: 65536 wraps to 0 as unsigned short
  matched = sscanf("65536", "%hu", &us);
  if (!(matched == 1 && us == 0))
    return -58;
  // Truncation: 65537 wraps to 1 as unsigned short
  matched = sscanf("65537", "%hu", &us);
  if (!(matched == 1 && us == 1))
    return -59;
  matched = sscanf("100 200", "%hu %hu", &us, &us2);
  if (!(matched == 2 && us == 100 && us2 == 200))
    return -60;
  // width limits the conversion
  matched = sscanf("12345", "%3hu", &us);
  if (!(matched == 1 && us == 123))
    return -61;
  // %hhu (unsigned char) edge cases
  unsigned char uc, uc2;
  matched = sscanf("0", "%hhu", &uc);
  if (!(matched == 1 && uc == 0))
    return -62;
  matched = sscanf("255", "%hhu", &uc);
  if (!(matched == 1 && uc == 255))
    return -63;
  // Truncation: 256 wraps to 0 as unsigned char
  matched = sscanf("256", "%hhu", &uc);
  if (!(matched == 1 && uc == 0))
    return -64;
  // Truncation: 257 wraps to 1 as unsigned char
  matched = sscanf("257", "%hhu", &uc);
  if (!(matched == 1 && uc == 1))
    return -65;
  matched = sscanf("10 20", "%hhu %hhu", &uc, &uc2);
  if (!(matched == 2 && uc == 10 && uc2 == 20))
    return -66;
  // width limits the conversion
  matched = sscanf("12345", "%2hhu", &uc);
  if (!(matched == 1 && uc == 12))
    return -67;
  // Overflow above UINT_MAX: per C semantics, the input is parsed as
  // a wide unsigned and only the low bits are stored, so 0x100000000
  // gives 0 in both u16 and u8.
  matched = sscanf("4294967296", "%hu", &us);
  if (!(matched == 1 && us == 0))
    return -68;
  matched = sscanf("4294967296", "%hhu", &uc);
  if (!(matched == 1 && uc == 0))
    return -69;
  // %hx (unsigned short, hex) truncation
  matched = sscanf("ffff", "%hx", &us);
  if (!(matched == 1 && us == 0xFFFF))
    return -70;
  // Truncation: 0x10000 wraps to 0 as unsigned short
  matched = sscanf("10000", "%hx", &us);
  if (!(matched == 1 && us == 0))
    return -71;
  // Truncation: 0x10001 wraps to 1 as unsigned short
  matched = sscanf("10001", "%hx", &us);
  if (!(matched == 1 && us == 1))
    return -72;
  // %hhx (unsigned char, hex) truncation
  matched = sscanf("ff", "%hhx", &uc);
  if (!(matched == 1 && uc == 0xFF))
    return -73;
  // Truncation: 0x100 wraps to 0 as unsigned char
  matched = sscanf("100", "%hhx", &uc);
  if (!(matched == 1 && uc == 0))
    return -74;
  // Truncation: 0x101 wraps to 1 as unsigned char
  matched = sscanf("101", "%hhx", &uc);
  if (!(matched == 1 && uc == 1))
    return -75;
  // %hd (signed short) edge cases
  short ss, ss2;
  matched = sscanf("0", "%hd", &ss);
  if (!(matched == 1 && ss == 0))
    return -76;
  matched = sscanf("32767", "%hd", &ss);
  if (!(matched == 1 && ss == 32767))
    return -77;
  matched = sscanf("-32768", "%hd", &ss);
  if (!(matched == 1 && ss == -32768))
    return -78;
  // Truncation: 32768 wraps to -32768 as signed short
  matched = sscanf("32768", "%hd", &ss);
  if (!(matched == 1 && ss == -32768))
    return -79;
  // Truncation: -32769 wraps to 32767 as signed short
  matched = sscanf("-32769", "%hd", &ss);
  if (!(matched == 1 && ss == 32767))
    return -80;
  matched = sscanf("-100 200", "%hd %hd", &ss, &ss2);
  if (!(matched == 2 && ss == -100 && ss2 == 200))
    return -81;
  // width limits the conversion
  matched = sscanf("12345", "%3hd", &ss);
  if (!(matched == 1 && ss == 123))
    return -82;
  // width counts the sign character
  matched = sscanf("-12345", "%4hd", &ss);
  if (!(matched == 1 && ss == -123))
    return -83;
  // %hhd (signed char) edge cases
  signed char sc, sc2;
  matched = sscanf("0", "%hhd", &sc);
  if (!(matched == 1 && sc == 0))
    return -84;
  matched = sscanf("127", "%hhd", &sc);
  if (!(matched == 1 && sc == 127))
    return -85;
  matched = sscanf("-128", "%hhd", &sc);
  if (!(matched == 1 && sc == -128))
    return -86;
  // Truncation: 128 wraps to -128 as signed char
  matched = sscanf("128", "%hhd", &sc);
  if (!(matched == 1 && sc == -128))
    return -87;
  // Truncation: -129 wraps to 127 as signed char
  matched = sscanf("-129", "%hhd", &sc);
  if (!(matched == 1 && sc == 127))
    return -88;
  matched = sscanf("-10 20", "%hhd %hhd", &sc, &sc2);
  if (!(matched == 2 && sc == -10 && sc2 == 20))
    return -89;
  // width limits the conversion
  matched = sscanf("12345", "%2hhd", &sc);
  if (!(matched == 1 && sc == 12))
    return -90;
  // width counts the sign character
  matched = sscanf("-12345", "%3hhd", &sc);
  if (!(matched == 1 && sc == -12))
    return -91;
  return 0;
}

int test_swscanf() {
  int a, b;
  int matched = swscanf(L"1.23", L"%d.%d", &a, &b);
  if (!(matched == 2 && a == 1 && b == 23))
    return -1;
  matched = swscanf(L"str_01", L"str_%2d", &a);
  if (!(matched == 1 && a == 1))
    return -2;
  return 0;
}

int test_realloc() {
  void *ptr = realloc(NULL, 32);
  memmove(ptr, "abcd", 4);
  ptr = realloc(ptr, 64);
  int res = memcmp(ptr, "abcd", 4);
  free(ptr);
  return res == 0 ? 0 : -1;
}

int test_atof() {
  if (atof("1") != 1)
    return -1;
  if (atof("-1") != -1)
    return -2;
  if (atof("01") != 1)
    return -3;
  if (atof("-01") != -1)
    return -4;
  if (atof("10") != 10)
    return -5;
  if (atof("-10") != -10)
    return -6;
  if (atof("010") != 10)
    return -7;
  if (atof("-010") != -10)
    return -8;
  if (atof("1.0") != 1)
    return -9;
  if (atof("-1.0") != -1)
    return -10;
  if (atof("01.0") != 1)
    return -11;
  if (atof("-01.0") != -1)
    return -12;
  if (atof("10.0") != 10)
    return -13;
  if (atof("-10.0") != -10)
    return -14;
  if (atof("010.0") != 10)
    return -15;
  if (atof("-010.0") != -10)
    return -16;
  if (atof("1.5") != 1.5)
    return -17;
  if (atof("-1.5") != -1.5)
    return -18;
  if (atof("01.5") != 1.5)
    return -19;
  if (atof("-01.5") != -1.5)
    return -20;
  if (atof("10.5") != 10.5)
    return -21;
  if (atof("-10.5") != -10.5)
    return -22;
  if (atof("010.5") != 10.5)
    return -23;
  if (atof("-010.5") != -10.5)
    return -24;
  if (atof("  +123.456e7with text right after") != 1234560000)
    return -25;
  if (atof("Text before a number 123.456") != 0)
    return -26;
  return 0;
}

int test_strtof() {
  char *text = "1";
  char *endptr;
  if (strtof(text, &endptr) != 1.0 || endptr != text + 1)
    return -1;
  text = "-1";
  if (strtof(text, &endptr) != -1.0 || endptr != text + 2)
    return -2;
  text = "01";
  if (strtof(text, &endptr) != 1.0 || endptr != text + 2)
    return -3;
  text = "-01";
  if (strtof(text, &endptr) != -1.0 || endptr != text + 3)
    return -4;
  text = "10";
  if (strtof(text, &endptr) != 10.0 || endptr != text + 2)
    return -5;
  text = "-10";
  if (strtof(text, &endptr) != -10.0 || endptr != text + 3)
    return -6;
  text = "010";
  if (strtof(text, &endptr) != 10.0 || endptr != text + 3)
    return -7;
  text = "-010";
  if (strtof(text, &endptr) != -10.0 || endptr != text + 4)
    return -8;
  text = "1.0";
  if (strtof(text, &endptr) != 1.0 || endptr != text + 3)
    return -9;
  text = "-1.0";
  if (strtof(text, &endptr) != -1.0 || endptr != text + 4)
    return -10;
  text = "01.0";
  if (strtof(text, &endptr) != 1.0 || endptr != text + 4)
    return -11;
  text = "-01.0";
  if (strtof(text, &endptr) != -1.0 || endptr != text + 5)
    return -12;
  text = "10.0";
  if (strtof(text, &endptr) != 10.0 || endptr != text + 4)
    return -13;
  text = "-10.0";
  if (strtof(text, &endptr) != -10.0 || endptr != text + 5)
    return -14;
  text = "010.0";
  if (strtof(text, &endptr) != 10.0 || endptr != text + 5)
    return -15;
  text = "-010.0";
  if (strtof(text, &endptr) != -10.0 || endptr != text + 6)
    return -16;
  text = "1.5";
  if (strtof(text, &endptr) != 1.5 || endptr != text + 3)
    return -17;
  text = "-1.5";
  if (strtof(text, &endptr) != -1.5 || endptr != text + 4)
    return -18;
  text = "01.5";
  if (strtof(text, &endptr) != 1.5 || endptr != text + 4)
    return -19;
  text = "-01.5";
  if (strtof(text, &endptr) != -1.5 || endptr != text + 5)
    return -20;
  text = "10.5";
  if (strtof(text, &endptr) != 10.5 || endptr != text + 4)
    return -21;
  text = "-10.5";
  if (strtof(text, &endptr) != -10.5 || endptr != text + 5)
    return -22;
  text = "010.5";
  if (strtof(text, &endptr) != 10.5 || endptr != text + 5)
    return -23;
  text = "-010.5";
  if (strtof(text, &endptr) != -10.5 || endptr != text + 6)
    return -24;
  text = "  +123.456e7with text right after";
  if (strtof(text, &endptr) != 1234560000.0 || endptr != text + 12)
    return -25;
  text = "Text before a number 123.456";
  if (strtof(text, &endptr) != 0.0 || endptr != text + 0)
    return -26;
  text = "1.5";
  if (strtof(text, NULL) != 1.5)
    return -27;
  return 0;
}

int test_strtoul() {
  char *text = "0xcccccccc";
  char *endptr;
  if (strtoul(text, &endptr, 16) != 3435973836 || endptr != text + 10) {
    return -1;
  }
  text = "12345";
  if (strtoul(text, &endptr, 10) != 12345UL || endptr != text + 5) {
    return -2;
  }
  text = "123abc";
  if (strtoul(text, &endptr, 10) != 123UL || endptr != text + 3) {
    return -3;
  }
  text = "abc";
  if (strtoul(text, &endptr, 10) != 0UL || endptr != text) {
    return -4;
  }
  text = "-1";
  if (strtoul(text, &endptr, 10) != (unsigned long)-1 || endptr != text + 2) {
    return -5;
  }
  text = "Ff";
  if (strtoul(text, &endptr, 16) != 255UL || endptr != text + 2) {
    return -6;
  }
  text = "   +42abc";
  if (strtoul(text, &endptr, 10) != 42UL || endptr != text + 6) {
    return -7;
  }
#ifndef DEFINE_ME_WHEN_BUILDING_ON_MACOS
  // Test for overflow. "4294967296" is ULONG_MAX + 1 on a 32-bit system.
  text = "4294967296";
  if (strtoul(text, &endptr, 10) != 4294967295 || endptr != text + 10) {
    return -8;
  }
#endif
  text = "4294967295";
  if (strtoul(text, &endptr, 10) != 4294967295 || endptr != text + 10) {
    return -9;
  }
  text = "15";
  if (strtoul(text, &endptr, 0) != 15UL || endptr != text + 2) {
    return -10;
  }
  text = "017"; // octal: 1*8 + 7 = 15
  if (strtoul(text, &endptr, 0) != 15UL || endptr != text + 3) {
    return -11;
  }
  text = "0x0F";
  if (strtoul(text, &endptr, 0) != 15UL || endptr != text + 4) {
    return -12;
  }
  text = "";
  if (strtoul(text, &endptr, 10) != 0UL || endptr != text) {
    return -13;
  }
  text = "   ";
  if (strtoul(text, &endptr, 10) != 0UL || endptr != text) {
    return -14;
  }
  text = "1101"; // binary: 8 + 4 + 1 = 13
  if (strtoul(text, &endptr, 2) != 13UL || endptr != text + 4) {
    return -15;
  }
  text = "zZ"; // base 36: 35*36 + 35 = 1295
  if (strtoul(text, &endptr, 36) != 1295UL || endptr != text + 2) {
    return -16;
  }
  text = "77"; // octal: 7*8 + 7 = 63
  if (strtoul(text, &endptr, 8) != 63UL || endptr != text + 2) {
    return -17;
  }
  return 0;
}

#ifdef DEFINE_ME_WHEN_BUILDING_ON_MACOS
#define MAX_LONG 9223372036854775807
#else
#define MAX_LONG 2147483647
#endif

int test_strtol() {
  const char *p = "10 200000000000000000000000000000  30   -40    junk";
  long res[] = {10, MAX_LONG, 30, -40, 0};
  int count = sizeof(res) / sizeof(long);
  for (int i = 0; i < count; i++) {
    char *endp = NULL;
    long l = strtol(p, &endp, 10);
    if (p == endp)
      break;
    p = endp;
    if (res[i] != l) {
      return -(i + 1);
    }
  }
  p = "-";
  long l = strtol(p, NULL, 0);
  if (l != 0) {
    return -count;
  }
  p = "+";
  l = strtol(p, NULL, 0);
  if (l != 0) {
    return -(count + 1);
  }
  p = "+-+";
  l = strtol(p, NULL, 0);
  if (l != 0) {
    return -(count + 2);
  }
  p = "0x123 +0x123 -0x123";
  long res2[] = {291, 291, -291};
  int count2 = sizeof(res2) / sizeof(long);
  for (int i = 0; i < count2; i++) {
    char *endp = NULL;
    l = strtol(p, &endp, 16);
    if (p == endp)
      break;
    p = endp;
    if (res2[i] != l) {
      return -(count + 2 + i + 1);
    }
  }
  return 0;
}

int test_getcwd_chdir() {
  char buf[256];
  char *buf2 = getcwd(buf, sizeof buf);
  if (!buf2 || buf2 != buf || strcmp("/", buf))
    return -1;

  if (!chdir("does_not_exist") || !chdir("/does/not/exist"))
    return -1;

  if (chdir("/var/"))
    return -1;

  if (chdir("mobile/Applications"))
    return -1;

  char *buf3 = getcwd(NULL, 0);
  if (!buf3 || strcmp("/var/mobile/Applications", buf3))
    return -1;
  free(buf3);

  char *buf5 = getcwd(buf, 4); // too small
  if (buf5)
    return -1;

  if (chdir(".."))
    return -1;

  char *buf6 = getcwd(buf, sizeof buf);
  if (!buf6 || buf6 != buf || strcmp("/var/mobile", buf6))
    return -1;

  FILE *fake_file = fopen("TestApp", "r"); // doesn't exist in this directory
  if (fake_file) {
    fclose(fake_file);
    return -1;
  }

  if (chdir("Applications/00000000-0000-0000-0000-000000000000/TestApp.app"))
    return -1;

  if (!chdir("TestApp")) // isn't a directory
    return -1;

  FILE *real_file = fopen("TestApp", "r");
  if (!real_file)
    return -1;
  fclose(real_file);

  if (chdir("/"))
    return -1;

  return 0;
}

sem_t *semaphore;
int shared_int = 0;

void sem_thread_func() {
  while (1) {
    if (sem_trywait(semaphore) == -1) {
      return;
    }
    shared_int = -1;
    sem_post(semaphore);
    usleep(100);
  }
}

int test_sem() {
  semaphore = sem_open("sem_test", O_CREAT, 0644, 1);
  if (semaphore == SEM_FAILED) {
    printf("Error opening semaphore\n");
    return -1;
  }

  pthread_t *my_thread = (pthread_t *)malloc(sizeof(pthread_t));
  pthread_create(my_thread, NULL, (void *)sem_thread_func, NULL);
  usleep(200);

  sem_wait(semaphore);

  shared_int = 1;
  usleep(200);

  sem_close(semaphore);
  sem_unlink("sem_test");
  if (shared_int != 1) {
    return -1;
  }

  // Check that reopen is fine
  semaphore = sem_open("sem_test", O_CREAT, 0644, 1);
  if (semaphore == SEM_FAILED) {
    printf("Error opening semaphore\n");
    return -1;
  }

  // Sem @ 0
  if (sem_trywait(semaphore) == -1) {
    return -1;
  }

  // Sem still @ 0, should not lock
  if (sem_trywait(semaphore) == 0) {
    return -1;
  }

  // Sem @ 1, should be able to relock
  sem_post(semaphore);
  if (sem_trywait(semaphore) == -1) {
    return -1;
  }

  sem_close(semaphore);
  sem_unlink("sem_test");
  return 0;
}

// https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/man/semaphore_destroy.html
// Both arguments are ports: destroying the task port instead of the semaphore
// port used to leave FMOD's semaphore alive and free an invalid guest address.
extern mach_port_t mach_task_self_;
extern kern_return_t semaphore_create(mach_port_t task, mach_port_t *semaphore,
                                     int policy, int value);
extern kern_return_t semaphore_destroy(mach_port_t task, mach_port_t semaphore);
extern kern_return_t semaphore_signal(mach_port_t semaphore);
extern kern_return_t semaphore_wait(mach_port_t semaphore);

int test_mach_semaphore_destroy() {
  mach_port_t first, second;
  if (semaphore_create(mach_task_self_, &first, 0, 0) != KERN_SUCCESS ||
      semaphore_create(mach_task_self_, &second, 0, 1) != KERN_SUCCESS)
    return 1;
  if (semaphore_destroy(0, first) != KERN_INVALID_ARGUMENT ||
      semaphore_destroy(mach_task_self_, 0) != KERN_INVALID_ARGUMENT)
    return 2;
  if (semaphore_signal(first) != KERN_SUCCESS ||
      semaphore_wait(first) != KERN_SUCCESS)
    return 3;
  if (semaphore_destroy(mach_task_self_, first) != KERN_SUCCESS)
    return 4;
  // Cleanup of the first semaphore must leave the second usable.
  if (semaphore_wait(second) != KERN_SUCCESS ||
      semaphore_destroy(mach_task_self_, second) != KERN_SUCCESS)
    return 5;
  return 0;
}

// XNU registers the wait and signals its peer before sleeping. A timeout
// must not leave a waiter that can consume a later signal.
// https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/kern/sync_sema.c
struct semaphore_timeout { unsigned int sec, nsec; };
extern kern_return_t semaphore_timedwait(mach_port_t, struct semaphore_timeout);
extern kern_return_t semaphore_timedwait_signal(mach_port_t, mach_port_t,
                                                struct semaphore_timeout);
extern kern_return_t semaphore_signal_thread(mach_port_t, mach_port_t);

static void *semaphore_peer(void *arg) {
  mach_port_t *ports = arg;
  kern_return_t result =
      semaphore_timedwait(ports[1], (struct semaphore_timeout){2, 0});
  if (result == KERN_SUCCESS)
    result = semaphore_signal(ports[0]);
  return (void *)(intptr_t)result;
}

int test_mach_semaphore_handoff() {
  mach_port_t ports[2];
  for (int i = 0; i < 2; i++)
    if (semaphore_create(mach_task_self_, &ports[i], 0, 0) != KERN_SUCCESS)
      return 1;
  struct semaphore_timeout poll = {0, 0};
  if (semaphore_signal_thread(ports[0], 0) != KERN_NOT_WAITING ||
      semaphore_timedwait(ports[0], poll) != KERN_OPERATION_TIMED_OUT)
    return 2;
  // Even a zero-time wait signals its peer.
  if (semaphore_timedwait_signal(ports[0], ports[1], poll) != KERN_OPERATION_TIMED_OUT ||
      semaphore_timedwait(ports[1], poll) != KERN_SUCCESS)
    return 3;
  pthread_t peer;
  if (pthread_create(&peer, NULL, semaphore_peer, ports))
    return 4;
  kern_return_t result = semaphore_timedwait_signal(
      ports[0], ports[1], (struct semaphore_timeout){2, 0});
  void *peer_result;
  if (pthread_join(peer, &peer_result) || result != KERN_SUCCESS || peer_result)
    return 5;
  if (semaphore_timedwait(ports[0], (struct semaphore_timeout){0, 1000000}) != KERN_OPERATION_TIMED_OUT ||
      semaphore_signal(ports[0]) != KERN_SUCCESS ||
      semaphore_timedwait(ports[0], poll) != KERN_SUCCESS ||
      semaphore_timedwait(ports[0], poll) != KERN_OPERATION_TIMED_OUT)
    return 6;
  return semaphore_destroy(mach_task_self_, ports[0]) != KERN_SUCCESS ||
         semaphore_destroy(mach_task_self_, ports[1]) != KERN_SUCCESS;
}

sem_t *mt_semaphore;

void mtsem_thread() {
  sem_wait(mt_semaphore);
  sem_post(mt_semaphore);
}

int test_mtsem() {
  mt_semaphore = sem_open("mtsem_test", O_CREAT, 0644, 0);
  if (mt_semaphore == SEM_FAILED) {
    printf("Error opening semaphore\n");
    return -1;
  }

  pthread_t *my_thread = (pthread_t *)malloc(sizeof(pthread_t));
  pthread_create(my_thread, NULL, (void *)mtsem_thread, NULL);

  pthread_t *my_thread2 = (pthread_t *)malloc(sizeof(pthread_t));
  pthread_create(my_thread2, NULL, (void *)mtsem_thread, NULL);

  usleep(1);
  usleep(1);

  sem_post(mt_semaphore);
  pthread_join(*my_thread, NULL);
  pthread_join(*my_thread2, NULL);
  return 0;
}

sem_t *thread_suspend_semaphore;
sem_t *thread_suspend_ready;
int thread_suspend_flag = 0;

void *thread_suspend_thread_func(void *arg) {
  sem_post(thread_suspend_ready);
  sem_wait(thread_suspend_semaphore);
  thread_suspend_flag = 1;
  return NULL;
}

int test_thread_suspend_resume() {
  thread_suspend_flag = 0;

  thread_suspend_semaphore = sem_open("thread_suspend_test", O_CREAT, 0644, 0);
  if (thread_suspend_semaphore == SEM_FAILED) {
    printf("Error opening semaphore\n");
    return -1;
  }
  thread_suspend_ready = sem_open("thread_suspend_ready", O_CREAT, 0644, 0);
  if (thread_suspend_ready == SEM_FAILED) {
    sem_close(thread_suspend_semaphore);
    sem_unlink("thread_suspend_test");
    printf("Error opening ready semaphore\n");
    return -2;
  }

  pthread_t thr;
  if (pthread_create(&thr, NULL, thread_suspend_thread_func, NULL) != 0)
    return -3;

  // Wait until the worker has reached sem_wait().
  sem_wait(thread_suspend_ready);

  mach_port_t thr_port = pthread_mach_thread_np(thr);
  if (thread_suspend(thr_port) != KERN_SUCCESS)
    return -4;

  // Check that run_state reports TH_STATE_WAITING while suspended.
  thread_basic_info_data_t thr_info;
  mach_msg_type_number_t info_count = THREAD_BASIC_INFO_COUNT;
  if (thread_info(thr_port, THREAD_BASIC_INFO, (thread_info_t)&thr_info,
                  &info_count) != KERN_SUCCESS)
    return -5;
  if (thr_info.run_state != TH_STATE_WAITING)
    return -6;

  // Collectors find the stacks to scan like this. A buffer with room for a
  // 64-bit state gets a header: ARM_THREAD_STATE32 and its count.
  // https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/arm64/status.c
  natural_t legacy[17], unified[70], plain[70];
  natural_t legacy_count = 17, unified_count = 70, plain_count = 70;
  if (thread_get_state(thr_port, 1, legacy, &legacy_count) != KERN_SUCCESS ||
      thread_get_state(thr_port, 1, unified, &unified_count) != KERN_SUCCESS ||
      thread_get_state(thr_port, 9, plain, &plain_count) != KERN_SUCCESS)
    return -10;
  if (legacy_count != 17 || unified_count != 70 || plain_count != 17 ||
      unified[0] != 9 || unified[1] != 17 ||
      memcmp(unified + 2, legacy, sizeof(legacy)) != 0 ||
      memcmp(plain, legacy, sizeof(legacy)) != 0)
    return -11;
  natural_t stack_end = (natural_t)pthread_get_stackaddr_np(thr);
  if (legacy[13] >= stack_end || stack_end - legacy[13] > 0x100000)
    return -12;
  legacy_count = 16;
  if (thread_get_state(thr_port, 1, legacy, &legacy_count) == KERN_SUCCESS)
    return -13;

  // Post the semaphore while the thread is suspended - it should not wake up.
  sem_post(thread_suspend_semaphore);
  sched_yield();

  if (thread_suspend_flag != 0)
    return -7;

  if (thread_resume(thr_port) != KERN_SUCCESS)
    return -8;

  pthread_join(thr, NULL);

  if (thread_suspend_flag != 1)
    return -9;

  sem_close(thread_suspend_semaphore);
  sem_unlink("thread_suspend_test");
  sem_close(thread_suspend_ready);
  sem_unlink("thread_suspend_ready");
  return 0;
}

int done = 0, done2 = 0;
pthread_mutex_t m;
pthread_cond_t c, c2;

void thr_exit() {
  pthread_mutex_lock(&m);
  done = 1;
  pthread_cond_signal(&c);
  pthread_mutex_unlock(&m);
}

void *child(void *arg) {
  thr_exit();
  return NULL;
}

void *child2(void *arg) {
  pthread_mutex_lock(&m);
  while (done2 == 0) {
    pthread_cond_wait(&c2, &m);
  }
  pthread_mutex_unlock(&m);
  return NULL;
}

void thr_join() {
  pthread_mutex_lock(&m);
  while (done == 0) {
    pthread_cond_wait(&c, &m);
  }
  pthread_mutex_unlock(&m);
}

int test_cond_var() {
  pthread_t p;

  pthread_mutex_init(&m, NULL);
  pthread_cond_init(&c, NULL);

  pthread_create(&p, NULL, child, NULL);
  thr_join();

  if (done != 1)
    return -1;

  // Should wake up all threads
  int result;
  pthread_t p1, p2, p3;
  result = pthread_cond_init(&c2, NULL);
  if (result != 0)
    return -2;
  pthread_create(&p1, NULL, child2, NULL);
  pthread_create(&p2, NULL, child2, NULL);
  pthread_create(&p3, NULL, child2, NULL);
  usleep(100);
  result = pthread_mutex_lock(&m);
  if (result != 0)
    return -3;
  done2 = 1;
  result = pthread_cond_broadcast(&c2);
  if (result != 0)
    return -4;
  result = pthread_mutex_unlock(&m);
  if (result != 0)
    return -5;
  pthread_join(p1, NULL);
  pthread_join(p2, NULL);
  pthread_join(p3, NULL);

  return 0;
}

pthread_mutex_t m_static = PTHREAD_MUTEX_INITIALIZER;
pthread_cond_t c_static = PTHREAD_COND_INITIALIZER,
               c2_static = PTHREAD_COND_INITIALIZER;

void thr_exit_static() {
  pthread_mutex_lock(&m_static);
  done = 1;
  pthread_cond_signal(&c_static);
  pthread_mutex_unlock(&m_static);
}

void *child_static(void *arg) {
  thr_exit_static();
  return NULL;
}

void *child2_static(void *arg) {
  pthread_mutex_lock(&m_static);
  while (done2 == 0) {
    pthread_cond_wait(&c2_static, &m_static);
  }
  pthread_mutex_unlock(&m_static);
  return NULL;
}

void thr_join_static() {
  pthread_mutex_lock(&m_static);
  while (done == 0) {
    pthread_cond_wait(&c_static, &m_static);
  }
  pthread_mutex_unlock(&m_static);
}

int test_cond_var_static() {
  pthread_t p;
  done = 0;
  done2 = 0;

  // We test that statically allocated cond vars and mutexes work
  // by using them without calling pthread_mutex_init and pthread_cond_init

  pthread_create(&p, NULL, child_static, NULL);
  thr_join_static();

  if (done != 1)
    return -1;

  // Should wake up all threads
  int result;
  pthread_t p1, p2, p3;
  pthread_create(&p1, NULL, child2_static, NULL);
  pthread_create(&p2, NULL, child2_static, NULL);
  pthread_create(&p3, NULL, child2_static, NULL);
  usleep(100);
  result = pthread_mutex_lock(&m_static);
  if (result != 0)
    return -2;
  done2 = 1;
  result = pthread_cond_broadcast(&c2_static);
  if (result != 0)
    return -3;
  result = pthread_mutex_unlock(&m_static);
  if (result != 0)
    return -4;
  pthread_join(p1, NULL);
  pthread_join(p2, NULL);
  pthread_join(p3, NULL);

  return 0;
}

// === pthread_cond_timedwait tests ===

struct timedwait_signaler_args {
  pthread_mutex_t *mu;
  pthread_cond_t *cv;
};

void *timedwait_signaler(void *arg) {
  struct timedwait_signaler_args *a = arg;
  usleep(20000); // 20ms - well before the 500ms deadline
  pthread_mutex_lock(a->mu);
  pthread_cond_signal(a->cv);
  pthread_mutex_unlock(a->mu);
  return NULL;
}

struct cond_destroy_args {
  pthread_mutex_t mu;
  pthread_cond_t cv;
  int waiting;
  int done;
  int result;
};

void *cond_destroy_waiter(void *arg) {
  struct cond_destroy_args *a = arg;
  pthread_mutex_lock(&a->mu);
  a->waiting = 1;
  while (!a->done && !a->result)
    a->result = pthread_cond_wait(&a->cv, &a->mu);
  pthread_mutex_unlock(&a->mu);
  return NULL;
}

// A condition variable with waiting threads can't be destroyed or be used with
// another mutex.
// https://github.com/apple-oss-distributions/libpthread/blob/libpthread-301.50.1/src/pthread_cond.c
int test_cond_destroy_with_waiter() {
  struct cond_destroy_args a;
  memset(&a, 0, sizeof(a));
  pthread_mutex_t other;
  if (pthread_mutex_init(&a.mu, NULL) || pthread_mutex_init(&other, NULL) ||
      pthread_cond_init(&a.cv, NULL))
    return -1;
  pthread_t p;
  if (pthread_create(&p, NULL, cond_destroy_waiter, &a) != 0)
    return -2;
  int waiting = 0;
  while (!waiting) {
    usleep(1000);
    pthread_mutex_lock(&a.mu);
    waiting = a.waiting;
    pthread_mutex_unlock(&a.mu);
  }

  int result = 0;
  if (pthread_cond_destroy(&a.cv) != EBUSY)
    result = -3;
  pthread_mutex_lock(&other);
  if (pthread_cond_wait(&a.cv, &other) != EINVAL)
    result = -4;
  pthread_mutex_unlock(&other);

  pthread_mutex_lock(&a.mu);
  a.done = 1;
  pthread_cond_signal(&a.cv);
  pthread_mutex_unlock(&a.mu);
  // The thread may not have woken up yet.
  if (pthread_cond_destroy(&a.cv) != 0 && !result)
    result = -5;
  pthread_join(p, NULL);
  if (a.result != 0 && !result)
    result = -6;
  pthread_mutex_destroy(&a.mu);
  pthread_mutex_destroy(&other);
  return result;
}

// Test : signal arrives before deadline - should return 0, not ETIMEDOUT
int test_cond_timedwait_signaled_before_timeout() {
  pthread_mutex_t mu;
  pthread_cond_t cv;
  if (pthread_mutex_init(&mu, NULL) != 0)
    return -1;
  if (pthread_cond_init(&cv, NULL) != 0)
    return -2;

  struct timedwait_signaler_args args = {&mu, &cv};
  pthread_t p;
  if (pthread_create(&p, NULL, timedwait_signaler, &args) != 0)
    return -3;

  struct timeval tv;
  gettimeofday(&tv, NULL);
  // Generous 500ms deadline
  struct timespec ts = {.tv_sec = tv.tv_sec,
                        .tv_nsec = tv.tv_usec * 1000 + 500000000};
  if (ts.tv_nsec >= 1000000000) {
    ts.tv_sec += 1;
    ts.tv_nsec -= 1000000000;
  }

  pthread_mutex_lock(&mu);
  int result = pthread_cond_timedwait(&cv, &mu, &ts);
  pthread_mutex_unlock(&mu);

  pthread_join(p, NULL);
  pthread_cond_destroy(&cv);
  pthread_mutex_destroy(&mu);

  if (result != 0)
    return -4;
  return 0;
}

// Test : deadline already in the past - should return ETIMEDOUT immediately
int test_cond_timedwait_past_deadline() {
  pthread_mutex_t mu;
  pthread_cond_t cv;
  if (pthread_mutex_init(&mu, NULL) != 0)
    return -1;
  if (pthread_cond_init(&cv, NULL) != 0)
    return -2;

  // Use a timestamp far in the past
  struct timespec ts = {.tv_sec = 1, .tv_nsec = 0};

  pthread_mutex_lock(&mu);
  int result = pthread_cond_timedwait(&cv, &mu, &ts);
  pthread_mutex_unlock(&mu);

  pthread_cond_destroy(&cv);
  pthread_mutex_destroy(&mu);

  if (result != ETIMEDOUT)
    return -3;
  return 0;
}

struct timedwait_broadcast_args {
  pthread_mutex_t *mu;
  pthread_cond_t *cv;
  int ready;
};

void *timedwait_broadcast_waiter(void *arg) {
  struct timedwait_broadcast_args *a = arg;
  struct timeval tv;
  gettimeofday(&tv, NULL);
  struct timespec ts = {.tv_sec = tv.tv_sec,
                        .tv_nsec = tv.tv_usec * 1000 + 500000000};
  if (ts.tv_nsec >= 1000000000) {
    ts.tv_sec += 1;
    ts.tv_nsec -= 1000000000;
  }
  pthread_mutex_lock(a->mu);
  while (a->ready == 0)
    pthread_cond_timedwait(a->cv, a->mu, &ts);
  pthread_mutex_unlock(a->mu);
  return NULL;
}

// Test: broadcast wakes all timedwait threads
int test_cond_timedwait_broadcast() {
  pthread_mutex_t mu;
  pthread_cond_t cv;
  if (pthread_mutex_init(&mu, NULL) != 0)
    return -1;
  if (pthread_cond_init(&cv, NULL) != 0)
    return -2;

  struct timedwait_broadcast_args args = {&mu, &cv, 0};
  pthread_t p1, p2, p3;
  if (pthread_create(&p1, NULL, timedwait_broadcast_waiter, &args) != 0)
    return -3;
  if (pthread_create(&p2, NULL, timedwait_broadcast_waiter, &args) != 0)
    return -4;
  if (pthread_create(&p3, NULL, timedwait_broadcast_waiter, &args) != 0)
    return -5;

  usleep(50000); // let all three threads reach their waits
  pthread_mutex_lock(&mu);
  args.ready = 1;
  int result = pthread_cond_broadcast(&cv);
  pthread_mutex_unlock(&mu);

  if (result != 0)
    return -6;

  pthread_join(p1, NULL);
  pthread_join(p2, NULL);
  pthread_join(p3, NULL);

  pthread_cond_destroy(&cv);
  pthread_mutex_destroy(&mu);
  return 0;
}

// Test: timed-out state on a cond must not persist across calls. After one
// thread times out, a later signaled timedwait on the same cond must
// return 0, not ETIMEDOUT.
int test_cond_timedwait_flag_not_sticky() {
  pthread_mutex_t mu;
  pthread_cond_t cv;
  if (pthread_mutex_init(&mu, NULL) != 0)
    return -1;
  if (pthread_cond_init(&cv, NULL) != 0)
    return -2;

  // First call: force an immediate timeout.
  struct timespec past = {.tv_sec = 1, .tv_nsec = 0};
  pthread_mutex_lock(&mu);
  int first = pthread_cond_timedwait(&cv, &mu, &past);
  pthread_mutex_unlock(&mu);
  if (first != ETIMEDOUT)
    return -3;

  // Second call on the same cond: should be signaled and return 0.
  struct timedwait_signaler_args args = {&mu, &cv};
  pthread_t p;
  if (pthread_create(&p, NULL, timedwait_signaler, &args) != 0)
    return -4;

  struct timeval tv;
  gettimeofday(&tv, NULL);
  struct timespec ts = {.tv_sec = tv.tv_sec,
                        .tv_nsec = tv.tv_usec * 1000 + 500000000};
  if (ts.tv_nsec >= 1000000000) {
    ts.tv_sec += 1;
    ts.tv_nsec -= 1000000000;
  }

  pthread_mutex_lock(&mu);
  int second = pthread_cond_timedwait(&cv, &mu, &ts);
  pthread_mutex_unlock(&mu);

  pthread_join(p, NULL);
  pthread_cond_destroy(&cv);
  pthread_mutex_destroy(&mu);

  if (second != 0)
    return -5;
  return 0;
}

struct timedwait_sibling_args {
  pthread_mutex_t *mu;
  pthread_cond_t *cv;
  long sec_offset;
  long ns_offset; // must be < 1000000000
  int result;
};

void *timedwait_sibling_sleeper(void *arg) {
  (void)arg;
  usleep(200000);
  return NULL;
}

void *timedwait_sibling_waiter(void *arg) {
  struct timedwait_sibling_args *a = arg;
  struct timeval tv;
  gettimeofday(&tv, NULL);
  struct timespec ts = {.tv_sec = tv.tv_sec + a->sec_offset,
                        .tv_nsec = tv.tv_usec * 1000 + a->ns_offset};
  if (ts.tv_nsec >= 1000000000) {
    ts.tv_sec += 1;
    ts.tv_nsec -= 1000000000;
  }
  pthread_mutex_lock(a->mu);
  a->result = pthread_cond_timedwait(a->cv, a->mu, &ts);
  pthread_mutex_unlock(a->mu);
  return NULL;
}

// Test: when one waiter times out, other waiters on the same cond must
// still be reachable by a later signal - i.e. a timeout on one thread
// must not drop sibling waiters from the queue.
int test_cond_timedwait_sibling_not_dropped() {
  pthread_mutex_t mu;
  pthread_cond_t cv;
  if (pthread_mutex_init(&mu, NULL) != 0)
    return -1;
  if (pthread_cond_init(&cv, NULL) != 0)
    return -2;

  struct timedwait_sibling_args long_args = {&mu, &cv, 3, 0, -999};
  struct timedwait_sibling_args short_args = {&mu, &cv, 0, 100000000, -999};
  pthread_t p_long, p_short, p_sleeper;
  if (pthread_create(&p_long, NULL, timedwait_sibling_waiter, &long_args) != 0)
    return -3;
  usleep(20000); // let the long-deadline waiter enter the wait first
  if (pthread_create(&p_short, NULL, timedwait_sibling_waiter, &short_args) !=
      0)
    return -4;
  // A thread unrelated to the cond var - keeps the scheduler ticking while
  // the waiters are blocked on Condition, and verifies that sibling fallout
  // from the timeout doesn't leak to unrelated threads.
  if (pthread_create(&p_sleeper, NULL, timedwait_sibling_sleeper, NULL) != 0)
    return -8;

  // Join the short waiter first. This forces the scheduler to actually
  // process short's timeout before we signal, so the bug path (which
  // clears the entire waiting queue on timeout) has a chance to fire.
  pthread_join(p_short, NULL);
  if (short_args.result != ETIMEDOUT)
    return -5;

  // Now signal. The long waiter must still be reachable.
  pthread_mutex_lock(&mu);
  int res = pthread_cond_signal(&cv);
  pthread_mutex_unlock(&mu);
  if (res != 0)
    return -6;

  pthread_join(p_long, NULL);
  pthread_join(p_sleeper, NULL);
  pthread_cond_destroy(&cv);
  pthread_mutex_destroy(&mu);

  if (long_args.result != 0)
    return -7;
  return 0;
}

static double seconds_now(void) {
  struct timeval tv;
  gettimeofday(&tv, NULL);
  return tv.tv_sec + tv.tv_usec / 1000000.0;
}

// A relative timeout shorter than a second must actually wait. The start is
// moved around within a second, because rounding the deadline to whole seconds
// only sometimes makes it expire at once.
// https://github.com/apple-oss-distributions/libpthread/blob/libpthread-301.50.1/src/pthread_cond.c
int test_cond_timedwait_relative_keeps_subsecond_timeout() {
  pthread_mutex_t mu = PTHREAD_MUTEX_INITIALIZER;
  pthread_cond_t cv = PTHREAD_COND_INITIALIZER;
  struct timespec timeout = {.tv_sec = 0, .tv_nsec = 40000000};

  for (int i = 0; i < 4; i++) {
    pthread_mutex_lock(&mu);
    double start = seconds_now();
    int result = pthread_cond_timedwait_relative_np(&cv, &mu, &timeout);
    double elapsed = seconds_now() - start;
    pthread_mutex_unlock(&mu);
    if (result != ETIMEDOUT)
      return -1;
    if (elapsed < 0.039)
      return -2;
    if (elapsed > 0.5)
      return -3;
    usleep(210000);
  }

  // Invalid timeout: nothing is waited for.
  struct timespec invalid = {.tv_sec = 0, .tv_nsec = 1000000000};
  pthread_mutex_lock(&mu);
  int result = pthread_cond_timedwait_relative_np(&cv, &mu, &invalid);
  pthread_mutex_unlock(&mu);
  if (result != EINVAL)
    return -4;

  // A signal ends the wait early.
  struct timedwait_signaler_args args = {&mu, &cv};
  pthread_t p;
  struct timespec long_timeout = {.tv_sec = 5, .tv_nsec = 0};
  pthread_mutex_lock(&mu);
  if (pthread_create(&p, NULL, timedwait_signaler, &args) != 0)
    return -5;
  result = pthread_cond_timedwait_relative_np(&cv, &mu, &long_timeout);
  pthread_mutex_unlock(&mu);
  pthread_join(p, NULL);
  pthread_cond_destroy(&cv);
  pthread_mutex_destroy(&mu);
  return result == 0 ? 0 : -6;
}

// === end pthread_cond_timedwait tests ===

pthread_mutex_t normal_mutex;
int normal_unlock_res = -1;

void *normal_unlocker(void *arg) {
  normal_unlock_res = pthread_mutex_unlock(&normal_mutex);
  return NULL;
}

// Apple's original pthread implementation checks the signature before lazily
// registering a static mutex and preserves a busy mutex on failed destruction.
int test_pthread_mutex_errors(void) {
  pthread_mutex_t m = {0};
  if (pthread_mutex_unlock(&m) != EINVAL || pthread_mutex_trylock(&m) != EINVAL)
    return -1;
  pthread_mutexattr_t attr;
  if (pthread_mutexattr_init(&attr) || pthread_mutexattr_settype(&attr, PTHREAD_MUTEX_ERRORCHECK) ||
      pthread_mutex_init(&m, &attr) || pthread_mutexattr_destroy(&attr))
    return -2;
  if (pthread_mutex_unlock(&m) != EPERM || pthread_mutex_lock(&m) ||
      pthread_mutex_lock(&m) != EDEADLK || pthread_mutex_destroy(&m) != EBUSY)
    return -3;
  if (pthread_mutex_unlock(&m) || pthread_mutex_destroy(&m))
    return -4;
  pthread_mutex_t normal = PTHREAD_MUTEX_INITIALIZER;
  if (pthread_mutex_unlock(&normal) || pthread_mutex_destroy(&normal))
    return -5;
  return 0;
}

static pthread_mutex_t signal_mutex;
static volatile int signal_mutex_work_done;

static void *signal_mutex_worker(void *arg) {
  usleep(20000);
  signal_mutex_work_done = 1;
  pthread_mutex_unlock(&signal_mutex);
  return NULL;
}

// A normal mutex does not look at its owner: locking it twice waits until
// another thread unlocks it. Payback 2 waits for its loader threads that way.
// https://pubs.opengroup.org/onlinepubs/9699919799/functions/pthread_mutex_lock.html
int test_pthread_mutex_as_signal() {
  signal_mutex_work_done = 0;
  if (pthread_mutex_init(&signal_mutex, NULL) != 0)
    return -1;
  if (pthread_mutex_lock(&signal_mutex) != 0)
    return -2;
  pthread_t worker;
  if (pthread_create(&worker, NULL, signal_mutex_worker, NULL) != 0)
    return -3;
  if (pthread_mutex_lock(&signal_mutex) != 0)
    return -4;
  if (!signal_mutex_work_done)
    return -5;
  // The second lock is held now, and one unlock releases it.
  if (pthread_mutex_trylock(&signal_mutex) != EBUSY)
    return -6;
  if (pthread_mutex_unlock(&signal_mutex) != 0)
    return -7;
  if (pthread_mutex_trylock(&signal_mutex) != 0)
    return -8;
  pthread_mutex_unlock(&signal_mutex);
  pthread_join(worker, NULL);
  return pthread_mutex_destroy(&signal_mutex) == 0 ? 0 : -9;
}

int test_pthread_mutex_normal() {
  pthread_mutexattr_t attr;
  if (pthread_mutexattr_init(&attr) != 0)
    return -1;
  if (pthread_mutexattr_settype(&attr, PTHREAD_MUTEX_NORMAL) != 0)
    return -2;
  if (pthread_mutex_init(&normal_mutex, &attr) != 0)
    return -3;
  if (pthread_mutexattr_destroy(&attr) != 0)
    return -4;

  if (pthread_mutex_lock(&normal_mutex) != 0)
    return -5;

  pthread_t p;
  if (pthread_create(&p, NULL, normal_unlocker, NULL) != 0)
    return -6;
  if (pthread_join(p, NULL) != 0)
    return -7;

  if (pthread_mutex_destroy(&normal_mutex) != 0)
    return -8;

  if (normal_unlock_res != 0)
    return -9;

  return 0;
}

pthread_mutex_t recursive_mutex;
int recursive_trylock_res = -1;

void *recursive_trylocker(void *arg) {
  recursive_trylock_res = pthread_mutex_trylock(&recursive_mutex);
  return NULL;
}

int test_pthread_mutex_recursive_trylock() {
  pthread_mutexattr_t attr;
  if (pthread_mutexattr_init(&attr) != 0)
    return -1;
  if (pthread_mutexattr_settype(&attr, PTHREAD_MUTEX_RECURSIVE) != 0)
    return -2;
  if (pthread_mutex_init(&recursive_mutex, &attr) != 0)
    return -3;
  if (pthread_mutexattr_destroy(&attr) != 0)
    return -4;

  if (pthread_mutex_trylock(&recursive_mutex) != 0)
    return -5;

  if (pthread_mutex_trylock(&recursive_mutex) != 0)
    return -6;

  pthread_t p;
  if (pthread_create(&p, NULL, recursive_trylocker, NULL) != 0)
    return -7;
  if (pthread_join(p, NULL) != 0)
    return -8;

  if (recursive_trylock_res != EBUSY)
    return -9;

  if (pthread_mutex_unlock(&recursive_mutex) != 0)
    return -10;
  if (pthread_mutex_unlock(&recursive_mutex) != 0)
    return -11;

  if (pthread_mutex_destroy(&recursive_mutex) != 0)
    return -12;

  return 0;
}

static int second_thread_stack_res = -1;

static int check_thread_stack(size_t expected_size) {
  pthread_t thread = pthread_self();
  size_t size = pthread_get_stacksize_np(thread);
  uintptr_t top = (uintptr_t)pthread_get_stackaddr_np(thread);
  uintptr_t frame = (uintptr_t)__builtin_frame_address(0);
  return size == expected_size && top % getpagesize() == 0 &&
                 frame >= top - size && frame < top
             ? 0
             : -1;
}

void *second_thread(void *arg) {
  second_thread_stack_res = check_thread_stack(512 * 1024);
  return NULL;
}

int test_pthread_get_stacksize_np() {
  if (check_thread_stack(1024 * 1024 - getpagesize()) != 0) {
    return -1;
  }

  pthread_t p;
  if (pthread_create(&p, NULL, second_thread, NULL) != 0)
    return -2;
  if (pthread_join(p, NULL) != 0)
    return -3;
  if (second_thread_stack_res != 0)
    return -4;

  return 0;
}

struct custom_stack {
  void *base;
  size_t size;
};

static void *check_custom_stack(void *arg) {
  struct custom_stack *stack = arg;
  uintptr_t top = (uintptr_t)stack->base + stack->size;
  if ((uintptr_t)pthread_get_stackaddr_np(pthread_self()) != top ||
      check_thread_stack(stack->size) != 0)
    return NULL;
  return arg;
}

int test_pthread_scheduling_attributes() {
  pthread_attr_t attr;
  struct sched_param input = {.sched_priority = 17}, output = {0};
  int policy = -1;
  if (pthread_attr_init(&attr) != 0)
    return 1;
  if (pthread_attr_setschedpolicy(&attr, SCHED_RR) ||
      pthread_attr_getschedpolicy(&attr, &policy) || policy != SCHED_RR)
    return 2;
  if (pthread_attr_setschedparam(&attr, &input) ||
      pthread_attr_getschedparam(&attr, &output) ||
      input.sched_priority != output.sched_priority)
    return 3;
  return pthread_attr_destroy(&attr);
}

int test_pthread_custom_stack() {
  size_t page = getpagesize();
  struct custom_stack stack = {NULL, 256 * 1024};
  if (posix_memalign(&stack.base, page, stack.size) != 0)
    return 1;
  pthread_attr_t attr;
  if (pthread_attr_init(&attr) != 0)
    return 2;
  if (pthread_attr_setstack(&attr, (char *)stack.base + 1, stack.size) != EINVAL)
    return 3;
  if (pthread_attr_setstack(&attr, stack.base, stack.size) != 0)
    return 4;
  void *base = NULL;
  size_t size = 0;
  if (pthread_attr_getstack(&attr, &base, &size) != 0 ||
      base != stack.base || size != stack.size)
    return 5;

  *(unsigned char *)stack.base = 0x5a;
  pthread_t thread;
  void *result = NULL;
  if (pthread_create(&thread, &attr, check_custom_stack, &stack) != 0 ||
      pthread_attr_destroy(&attr) != 0 ||
      pthread_join(thread, &result) != 0 || result != &stack)
    return 6;
  if (*(unsigned char *)stack.base != 0x5a)
    return 7;
  free(stack.base);
  return 0;
}

int test_guest_priority() {
  errno = 0;
  if (getpriority(PRIO_PROCESS, 0) != 0 || errno != 0)
    return 1;
  if (setpriority(PRIO_PROCESS, getpid(), 4) != 0 ||
      getpriority(PRIO_PGRP, 0) != 4 || getpriority(PRIO_USER, getuid()) != 4)
    return 2;
  if (setpriority(PRIO_PROCESS, 0, 0) != -1 || errno != EACCES ||
      getpriority(PRIO_PROCESS, 0) != 4)
    return 3;
  if (getpriority(-1, 0) != -1 || errno != EINVAL)
    return 4;
  return 0;
}

static volatile sig_atomic_t suspend_signal_count;
static pthread_t signal_waiter;

static void suspend_signal_handler(int sig) {
  if (sig == SIGUSR1 && pthread_equal(pthread_self(), signal_waiter))
    suspend_signal_count++;
}

static void *signal_waiting_thread(void *unused) {
  sigset_t mask = 0;
  int error = pthread_sigmask(SIG_SETMASK, NULL, &mask);
  pthread_kill(signal_waiter, SIGUSR1);
  return error == 0 && (mask & (1U << (SIGUSR1 - 1))) ? &signal_waiter : NULL;
}

int test_sigsuspend() {
  const sigset_t blocked = 1U << (SIGUSR1 - 1);
  const sigset_t unblocked = 0;
  sigset_t old_mask = 0;
  sigset_t current_mask = 0;
  sigset_t pending = 0;
  signal_waiter = pthread_self();
  if (signal(SIGUSR1, suspend_signal_handler) == SIG_ERR ||
      pthread_sigmask(SIG_BLOCK, &blocked, &old_mask) != 0)
    return 1;
  if (raise(SIGUSR1) != 0 || suspend_signal_count != 0 ||
      sigpending(&pending) != 0 || !(pending & blocked))
    return 2;
  errno = 0;
  if (sigsuspend(&unblocked) != -1 || errno != EINTR ||
      suspend_signal_count != 1)
    return 3;
  if (pthread_sigmask(SIG_SETMASK, NULL, &current_mask) != 0 ||
      current_mask != (old_mask | blocked))
    return 4;

  pthread_t sender;
  if (pthread_create(&sender, NULL, signal_waiting_thread, NULL) != 0)
    return 5;
  if (sigsuspend(&unblocked) != -1 || errno != EINTR ||
      suspend_signal_count != 2)
    return 6;
  void *result = NULL;
  if (pthread_join(sender, &result) != 0 || result != &signal_waiter)
    return 7;
  if (pthread_sigmask(SIG_SETMASK, &old_mask, NULL) != 0)
    return 8;
  signal(SIGUSR1, SIG_DFL);
  return 0;
}

static pthread_cond_t signal_condition = PTHREAD_COND_INITIALIZER;
static pthread_mutex_t signal_mutex = PTHREAD_MUTEX_INITIALIZER;
static int condition_worker_ready;
static int condition_worker_released;
static volatile sig_atomic_t condition_handler_entered;
static volatile sig_atomic_t condition_handler_resumed;

static void nested_signal_handler(int sig) {
  if (sig == SIGUSR2) {
    condition_handler_resumed = 1;
    return;
  }
  const sigset_t unblocked = 0;
  condition_handler_entered = 1;
  while (!condition_handler_resumed)
    sigsuspend(&unblocked);
}

static void *condition_signal_worker(void *arg) {
  pthread_mutex_lock(&signal_mutex);
  condition_worker_ready = 1;
  pthread_cond_signal(&signal_condition);
  while (!condition_worker_released)
    pthread_cond_wait(&signal_condition, &signal_mutex);
  pthread_mutex_unlock(&signal_mutex);
  return condition_handler_resumed ? arg : NULL;
}

int test_signal_while_waiting_for_condition() {
  if (signal(SIGUSR1, nested_signal_handler) == SIG_ERR ||
      signal(SIGUSR2, nested_signal_handler) == SIG_ERR)
    return 1;
  pthread_t worker;
  if (pthread_create(&worker, NULL, condition_signal_worker, &signal_condition))
    return 2;
  pthread_mutex_lock(&signal_mutex);
  while (!condition_worker_ready)
    pthread_cond_wait(&signal_condition, &signal_mutex);
  pthread_mutex_unlock(&signal_mutex);
  if (pthread_kill(worker, SIGUSR1) != 0)
    return 3;
  for (int i = 0; !condition_handler_entered && i < 500; i++)
    usleep(1000);
  if (!condition_handler_entered)
    return 4;

  pthread_mutex_lock(&signal_mutex);
  condition_worker_released = 1;
  pthread_cond_signal(&signal_condition);
  pthread_mutex_unlock(&signal_mutex);
  void *result = NULL;
  if (pthread_kill(worker, SIGUSR2) != 0 ||
      pthread_join(worker, &result) != 0 || result != &signal_condition)
    return 5;
  signal(SIGUSR1, SIG_DFL);
  signal(SIGUSR2, SIG_DFL);
  return 0;
}

int test_local_socketpair_stream() {
  int pair[2];
  char buffer[4] = {0};
  const char data[] = "pair";
  if (socketpair(AF_UNIX, SOCK_STREAM, 0, pair) != 0)
    return 1;
  int alias = dup(pair[0]);
  if (alias < 0 || close(pair[0]) != 0)
    return 2;

  struct pollfd waiting = {pair[1], POLLIN, 0};
  if (fcntl(pair[1], F_SETFL, O_NONBLOCK) != 0 ||
      read(pair[1], buffer, sizeof(buffer)) != -1 || errno != EAGAIN ||
      poll(&waiting, 1, 0) != 0)
    return 3;
  if (write(alias, data, sizeof(buffer)) != sizeof(buffer) ||
      poll(&waiting, 1, 0) != 1 || !(waiting.revents & POLLIN))
    return 4;

  fd_set readers;
  FD_ZERO(&readers);
  FD_SET(pair[1], &readers);
  struct timeval timeout = {0, 0};
  if (select(pair[1] + 1, &readers, NULL, NULL, &timeout) != 1 ||
      !FD_ISSET(pair[1], &readers))
    return 5;
  if (recv(pair[1], buffer, sizeof(buffer), MSG_PEEK) != sizeof(buffer) ||
      memcmp(buffer, data, sizeof(buffer)) != 0 ||
      read(pair[1], buffer, sizeof(buffer)) != sizeof(buffer))
    return 6;

  struct sockaddr address;
  socklen_t address_length = sizeof(address);
  if (getpeername(alias, &address, &address_length) != 0 ||
      address.sa_family != AF_UNIX || address_length < 2)
    return 7;
  if (shutdown(alias, SHUT_WR) != 0 || read(pair[1], buffer, 1) != 0 ||
      send(pair[1], "x", 1, 0) != 1 || read(alias, buffer, 1) != 1 ||
      buffer[0] != 'x')
    return 8;
  if (close(pair[1]) != 0)
    return 9;
  int no_signal = 1;
  if (setsockopt(alias, SOL_SOCKET, SO_NOSIGPIPE, &no_signal,
                 sizeof(no_signal)) != 0 ||
      send(alias, "x", 1, 0) != -1 || errno != EPIPE || close(alias) != 0)
    return 10;
  return 0;
}

int test_local_socketpair_datagram() {
  int pair[2];
  char buffer[4] = {0};
  if (socketpair(AF_UNIX, SOCK_DGRAM, 0, pair) != 0)
    return 1;
  if (send(pair[0], "123", 3, 0) != 3 || send(pair[0], "Z", 1, 0) != 1)
    return 2;
  if (recv(pair[1], buffer, 1, 0) != 1 || buffer[0] != '1' ||
      recv(pair[1], buffer, sizeof(buffer), 0) != 1 || buffer[0] != 'Z')
    return 3;
  if (close(pair[0]) != 0 || close(pair[1]) != 0)
    return 4;
  return 0;
}

int test_strncpy() {
  char *src = "test\0abcd";
  char dst[10];
  char *retval;

  char expected1[] = "test\x00\x7F\x7F\x7F\x7F\x7F";
  memset(dst, 0x7F, 10);
  retval = strncpy(dst, src, 5);
  if (retval != dst || memcmp(retval, expected1, 10))
    return 1;

  char expected2[] = "te\x7F\x7F\x7F\x7F\x7F\x7F\x7F\x7F";
  memset(dst, 0x7F, 10);
  retval = strncpy(dst, src, 2);
  if (retval != dst || memcmp(retval, expected2, 10))
    return 2;

  char expected3[] = "test\x00\x00\x00\x00\x00\x00";
  memset(dst, 0x7F, 10);
  retval = strncpy(dst, src, 10);
  if (retval != dst || memcmp(retval, expected3, 10))
    return 3;

  return 0;
}

int test_strncat() {
  {
    char uno[] = "uno\0zzzz";
    char dos[] = "dos\0ZZZZ";

    char expected[] = "unodos\0z";
    char *new = strncat(uno, dos, 100);
    if (new != uno || memcmp(new, expected, 8))
      return 1;
  }

  {
    char uno[] = "uno\0zzzz";
    char dos[] = "dos\0ZZZZ";

    char expected[] = "unod\0zzz";
    char *new = strncat(uno, dos, 1);
    if (new != uno || memcmp(new, expected, 8))
      return 2;
  }

  {
    char uno[] = "uno\0zzzz";
    char dos[] = "dosZZZZZ";

    char expected[] = "unodos\0z";
    char *new = strncat(uno, dos, 3);
    if (new != uno || memcmp(new, expected, 8))
      return 3;
  }

  return 0;
}

int test_strlcpy() {
  {
    char src[7] = "origen";
    char dst[15] = "destinodestino";
    char expected[] = "or\0tinodestino";
    int ret = strlcpy(dst, src, 3);
    if (ret != 6 || memcmp(dst, expected, 15)) {
      printf("%d %s\t", ret, dst);
      return 1;
    }
  }

  {
    char src[7] = "origen";
    char dst[15] = "destinodestino";
    char expected[] = "orige\0odestino";
    int ret = strlcpy(dst, src, 6);
    if (ret != 6 || memcmp(dst, expected, 15)) {
      printf("%d %s\t", ret, dst);
      return 2;
    }
  }

  {
    char src[7] = "origen";
    char dst[15] = "destinodestino";
    char expected[] = "origen\0destino";
    int ret = strlcpy(dst, src, 9);
    if (ret != 6 || memcmp(dst, expected, 15)) {
      printf("%d %s\t", ret, dst);
      return 3;
    }
  }

  return 0;
}
// XNU's ARM HW_VECTORUNIT is distinct from hw.optional.neon.
// https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/arm/machine_routines_common.c
int test_arm_cpu_capabilities(void) {
  int vector = -1;
  size_t size = sizeof(vector);
  if (sysctlbyname("hw.vectorunit", &vector, &size, NULL, 0) || vector != 0)
    return -1;
  int mib[] = {6, 13};
  vector = -1;
  if (sysctl(mib, 2, &vector, &size, NULL, 0) || vector != 0)
    return -2;
  char arch[16] = {0};
  size = sizeof(arch);
  if (sysctlbyname("hw.machine_arch", arch, &size, NULL, 0))
    return -3;
  size = sizeof(vector);
  if (sysctlbyname("hw.optional.neon", &vector, &size, NULL, 0) ||
      vector != (strcmp(arch, "armv6") != 0))
    return -4;
  return 0;
}


// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/uname.3.html
int test_uname_reports_guest_platform(void) {
  struct utsname info;
  memset(&info, 0, sizeof(info));
  char machine[sizeof(info.machine)] = {0};
  size_t size = sizeof(machine);
  if (sysctlbyname("hw.machine", machine, &size, NULL, 0) != 0 ||
      size < 2 || size > sizeof(machine) || machine[size - 1] != '\0')
    return -1;
  if (uname(&info) != 0 || strcmp(info.sysname, "Darwin") != 0)
    return -2;
  if (strncmp(info.machine, machine, sizeof(info.machine)) != 0)
    return -3;
  return 0;
}

int test_setlocale() {
  char *locale;

  // Test getting default locale
  locale = setlocale(LC_ALL, NULL);
  if (strcmp(locale, "C") != 0) {
    return 1;
  }

  // Test setting a locale category
  locale = setlocale(LC_NUMERIC, "POSIX");
  if (strcmp(locale, "POSIX") != 0) {
    return 2;
  }

  // Test if other categories are unaffected
  locale = setlocale(LC_TIME, NULL);
  if (strcmp(locale, "C") != 0) {
    return 3;
  }

  // Set C locale back for numeric
  locale = setlocale(LC_NUMERIC, "C");
  if (strcmp(locale, "C") != 0) {
    return 4;
  }

  return 0;
}

const int PATH_BUF_SIZE = 256;
// static array for path: not great, not terrible
char path[PATH_BUF_SIZE];

const char *path_test_app() {
#ifdef DEFINE_ME_WHEN_BUILDING_ON_MACOS
  // assume project dir as cwd
  return "./tests/TestApp.app";
#else
  bzero(path, PATH_BUF_SIZE);
  CFBundleRef mainBundle = CFBundleGetMainBundle();
  CFURLRef bundleURL = CFBundleCopyBundleURL(mainBundle);
  CFURLGetFileSystemRepresentation(bundleURL,
                                   true, // Resolve against base (absolute path)
                                   (UInt8 *)path, // Output buffer
                                   PATH_BUF_SIZE  // Buffer size
  );
  CFRelease(bundleURL);
  return path;
#endif
}

int test_dirent() {
  struct dirent *dp;
  DIR *dirp = opendir(path_test_app());
  if (dirp == NULL) {
    return -1;
  }
  char *contents[] = {"TestApp", "Info.plist", "PkgInfo"};
  int counts[] = {1, 1, 1};
  int total = sizeof(contents) / sizeof(char *);
  while ((dp = readdir(dirp)) != NULL) {
    for (int i = 0; i < total; i++) {
      if (strcmp(contents[i], dp->d_name) == 0) {
        counts[i]--;
        break;
      }
    }
  }
  closedir(dirp);
  for (int i = 0; i < total; i++) {
    if (counts[i] != 0) {
      return -2;
    }
  }
  return 0;
}

int test_scandir() {
  struct dirent **namelist;
  int n = scandir(path_test_app(), &namelist, NULL, NULL);
  if (n < 0) {
    return -1;
  }
  char *contents[] = {"TestApp", "Info.plist", "PkgInfo"};
  int counts[] = {1, 1, 1};
  int total = sizeof(contents) / sizeof(char *);
  while (n--) {
    for (int i = 0; i < total; i++) {
      if (strcmp(contents[i], namelist[n]->d_name) == 0) {
        counts[i]--;
        break;
      }
    }
    free(namelist[n]);
  }
  free(namelist);
  for (int i = 0; i < total; i++) {
    if (counts[i] != 0) {
      return -2;
    }
  }
  return 0;
}

// https://github.com/apple-oss-distributions/Libc/blob/main/include/ftw.h
struct WalkInfo {
  int base, level;
};
static int visit_walk_entry(const char *name, const struct stat *st, int type,
                            struct WalkInfo *info) {
  const char *leaf = name + info->base;
  if (type == 0) { // FTW_F
    if (!S_ISREG(st->st_mode) || st->st_size != 1 || info->level != 1 ||
        strcmp(leaf, "item") != 0)
      return -1;
    return unlink(leaf); // FTW_CHDIR should have selected its parent.
  }
  if (!S_ISDIR(st->st_mode) || info->level != 0 || strcmp(leaf, "walk") != 0)
    return -1;
  if (type == 1) // FTW_D. Stop before entering the children.
    return 17;
  return type == 3 ? rmdir(leaf) : -1; // FTW_DP follows the file.
}

static int test_nftw(void) {
  typedef int (*Visitor)(const char *, const struct stat *, int,
                         struct WalkInfo *);
  int (*walk)(const char *, Visitor, int, int) = dlsym(RTLD_DEFAULT, "nftw");
  char root[1024], file[1024], before[1024], after[1024];
  if (!walk || !getcwd(before, sizeof(before)))
    return -1;
  snprintf(root, sizeof(root), "%s/walk", getenv("TMPDIR"));
  snprintf(file, sizeof(file), "%s/item", root);
  if (mkdir(root, 0700) != 0)
    return -2;
  FILE *item = fopen(file, "w");
  if (!item || fwrite("x", 1, 1, item) != 1 || fclose(item))
    return -3;
  if (walk(root, visit_walk_entry, 0, 0) != -1 || errno != EINVAL ||
      walk(file, visit_walk_entry, 1, 0) != -1 || errno != ENOTDIR)
    return -4;
  if (walk(root, visit_walk_entry, 1, 8) != 17 ||
      !getcwd(after, sizeof(after)) || strcmp(before, after))
    return -5;
  if (walk(root, visit_walk_entry, 1, 4 | 8) != 0 ||
      !getcwd(after, sizeof(after)) || strcmp(before, after))
    return -6;
  return access(root, F_OK) == -1 && errno == ENOENT ? 0 : -7;
}

int test_read_directory_as_fd() {
  FILE *dir_stream = fopen(path_test_app(), "r");
  if (dir_stream == NULL) {
    return -1;
  }
  char buffer[1024];
  size_t bytes_read = fread(buffer, 1, 4, dir_stream);
  if (bytes_read != 0) {
    return -2;
  }
  if (errno != EISDIR) {
    return -3;
  }
  fclose(dir_stream);
  return 0;
}

int test_glob() {
  glob_t gstruct;
  char buffer[256];
  bzero(buffer, 256);
  strcpy(buffer, path_test_app());
  strcat(buffer, "/*.plist");
  int res = glob(buffer, GLOB_NOSORT | GLOB_NOESCAPE, NULL, &gstruct);
  if (res != 0) {
    return -1;
  }
  char *expected = "Info.plist";
  char *found = *gstruct.gl_pathv;
  size_t found_len = strlen(found);
  size_t expected_len = strlen(expected);
  if (memcmp(found + (found_len - expected_len), expected, expected_len) != 0) {
    return -2;
  }
  globfree(&gstruct);
  bzero(buffer, 256);
  strcpy(buffer, path_test_app());
  strcat(buffer, "/*.abcdef");
  res = glob(buffer, GLOB_NOSORT | GLOB_NOESCAPE, NULL, &gstruct);
  if (res == 0) {
    return -3;
  }
  globfree(&gstruct);

  // Directories in the middle, braces and the marks of directories. Reserved
  // entries come first, and a search without a match leaves an empty list.
  char *old_directory = getcwd(NULL, 0);
  if (chdir(path_test_app()) != 0)
    return -4;
  int failure = 0;
  memset(&gstruct, 0xff, sizeof(gstruct));
  gstruct.gl_offs = 2;
  if (glob("../*.app/{Info,Nothing}.plist", GLOB_DOOFFS | GLOB_BRACE, NULL,
           &gstruct) != 0 ||
      gstruct.gl_pathc != 1 || gstruct.gl_pathv[0] || gstruct.gl_pathv[1] ||
      !gstruct.gl_pathv[2] || strncmp(gstruct.gl_pathv[2], "../", 3) ||
      gstruct.gl_pathv[3])
    failure = -5;
  else if (glob("../*.app", GLOB_DOOFFS | GLOB_APPEND | GLOB_MARK, NULL,
                &gstruct) != 0 ||
           gstruct.gl_pathc != 2 || !gstruct.gl_pathv[3] ||
           gstruct.gl_pathv[3][strlen(gstruct.gl_pathv[3]) - 1] != '/')
    failure = -6;
  globfree(&gstruct);
  memset(&gstruct, 0xff, sizeof(gstruct));
  if (glob("*.abcdef", GLOB_MARK, NULL, &gstruct) != GLOB_NOMATCH ||
      gstruct.gl_pathc != 0 || gstruct.gl_pathv)
    failure = -7;
  globfree(&gstruct);
  if (glob("Info.plis?", 0, NULL, &gstruct) != 0 || gstruct.gl_pathc != 1 ||
      strcmp(gstruct.gl_pathv[0], "Info.plist"))
    failure = -8;
  globfree(&gstruct);
  chdir(old_directory);
  free(old_directory);
  return failure;
}

@interface NSString (NoCopyTests)
- (id)initWithCharactersNoCopy:(unsigned short *)characters
                        length:(NSUInteger)length
                  freeWhenDone:(BOOL)freeWhenDone;
- (id)initWithBytesNoCopy:(void *)bytes
                   length:(NSUInteger)length
                 encoding:(NSUInteger)encoding
             freeWhenDone:(BOOL)freeWhenDone;
@end

static int buffers_freed;
static void count_freed_buffer(void *buffer, void *info) {
  (void)buffer;
  (void)info;
  buffers_freed++;
}

// Whether a buffer is still allocated: malloc() doesn't hand it out again.
static int is_allocated(void *buffer, size_t size) {
  void *others[64];
  int i, reused = 0;
  for (i = 0; i < 64; i++) {
    others[i] = malloc(size);
    reused |= others[i] == buffer;
  }
  for (i = 0; i < 64; i++)
    free(others[i]);
  return !reused;
}

// A string made without copying a buffer frees it when it is deallocated, not
// earlier. A buffer that had to be converted is freed at once.
// https://github.com/apple-oss-distributions/CF/blob/CF-744/CFString.c
int test_NSString_NoCopy_buffer(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  int result = 0;
  unsigned short *characters = malloc(6);
  characters[0] = 'a';
  characters[1] = 0x416;
  characters[2] = 'c';
  NSString *string = [[NSString alloc] initWithCharactersNoCopy:characters
                                                         length:3
                                                   freeWhenDone:YES];
  if ([string length] != 3 || [string characterAtIndex:1] != 0x416)
    result = -1;
  else if (!is_allocated(characters, 6))
    result = -2;
  [string release];
  char *bytes = malloc(5);
  memcpy(bytes, "hello", 5);
  string = [[NSString alloc] initWithBytesNoCopy:bytes
                                          length:5
                                        encoding:4 /* UTF-8 */
                                    freeWhenDone:YES];
  if (result == 0 && ([string length] != 5 || !is_allocated(bytes, 5)))
    result = -3;
  [string release];

  CFAllocatorContext context;
  memset(&context, 0, sizeof(context));
  context.deallocate = count_freed_buffer;
  CFAllocatorRef counter = CFAllocatorCreate(NULL, &context);
  buffers_freed = 0;
  CFStringRef kept = CFStringCreateWithCStringNoCopy(NULL, "kept", kCFStringEncodingUTF8, counter);
  if (result == 0 && buffers_freed != 0)
    result = -4;
  CFRelease(kept);
  if (result == 0 && buffers_freed != 1)
    result = -5;
  kept = CFStringCreateWithCStringNoCopy(NULL, "\xd0\x96", kCFStringEncodingUTF8, counter);
  if (result == 0 && (buffers_freed != 2 || CFStringGetLength(kept) != 1))
    result = -6;
  CFRelease(kept);
  if (result == 0 && buffers_freed != 2)
    result = -7;
  CFRelease(counter);
  [pool drain];
  return result;
}

// Darwin keeps closed streams around: closing one again fails, and does not
// close the descriptor, which can belong to another file by then.
// https://github.com/apple-oss-distributions/Libc/blob/Libc-763.13/stdio/FreeBSD/fclose.c
int test_fclose_twice() {
  char path[512];
  snprintf(path, sizeof(path), "%s/Info.plist", path_test_app());
  FILE *first = fopen(path, "r");
  if (!first)
    return -1;
  const int descriptor = fileno(first);
  if (fclose(first) != 0)
    return -2;
  errno = 0;
  if (fclose(first) != EOF || errno != EBADF)
    return -3;
  char byte = 0;
  if (fread(&byte, 1, 1, first) != 0)
    return -4;

  int other = open(path, O_RDONLY);
  if (other != descriptor)
    return -5;
  if (fclose(first) != EOF)
    return -6;
  if (read(other, &byte, 1) != 1)
    return -7;
  close(other);

  // The closed stream is the first one to be reused.
  FILE *second = fopen(path, "r");
  if (second != first)
    return -8;
  if (fread(&byte, 1, 1, second) != 1)
    return -9;
  // More streams than are allocated at once stay independent.
  FILE *many[25];
  int i;
  for (i = 0; i < 25; i++) {
    many[i] = fopen(path, "r");
    if (!many[i] || many[i] == second || (i && many[i] == many[i - 1]))
      return -10;
  }
  for (i = 0; i < 25; i++)
    if (fclose(many[i]) != 0)
      return -11;
  return fclose(second) == 0 ? 0 : -12;
}

// https://developer.apple.com/documentation/systemconfiguration/scerror()
int test_SCError() {
  int (*last_error)(void) = dlsym(RTLD_DEFAULT, "SCError");
  const char *(*error_string)(int) = dlsym(RTLD_DEFAULT, "SCErrorString");
  bool (*get_flags)(const void *, uint32_t *) =
      dlsym(RTLD_DEFAULT, "SCNetworkReachabilityGetFlags");
  if (!last_error || !error_string || !get_flags)
    return -1;
  if (last_error() != 0 || strcmp(error_string(0), "Success!") != 0)
    return -2;
  uint32_t flags = 0;
  if (get_flags(NULL, &flags) || last_error() != 1002)
    return -3;
  if (strcmp(error_string(last_error()), "Invalid argument") != 0)
    return -4;
  if (strcmp(error_string(ENOENT), strerror(ENOENT)) != 0)
    return -5;
  return 0;
}

// https://pubs.opengroup.org/onlinepubs/9699919799/functions/strerror.html
int test_strerror_r() {
  char buffer[64];
  if (strerror_r(ENOENT, buffer, sizeof(buffer)) != 0 ||
      strcmp(buffer, "No such file or directory") != 0)
    return -1;
  if (strerror_r(ENOENT, buffer, 8) != ERANGE || strcmp(buffer, "No such") != 0)
    return -2;
  if (strerror_r(9999, buffer, sizeof(buffer)) != EINVAL ||
      strcmp(buffer, "Unknown error: 9999") != 0)
    return -3;
  return 0;
}

// The first thread-specific data slots belong to the system: slot 0 is the
// thread itself, slot 1 the address of its errno. Some libraries read them.
// https://github.com/apple-oss-distributions/libpthread/blob/libpthread-53.1.4/private/tsd_private.h
void *system_tsd_thread(void *unused) {
  (void)unused;
  errno = 1234;
  if (pthread_getspecific(0) != (void *)pthread_self())
    return (void *)1;
  if (pthread_getspecific(1) != (void *)&errno)
    return (void *)2;
  return NULL;
}

int test_pthread_system_tsd() {
  if (system_tsd_thread(NULL) != NULL)
    return -1;
  pthread_t thread;
  void *result = (void *)-1;
  if (pthread_create(&thread, NULL, system_tsd_thread, NULL) != 0)
    return -2;
  if (pthread_join(thread, &result) != 0)
    return -3;
  return result == NULL ? 0 : -4;
}

int test_fnmatch() {
  // Literal match
  if (fnmatch("hello", "hello", 0) != 0)
    return -1;
  if (fnmatch("hello", "world", 0) != FNM_NOMATCH)
    return -2;

  // `*` wildcard
  if (fnmatch("*", "anything", 0) != 0)
    return -3;
  if (fnmatch("*", "", 0) != 0)
    return -4;
  if (fnmatch("hello*", "hello world", 0) != 0)
    return -5;
  if (fnmatch("*world", "hello world", 0) != 0)
    return -6;
  if (fnmatch("hel*lo", "hello", 0) != 0)
    return -7;
  if (fnmatch("hel*lo", "helxxxlo", 0) != 0)
    return -8;
  if (fnmatch("*.txt", "file.txt", 0) != 0)
    return -9;
  if (fnmatch("*.txt", "file.md", 0) != FNM_NOMATCH)
    return -10;
  return 0;
}

int test_strchr() {
  char *src = "abc";
  if (strchr(src, 'a')[0] != 'a' || strrchr(src, 'a')[0] != 'a')
    return -1;
  if (strchr(src, 'b')[0] != 'b' || strrchr(src, 'b')[0] != 'b')
    return -2;
  if (strchr(src, 'c')[0] != 'c' || strrchr(src, 'c')[0] != 'c')
    return -3;
  if (strchr(src, '\0')[0] != '\0' || strrchr(src, '\0')[0] != '\0')
    return -4;
  if (strchr(src, 'd') != NULL || strrchr(src, 'd') != NULL)
    return -5;
  return 0;
}

int test_swprintf() {
  wchar_t wcsbuf[20];
  int res = swprintf(wcsbuf, 20, L"%s", "abc");
  if (res != 3)
    return -1;
  res = swprintf(wcsbuf, 2, L"%d", 510);
  if (res != -1)
    return -2;
  res = swprintf(wcsbuf, 20, L"%S", L"abc");
  if (res != 3)
    return -3;
  return 0;
}

int test_realpath() {
  char buf[256];
  if (chdir(path_test_app()))
    return -1;
  // absolute path
  char *res = realpath("/usr", buf);
  if (!res || strcmp(res, "/usr") != 0)
    return -2;
  // relative path
  res = realpath("TestApp", buf);
  char *cwd = getcwd(NULL, 0);
  if (!res || strncmp(cwd, res, strlen(cwd)) != 0 ||
      strncmp("/TestApp", res + strlen(cwd), 8) != 0)
    return -3;
  // `..` and `.` resolution
  res = realpath("../TestApp.app/./TestApp", buf);
  if (!res || strncmp(cwd, res, strlen(cwd)) != 0 ||
      strncmp("/TestApp", res + strlen(cwd), 8) != 0)
    return -4;
  return 0;
}

int test_ungetc() {
  FILE *file = fopen("test_ungetc", "r");
  if (file == NULL) {
    return -1;
  }
  char c = getc(file);
  if (c != 'a') {
    fclose(file);
    return -2;
  }
  // ungetc with _wrong_ char
  c = ungetc('b', file);
  if (c != 'b') {
    fclose(file);
    return -3;
  }
  char buf[4];
  memset(buf, '\0', 4);
  size_t read = fread(buf, 1, 3, file);
  long position = ftell(file);
  int next = fgetc(file);
  fclose(file);
  if (read != 3) {
    return -4;
  }
  if (strcmp(buf, "baa") != 0) {
    return -5;
  }
  if (position != 3 || next != EOF) {
    return -6;
  }
  return 0;
}

// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/fread.3.html
int test_fread_consumes_pushback_as_items(void) {
  FILE *file = fopen("test_ungetc", "rb");
  if (file == NULL)
    return -1;
  if (fgetc(file) != 'a' || fgetc(file) != 'a' ||
      ungetc('b', file) != 'b' || ungetc('c', file) != 'c') {
    fclose(file);
    return -2;
  }
  char buf[2] = {0};
  size_t items = fread(buf, sizeof(buf), 1, file);
  long position = ftell(file);
  int next = fgetc(file);
  int end = fgetc(file);
  fclose(file);
  if (items != 1 || buf[0] != 'c' || buf[1] != 'b')
    return -3;
  if (position != 2 || next != 'a' || end != EOF)
    return -4;
  return 0;
}

// The getc() and putc() macros of Apple's stdio.h compile accesses to these
// fields of FILE into the app, and only call libc when the count runs out.
// https://github.com/apple-oss-distributions/Libc/blob/main/include/_stdio.h
struct test_sFILE {
  unsigned char *_p;
  int _r;
  int _w;
  short _flags;
  short _file;
};
extern int __srget(FILE *);
extern int __swbuf(int, FILE *);
static int macro_getc(FILE *file) {
  struct test_sFILE *p = (struct test_sFILE *)file;
  return --p->_r < 0 ? __srget(file) : (int)(*p->_p++);
}
static int macro_putc(int c, FILE *file) {
  struct test_sFILE *p = (struct test_sFILE *)file;
  return --p->_w >= 0 ? (*p->_p++ = c) : __swbuf(c, file);
}

int test_stdio_macros(void) {
  FILE *file = fopen("test_ungetc", "rb");
  if (file == NULL)
    return -1;
  struct test_sFILE *fields = (struct test_sFILE *)file;
  if (fields->_file != fileno(file))
    return -2;
  // Mix the macro with function calls, as compiled apps do.
  if (macro_getc(file) != 'a' || fgetc(file) != 'a' || macro_getc(file) != 'a')
    return -3;
  if (ftell(file) != 3 || (fields->_flags & 0x20))
    return -4;
  // End of file: __SEOF is what the feof() macro checks.
  if (macro_getc(file) != EOF || !(fields->_flags & 0x20) || !feof(file))
    return -5;
  clearerr(file);
  if (fields->_flags & 0x20)
    return -6;
  if (fseek(file, 1, SEEK_SET) != 0 || macro_getc(file) != 'a')
    return -7;
  fclose(file);

  file = tmpfile();
  if (file == NULL)
    return -8;
  // On iPhone OS __swbuf() returns the character. Only the result matters
  // here.
  macro_putc('x', file);
  macro_putc('y', file);
  char buf[3] = {0};
  rewind(file);
  if (fread(buf, 1, 2, file) != 2 || strcmp(buf, "xy") != 0)
    return -9;
  fclose(file);
  return 0;
}

int test_fscanf() {
  char str[256];
  int a;
  float f;
  FILE *file = fopen("test_fscanf", "r");
  if (file == NULL) {
    return -1;
  }
  int matched = fscanf(file, "%s", str);
  if (!(matched == 1 && strcmp(str, "no_spaces_line") == 0)) {
    return -2;
  }
  matched = fscanf(file, "%s %d", str, &a);
  if (!(matched == 2 && strcmp(str, "one") == 0 && a == -100)) {
    return -3;
  }
  matched = fscanf(file, "%s", str);
  if (!(matched == 1 && strcmp(str, "string") == 0)) {
    return -4;
  }
  matched = fscanf(file, "%f", &f);
  if (!(matched == 1 && fabs(f - 3.14) < 0.001)) {
    return -5;
  }
  matched = fscanf(file, "%s", str);
  if (matched != -1) { // EOF
    return -6;
  }
  fclose(file);
  return 0;
}

// Below tests are on par with test_sscanf(),
// but reading data from a file instead.
// Please update those as well if you add new
// test cases to test_sscanf()
int test_fscanf_new() {
  FILE *file = fopen("test_fscanf_new", "r");
  if (!file)
    return -1;

#define SKIP_LINE(f)                                                           \
  do {                                                                         \
    int ch;                                                                    \
    while ((ch = fgetc(f)) != '\n' && ch != -1)                                \
      ;                                                                        \
  } while (0)

  int a, b, matched;
  short c, d;
  float f, f1, f2, f3, f4, f5, f6;
  double lf;
  char str[256], str1[4];

  matched = fscanf(file, "%d.%d", &a, &b);
  if (!(matched == 2 && a == 1 && b == 23))
    return -2;
  SKIP_LINE(file);

  matched = fscanf(file, "abc%d.%d", &a, &b);
  if (!(matched == 2 && a == 111 && b == 42))
    return -3;
  SKIP_LINE(file);

  matched = fscanf(file, "%d.%d", &a, &b);
  if (matched != 0)
    return -4;
  SKIP_LINE(file);

  matched = fscanf(file, "%[^,],%d", str, &b);
  if (!(matched == 2 && strcmp(str, "abc") == 0 && b == 8))
    return -5;
  SKIP_LINE(file);

  matched = fscanf(file, "%hi,%i", &c, &a);
  if (!(matched == 2 && c == 9 && a == 10))
    return -6;
  SKIP_LINE(file);

  matched = fscanf(file, "%d", &a);
  if (matched != 0)
    return -7;
  SKIP_LINE(file);

  matched = fscanf(file, "%d %d", &a, &b);
  if (!(matched == 2 && a == 10 && b == -10))
    return -8;
  SKIP_LINE(file);

  matched = fscanf(file, "%hd %hd", &c, &d);
  if (!(matched == 2 && c == 10 && d == -10))
    return -9;
  SKIP_LINE(file);

  matched = fscanf(file, "%d %d", &a, &b);
  if (!(matched == 1 && a == 3000))
    return -10;
  SKIP_LINE(file);

  matched = fscanf(file, "%08x", &a);
  if (!(matched == 1 && a == 16711680))
    return -11;
  SKIP_LINE(file);

  matched = fscanf(file, "%s %f", str, &f);
  if (!(matched == 2 && strcmp(str, "ABC") == 0 && f == 1.0f))
    return -12;
  SKIP_LINE(file);

  matched = fscanf(file, "%s\t%f", str, &f);
  if (!(matched == 2 && strcmp(str, "ABC") == 0 && f == 1.0f))
    return -13;
  SKIP_LINE(file);

  matched = fscanf(file, "%s %f", str, &f);
  if (!(matched == 2 && strcmp(str, "MAX") == 0 && f == 48.0f))
    return -14;
  SKIP_LINE(file);

  matched = fscanf(file, "%i", &a);
  if (!(matched == 1 && a == 9))
    return -15;
  SKIP_LINE(file);

  matched = fscanf(file, "%i", &a);
  if (!(matched == 1 && a == 0))
    return -16;
  SKIP_LINE(file);

  matched = fscanf(file, "%2x%2x", &a, &b);
  if (!(matched == 2 && a == 0xFF && b == 0x00))
    return -17;
  SKIP_LINE(file);

  matched = fscanf(file, "%10x", &a);
  if (!(matched == 1 && a == 0xAA))
    return -18;
  SKIP_LINE(file);

  matched = fscanf(file, "%lf", &lf);
  if (!(matched == 1 && lf == 3.14159265359))
    return -19;
  SKIP_LINE(file);

  matched = fscanf(file, "%[a-z]", str);
  if (!(matched == 1 && strcmp(str, "hello") == 0))
    return -20;
  SKIP_LINE(file);

  matched = fscanf(file, "%[^0-9]", str);
  if (!(matched == 1 && strcmp(str, "abc") == 0))
    return -21;
  SKIP_LINE(file);

  matched = fscanf(file, "%[-0-9]", str);
  if (!(matched == 1 && strcmp(str, "-123") == 0))
    return -22;
  SKIP_LINE(file);

  matched = fscanf(file, "%[a-z-]", str);
  if (!(matched == 1 && strcmp(str, "a-b") == 0))
    return -23;
  SKIP_LINE(file);

  matched = fscanf(file, "%[^0-9]", str);
  if (matched != 0)
    return -24;
  SKIP_LINE(file);

  matched = fscanf(file, "%[A-Za-z0-9_]", str);
  if (!(matched == 1 && strcmp(str, "Var_123") == 0))
    return -25;
  SKIP_LINE(file);

  matched = fscanf(file, "%s", str);
  if (!(matched == 1 && strcmp(str, "NAME") == 0))
    return -26;
  SKIP_LINE(file);

  matched = fscanf(file, "%s", str);
  if (!(matched == 1 && strcmp(str, "NAME") == 0))
    return -27;
  SKIP_LINE(file);

  matched = fscanf(file, "%s %s", str, str1);
  if (!(matched == 2 && strcmp(str, "A") == 0 && strcmp(str1, "B") == 0))
    return -28;
  SKIP_LINE(file);

  matched = fscanf(file, " numJoints %d", &a);
  if (!(matched == 1 && a == 110))
    return -29;
  SKIP_LINE(file);

  matched = fscanf(file, " %s %d ( %f %f %f ) ( %f %f %f )", str, &a, &f1, &f2,
                   &f3, &f4, &f5, &f6);
  if (!(matched == 8 && strcmp(str, "\"origin\"") == 0 && a == -1 &&
        f1 == 0.0f && fabs(f4 + 0.7071067095f) < 1e-10f && f6 == 0.0f))
    return -30;
  SKIP_LINE(file);

  // '%g' test cases
  matched = fscanf(file, "%g", &f);
  if (!(matched == 1 && f == 123.0f))
    return -31;
  SKIP_LINE(file);

  matched = fscanf(file, "%g", &f);
  if (!(matched == 1 && fabs(f - 1.23f) < 1e-5f))
    return -32;
  SKIP_LINE(file);

  matched = fscanf(file, "%g", &f);
  if (!(matched == 1 && fabs(f - 1.23e-4f) < 1e-8f))
    return -33;
  SKIP_LINE(file);

  matched = fscanf(file, "%g", &f);
  if (!(matched == 1 && fabs(f - 12300.0f) < 1e-5f))
    return -34;
  SKIP_LINE(file);

  matched = fscanf(file, "%g", &f);
  if (!(matched == 1 && fabs(f - 1.23f) < 1e-5f))
    return -35;
  SKIP_LINE(file);

  matched = fscanf(file, "%g", &f);
  if (!(matched == 1 && fabs(f - -1.23f) < 1e-5f))
    return -36;
  SKIP_LINE(file);

  matched = fscanf(file, "%g", &f);
  if (!(matched == 1 && fabs(f - 0.5f) < 1e-5f))
    return -37;
  SKIP_LINE(file);

  matched = fscanf(file, "%g", &f);
  if (!(matched == 1 && fabs(f - -0.5f) < 1e-5f))
    return -38;
  SKIP_LINE(file);

  matched = fscanf(file, "%g", &f);
  if (!(matched == 1 && fabs(f - 100000.0f) < 1e-5f))
    return -39;
  SKIP_LINE(file);

  matched = fscanf(file, "%g", &f);
  if (!(matched == 1 && fabs(f - 100000.0f) < 1e-5f))
    return -40;
  SKIP_LINE(file);

  matched = fscanf(file, "%g", &f);
  if (!(matched == 1 && fabs(f - 1.23f) < 1e-5f))
    return -41;
  SKIP_LINE(file);

  matched = fscanf(file, "%g", &f);
  if (!(matched == 1 && fabs(f - 12300.0f) < 1e-5f))
    return -42;
  SKIP_LINE(file);

  matched = fscanf(file, "%g", &f);
  if (!(matched == 1 && fabs(f - -0.000123f) < 1e-8f))
    return -43;
  SKIP_LINE(file);

  matched = fscanf(file, "%g", &f);
  if (!(matched == 1 && f == 123.0f))
    return -44;
  SKIP_LINE(file);

  // %hu (unsigned short) edge cases
  unsigned short us, us2;
  matched = fscanf(file, "%hu", &us);
  if (!(matched == 1 && us == 0))
    return -45;
  SKIP_LINE(file);

  matched = fscanf(file, "%hu", &us);
  if (!(matched == 1 && us == 65535))
    return -46;
  SKIP_LINE(file);

  // Truncation: 65536 wraps to 0 as unsigned short
  matched = fscanf(file, "%hu", &us);
  if (!(matched == 1 && us == 0))
    return -47;
  SKIP_LINE(file);

  // Truncation: 65537 wraps to 1 as unsigned short
  matched = fscanf(file, "%hu", &us);
  if (!(matched == 1 && us == 1))
    return -48;
  SKIP_LINE(file);

  matched = fscanf(file, "%hu %hu", &us, &us2);
  if (!(matched == 2 && us == 100 && us2 == 200))
    return -49;
  SKIP_LINE(file);

  // width limits the conversion
  matched = fscanf(file, "%3hu", &us);
  if (!(matched == 1 && us == 123))
    return -50;
  SKIP_LINE(file);

  // %hhu (unsigned char) edge cases
  unsigned char uc, uc2;
  matched = fscanf(file, "%hhu", &uc);
  if (!(matched == 1 && uc == 0))
    return -51;
  SKIP_LINE(file);

  matched = fscanf(file, "%hhu", &uc);
  if (!(matched == 1 && uc == 255))
    return -52;
  SKIP_LINE(file);

  // Truncation: 256 wraps to 0 as unsigned char
  matched = fscanf(file, "%hhu", &uc);
  if (!(matched == 1 && uc == 0))
    return -53;
  SKIP_LINE(file);

  // Truncation: 257 wraps to 1 as unsigned char
  matched = fscanf(file, "%hhu", &uc);
  if (!(matched == 1 && uc == 1))
    return -54;
  SKIP_LINE(file);

  matched = fscanf(file, "%hhu %hhu", &uc, &uc2);
  if (!(matched == 2 && uc == 10 && uc2 == 20))
    return -55;
  SKIP_LINE(file);

  // width limits the conversion
  matched = fscanf(file, "%2hhu", &uc);
  if (!(matched == 1 && uc == 12))
    return -56;
  SKIP_LINE(file);

  // Overflow above UINT_MAX: per C semantics, the input is parsed as
  // a wide unsigned and only the low bits are stored, so 0x100000000
  // gives 0 in both u16 and u8.
  matched = fscanf(file, "%hu", &us);
  if (!(matched == 1 && us == 0))
    return -57;
  SKIP_LINE(file);

  matched = fscanf(file, "%hhu", &uc);
  if (!(matched == 1 && uc == 0))
    return -58;
  SKIP_LINE(file);

  // %hx (unsigned short, hex) truncation
  matched = fscanf(file, "%hx", &us);
  if (!(matched == 1 && us == 0xFFFF))
    return -59;
  SKIP_LINE(file);

  // Truncation: 0x10000 wraps to 0 as unsigned short
  matched = fscanf(file, "%hx", &us);
  if (!(matched == 1 && us == 0))
    return -60;
  SKIP_LINE(file);

  // Truncation: 0x10001 wraps to 1 as unsigned short
  matched = fscanf(file, "%hx", &us);
  if (!(matched == 1 && us == 1))
    return -61;
  SKIP_LINE(file);

  // %hhx (unsigned char, hex) truncation
  matched = fscanf(file, "%hhx", &uc);
  if (!(matched == 1 && uc == 0xFF))
    return -62;
  SKIP_LINE(file);

  // Truncation: 0x100 wraps to 0 as unsigned char
  matched = fscanf(file, "%hhx", &uc);
  if (!(matched == 1 && uc == 0))
    return -63;
  SKIP_LINE(file);

  // Truncation: 0x101 wraps to 1 as unsigned char
  matched = fscanf(file, "%hhx", &uc);
  if (!(matched == 1 && uc == 1))
    return -64;
  SKIP_LINE(file);

  // %hd (signed short) edge cases
  short ss, ss2;
  matched = fscanf(file, "%hd", &ss);
  if (!(matched == 1 && ss == 0))
    return -65;
  SKIP_LINE(file);

  matched = fscanf(file, "%hd", &ss);
  if (!(matched == 1 && ss == 32767))
    return -66;
  SKIP_LINE(file);

  matched = fscanf(file, "%hd", &ss);
  if (!(matched == 1 && ss == -32768))
    return -67;
  SKIP_LINE(file);

  // Truncation: 32768 wraps to -32768 as signed short
  matched = fscanf(file, "%hd", &ss);
  if (!(matched == 1 && ss == -32768))
    return -68;
  SKIP_LINE(file);

  // Truncation: -32769 wraps to 32767 as signed short
  matched = fscanf(file, "%hd", &ss);
  if (!(matched == 1 && ss == 32767))
    return -69;
  SKIP_LINE(file);

  matched = fscanf(file, "%hd %hd", &ss, &ss2);
  if (!(matched == 2 && ss == -100 && ss2 == 200))
    return -70;
  SKIP_LINE(file);

  // width limits the conversion
  matched = fscanf(file, "%3hd", &ss);
  if (!(matched == 1 && ss == 123))
    return -71;
  SKIP_LINE(file);

  // width counts the sign character
  matched = fscanf(file, "%4hd", &ss);
  if (!(matched == 1 && ss == -123))
    return -72;
  SKIP_LINE(file);

  // %hhd (signed char) edge cases
  signed char sc, sc2;
  matched = fscanf(file, "%hhd", &sc);
  if (!(matched == 1 && sc == 0))
    return -73;
  SKIP_LINE(file);

  matched = fscanf(file, "%hhd", &sc);
  if (!(matched == 1 && sc == 127))
    return -74;
  SKIP_LINE(file);

  matched = fscanf(file, "%hhd", &sc);
  if (!(matched == 1 && sc == -128))
    return -75;
  SKIP_LINE(file);

  // Truncation: 128 wraps to -128 as signed char
  matched = fscanf(file, "%hhd", &sc);
  if (!(matched == 1 && sc == -128))
    return -76;
  SKIP_LINE(file);

  // Truncation: -129 wraps to 127 as signed char
  matched = fscanf(file, "%hhd", &sc);
  if (!(matched == 1 && sc == 127))
    return -77;
  SKIP_LINE(file);

  matched = fscanf(file, "%hhd %hhd", &sc, &sc2);
  if (!(matched == 2 && sc == -10 && sc2 == 20))
    return -78;
  SKIP_LINE(file);

  // width limits the conversion
  matched = fscanf(file, "%2hhd", &sc);
  if (!(matched == 1 && sc == 12))
    return -79;
  SKIP_LINE(file);

  // width counts the sign character
  matched = fscanf(file, "%3hhd", &sc);
  if (!(matched == 1 && sc == -12))
    return -80;
  SKIP_LINE(file);

  fclose(file);
  return 0;
}

int test_CGImage_JPEG() {
  FILE *file = fopen("test_1x1_black_pixel.jpg", "r");
  if (file == NULL) {
    return -1;
  }
  char buf[720];
  memset(buf, '\0', 720);
  size_t read = fread(buf, 1, 720, file);
  fclose(file);
  if (read != 720) {
    return -2;
  }
  CFDataRef dataRef = CFDataCreate(NULL, buf, sizeof(buf));
  if (dataRef == NULL) {
    return -3;
  }
  CGDataProviderRef dataProvider = CGDataProviderCreateWithCFData(dataRef);
  if (dataRef == NULL) {
    return -4;
  }
  CGImageRef imageRef = CGImageCreateWithJPEGDataProvider(
      dataProvider, NULL, 1 /* true */, 0 /* kCGRenderingIntentDefault */);
  if (imageRef == NULL) {
    return -5;
  }
  size_t width = CGImageGetWidth(imageRef);
  size_t height = CGImageGetHeight(imageRef);
  if (!(width == 1 && height == 1)) {
    return -6;
  }
  CFDataRef rawData = CGDataProviderCopyData(CGImageGetDataProvider(imageRef));
  const unsigned char *bytes = CFDataGetBytePtr(rawData);
  // Check that pixel is indeed a RGB black one
  if (!(bytes[0] == 0 && bytes[1] == 0 && bytes[2] == 0)) {
    return -7;
  }
  CFRelease(rawData);
  CFRelease(imageRef);
  CFRelease(dataProvider);
  return 0;
}

// A JPEG file has no alpha channel. cocos2d draws such an image into a bitmap
// without alpha and then uses it as an RGBA texture, so its fourth byte has to
// become opaque.
// https://developer.apple.com/documentation/coregraphics/cgimage/alphainfo
// https://github.com/cocos2d/cocos2d-objc/blob/develop/cocos2d/CCTexture.m
int test_CGImage_without_alpha() {
  CGImageRef image = [[UIImage imageNamed:@"test_1x1_black_pixel.jpg"] CGImage];
  if (!image || CGImageGetAlphaInfo(image) != kCGImageAlphaNoneSkipLast)
    return -1;
  CGImageRef cropped =
      CGImageCreateWithImageInRect(image, CGRectMake(0, 0, 1, 1));
  unsigned alpha_info = CGImageGetAlphaInfo(cropped);
  CGImageRelease(cropped);
  if (alpha_info != kCGImageAlphaNoneSkipLast)
    return -2;

  unsigned infos[] = {kCGImageAlphaNoneSkipLast, kCGImageAlphaPremultipliedLast};
  for (int i = 0; i < 2; i++) {
    unsigned char pixels[8] = {0};
    CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
    CGContextRef context =
        CGBitmapContextCreate(pixels, 2, 1, 8, 8, space, infos[i]);
    CGColorSpaceRelease(space);
    // This only covers the first pixel.
    CGContextDrawImage(context, CGRectMake(0, 0, 1, 1), image);
    CGImageRef result = CGBitmapContextCreateImage(context);
    alpha_info = CGImageGetAlphaInfo(result);
    CGImageRelease(result);
    CGContextRelease(context);
    if (pixels[3] != 255 || pixels[7] != 0)
      return -3;
    if (alpha_info != infos[i])
      return -4;
  }
  return 0;
}

int test_CGImage_grayscale_PNG() {
  // An 8-bit grayscale PNG with two rows of two distinct samples.
  static const unsigned char png[] = {
      0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00,
      0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x02,
      0x00, 0x00, 0x00, 0x02, 0x08, 0x00, 0x00, 0x00, 0x00, 0x57,
      0xdd, 0x52, 0xf8, 0x00, 0x00, 0x00, 0x0e, 0x49, 0x44, 0x41,
      0x54, 0x78, 0x9c, 0x63, 0x60, 0x70, 0x60, 0x68, 0xf8, 0x0f,
      0x00, 0x03, 0x05, 0x01, 0xc0, 0x4e, 0x33, 0x5b, 0xe9, 0x00,
      0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60,
      0x82,
  };
  CFDataRef data = CFDataCreate(NULL, png, sizeof(png));
  CGDataProviderRef provider = CGDataProviderCreateWithCFData(data);
  CGImageRef image = CGImageCreateWithPNGDataProvider(provider, NULL, false, 0);
  CFRelease(provider);
  CFRelease(data);
  if (!image)
    return -1;

  // Check the source layout and that a cropped image keeps it.
  CGImageRef cropped = CGImageCreateWithImageInRect(image, CGRectMake(1, 0, 1, 2));
  CGImageRef images[] = {image, cropped};
  for (int i = 0; i < 2; ++i) {
    CGImageRef current = images[i];
    if (!current || CGImageGetBitsPerPixel(current) != 8 ||
        CGImageGetAlphaInfo(current) != kCGImageAlphaNone ||
        CGColorSpaceGetNumberOfComponents(CGImageGetColorSpace(current)) != 1)
      return -2;
    size_t row = CGImageGetBytesPerRow(current);
    CFDataRef raw = CGDataProviderCopyData(CGImageGetDataProvider(current));
    if (!raw || row < 2 - i || CFDataGetLength(raw) < 2 * row)
      return -3;
    const unsigned char *samples = CFDataGetBytePtr(raw);
    bool valid = i == 0
                     ? samples[0] == 0 && samples[1] == 64 &&
                           samples[row] == 128 && samples[row + 1] == 255
                     : samples[0] == 64 && samples[row] == 255;
    CFRelease(raw);
    if (!valid)
      return -4;
  }
  CGImageRelease(cropped);
  CGImageRelease(image);
  return 0;
}

// Early iPhone OS versions never compared the size of a data provider with the
// image. Apps pass the number of pixels as the number of bytes, for example.
int test_CGImageCreate_short_provider(void) {
  unsigned char *pixels = malloc(4 * 4 * 4);
  int i;
  for (i = 0; i < 4 * 4 * 4; i++)
    pixels[i] = i % 4 == 3 ? 255 : (unsigned char)i;
  CGDataProviderRef provider = CGDataProviderCreateWithData(NULL, pixels, 4 * 4, NULL);
  CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
  CGImageRef image = CGImageCreate(4, 4, 8, 32, 16, space, kCGImageAlphaPremultipliedLast,
                                   provider, NULL, false, 0);
  if (!image)
    return -1;
  unsigned char out[4 * 4 * 4];
  memset(out, 0, sizeof(out));
  CGContextRef context =
      CGBitmapContextCreate(out, 4, 4, 8, 16, space, kCGImageAlphaPremultipliedLast);
  CGContextDrawImage(context, CGRectMake(0, 0, 4, 4), image);
  // The last row is beyond the size that was passed.
  int result = abs(out[60] - 60) <= 1 && abs(out[61] - 61) <= 1 && out[63] == 255 ? 0 : -2;
  CGContextRelease(context);
  CGImageRelease(image);
  CGColorSpaceRelease(space);
  CGDataProviderRelease(provider);
  free(pixels);
  return result;
}

// https://pubs.opengroup.org/onlinepubs/9699919799/functions/asctime.html
int test_ctime_r_asctime_r(void) {
  struct tm parts;
  memset(&parts, 0, sizeof(parts));
  parts.tm_mday = 3;
  parts.tm_mon = 8;
  parts.tm_year = 73;
  parts.tm_wday = 1;
  parts.tm_hour = 1;
  parts.tm_min = 2;
  parts.tm_sec = 9;
  char buffer[32];
  if (asctime_r(&parts, buffer) != buffer ||
      strcmp(buffer, "Mon Sep  3 01:02:09 1973\n") != 0)
    return -1;
  time_t now = 1000000000;
  char expected[32];
  strcpy(expected, asctime(localtime(&now)));
  if (ctime_r(&now, buffer) != buffer || strcmp(buffer, expected) != 0)
    return -2;
  return strcmp(ctime(&now), expected) == 0 ? 0 : -3;
}

// Functions with "Create" in their name return an object that the caller owns,
// so it must outlive the autorelease pool that it was created in.
// https://developer.apple.com/library/archive/documentation/CoreFoundation/Conceptual/CFMemoryMgmt/Concepts/Ownership.html
int test_CFString_create_rule(void) {
  CFStringRef source = CFSTR("a long enough first part,the second part");
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  CFStringRef sub =
      CFStringCreateWithSubstring(NULL, source, CFRangeMake(2, 16));
  CFArrayRef parts =
      CFStringCreateArrayBySeparatingStrings(NULL, source, CFSTR(","));
  CFStringRef joined =
      CFStringCreateByCombiningStrings(NULL, parts, CFSTR(" and "));
  CFStringRef empty = CFStringCreateWithCharacters(NULL, (const UniChar *)L"", 0);
  [pool drain];

  // Reuse the memory of anything that was freed too early.
  NSMutableArray *filler = [NSMutableArray new];
  int i;
  for (i = 0; i < 64; i++) {
    NSObject *object = [NSObject new];
    [filler addObject:object];
    [object release];
  }

  int result = 0;
  if (![(NSString *)sub isEqualToString:@"long enough firs"])
    result = -1;
  else if (CFArrayGetCount(parts) != 2)
    result = -2;
  else if (![(NSString *)joined
               isEqualToString:@"a long enough first part and the second part"])
    result = -3;
  else if (CFStringGetLength(empty) != 0)
    result = -4;
  CFRelease(sub);
  CFRelease(parts);
  CFRelease(joined);
  CFRelease(empty);
  [filler release];
  return result;
}

int test_CFStringFind() {
  CFStringRef a =
      CFStringCreateWithCString(NULL, "/a/b/c/b", kCFStringEncodingASCII);
  CFStringRef b = CFStringCreateWithCString(NULL, "/b", kCFStringEncodingASCII);
  CFStringRef d = CFStringCreateWithCString(NULL, "/d", kCFStringEncodingASCII);
  // 0 for default options
  CFRange r = CFStringFind(a, b, 0);
  if (!(r.location == 2 && r.length == 2)) {
    return -1;
  }
  // 4 for kCFCompareBackwards
  r = CFStringFind(a, b, 4);
  if (!(r.location == 6 && r.length == 2)) {
    return -2;
  }
  // search string in itself
  r = CFStringFind(a, a, 0);
  if (!(r.location == 0 && r.length == 8)) {
    return -3;
  }
  // search string in itself, backwards
  r = CFStringFind(a, a, 4);
  if (!(r.location == 0 && r.length == 8)) {
    return -4;
  }
  // not found case
  r = CFStringFind(a, d, 0);
  if (!(r.location == -1 && r.length == 0)) {
    return -5;
  }
  // 1 for kCFCompareCaseInsensitive
  CFStringRef b2 = CFStringCreateWithCString(NULL, "/B", 0x0600);
  r = CFStringFind(a, b2, 1);
  if (!(r.location == 2 && r.length == 2)) {
    return -6;
  }
  return 0;
}

int test_strcspn() {
  size_t res = strcspn("abcdef", "abcd");
  if (res != 0) {
    return -1;
  }
  res = strcspn("abcdef", "ef");
  if (res != 4) {
    return -2;
  }
  res = strcspn("abcdef", "");
  if (res != 6) {
    return -3;
  }
  return 0;
}

// UE3's texture LOD parser passes a numeric prefix followed by other settings.
// https://github.com/CodeRedModding/UnrealEngine3/blob/main/Development/Src/IPhone/Inc/IPhone.h
// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/wcstol.3.html
int test_wide_numeric_prefixes() {
  const wchar_t *lod = L"4096,LODBias=1,MinMagFilter=aniso";
  wchar_t *end = NULL;
  if (wcstoul(lod, &end, 10) != 4096 || end != lod + 4)
    return -1;
  const wchar_t *signed_value = L"  -12,Next=0";
  if (wcstol(signed_value, &end, 10) != -12 || end != signed_value + 5)
    return -2;
  const wchar_t *hex = L"0x1000,Next=0";
  if (wcstoul(hex, &end, 0) != 4096 || end != hex + 6)
    return -3;
  const wchar_t *octal = L"010,Next=0";
  if (wcstoul(octal, &end, 0) != 8 || end != octal + 3)
    return -4;
  const wchar_t *none = L"  nope";
  if (wcstoul(none, &end, 10) != 0 || end != none)
    return -5;
  if (wcstoul(L"-1,Next=0", NULL, 10) != ULONG_MAX)
    return -6;
  errno = 0;
  const wchar_t *overflow = L"999999999999999999999999,Next=0";
  if (wcstoul(overflow, &end, 10) != ULONG_MAX || errno != ERANGE ||
      *end != L',')
    return -7;
  errno = 0;
  if (wcstol(overflow, NULL, 10) != LONG_MAX || errno != ERANGE)
    return -8;
  errno = 0;
  if (wcstol(L"-999999999999999999999999,x", NULL, 10) != LONG_MIN ||
      errno != ERANGE)
    return -9;
  errno = 0;
  if (wcstoul(lod, &end, 1) != 0 || errno != EINVAL || end != lod)
    return -10;
  const wchar_t *material = L"0.5,Specular=1";
  if (wcstod(material, &end) != 0.5 || end != material + 3)
    return -11;
  if (wcstod(none, &end) != 0.0 || end != none)
    return -12;
  return 0;
}

int test_mbstowcs() {
  wchar_t wbuffer[64];
  char buffer[64];
  size_t res;

  char *test_str = "Hello, World!";
  res = mbstowcs(wbuffer, test_str, 64);
  if (res == (size_t)-1) {
    return -1;
  }

  res = wcstombs(buffer, wbuffer, 64);
  if (res == (size_t)-1) {
    return -2;
  }

  if (strcmp(test_str, buffer) != 0) {
    return -3;
  }

  return 0;
}

// The C++ libraries in old iPhone OS apps import both ordinary and xlocale
// functions. Test the public ABI, size queries, partial conversion and errors.
// https://github.com/apple-oss-distributions/Libc/blob/main/locale/FreeBSD/none.c
int test_c_locale_codecs_and_collation(void) {
  setlocale(LC_ALL, "C");
  mbstate_t state = {0};
  wchar_t wc = 123;
  char byte = '?';
  if (mbrtowc(&wc, "A", 0, &state) != (size_t)-2 || wc != 123)
    return -1;
  if (mbrtowc(&wc, NULL, 0, &state) != 0 || wc != 123)
    return -2;
  if (mbrtowc(&wc, "\xff", 1, &state) != 1 || wc != 255)
    return -3;
  if (wcrtomb(&byte, wc, &state) != 1 || (unsigned char)byte != 255)
    return -4;
  if (mbrlen("A", 1, &state) != 1 || mbrlen("", 1, &state) != 0 ||
      !mbsinit(&state) || !mbsinit(NULL))
    return -5;
  byte = '?';
  errno = 0;
  if (wcrtomb(&byte, 256, &state) != (size_t)-1 || errno != EILSEQ ||
      byte != '?')
    return -6;
  if (wcrtomb(NULL, -1, &state) != 1 || btowc(255) != 255 ||
      btowc(256) != WEOF || wctob(255) != 255 || wctob(256) != EOF)
    return -7;

  const char *narrow = "abc";
  const char *narrowStart = narrow;
  wchar_t wideBuffer[8] = {99, 99, 99, 99, 99, 99, 99, 99};
  if (mbsrtowcs(NULL, &narrow, 0, &state) != 3 || narrow != narrowStart)
    return -8;
  if (mbsrtowcs(wideBuffer, &narrow, 2, &state) != 2 ||
      narrow != narrowStart + 2 || wideBuffer[0] != L'a' ||
      wideBuffer[1] != L'b' || wideBuffer[2] != 99)
    return -9;
  if (mbsrtowcs(wideBuffer + 2, &narrow, 2, &state) != 1 || narrow != NULL ||
      wcscmp(wideBuffer, L"abc") != 0)
    return -10;

  const wchar_t *wide = L"abc";
  const wchar_t *wideStart = wide;
  char narrowBuffer[8] = {'?', '?', '?', '?', '?', '?', '?', '?'};
  if (wcsrtombs(NULL, &wide, 0, &state) != 3 || wide != wideStart)
    return -11;
  if (wcsrtombs(narrowBuffer, &wide, 2, &state) != 2 || wide != wideStart + 2 ||
      narrowBuffer[2] != '?')
    return -12;
  if (wcsrtombs(narrowBuffer + 2, &wide, 2, &state) != 1 || wide != NULL ||
      strcmp(narrowBuffer, "abc") != 0)
    return -13;
  const wchar_t invalid[] = {L'a', 256, 0};
  wide = invalid;
  errno = 0;
  if (wcsrtombs(narrowBuffer, &wide, sizeof(narrowBuffer), &state) !=
          (size_t)-1 ||
      wide != invalid + 1 || errno != EILSEQ)
    return -14;

  if (strcoll("a", "b") >= 0 || strcoll("same", "same") != 0 ||
      wcscoll(L"a", L"b") >= 0 || wcscoll(L"same", L"same") != 0)
    return -15;
  if (strxfrm(NULL, "abc", 0) != 3 || wcsxfrm(NULL, L"abc", 0) != 3)
    return -16;
  if (strxfrm(narrowBuffer, "abc", sizeof(narrowBuffer)) != 3 ||
      strcmp(narrowBuffer, "abc") != 0 || wcsxfrm(wideBuffer, L"abc", 8) != 3 ||
      wcscmp(wideBuffer, L"abc") != 0)
    return -17;
  if (mbstowcs(NULL, "abc", 0) != 3 || wcstombs(NULL, L"abc", 0) != 3)
    return -18;
  const wchar_t extended[] = {255, 0};
  if (wcstombs(narrowBuffer, extended, 2) != 1 ||
      (unsigned char)narrowBuffer[0] != 255 || narrowBuffer[1] != 0)
    return -19;
  errno = 0;
  if (wcstombs(narrowBuffer, invalid, sizeof(narrowBuffer)) != (size_t)-1 ||
      errno != EILSEQ)
    return -20;
  return 0;
}

// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/strftime.3.html
int test_time_format_buffer_limits(void) {
  struct tm tm = {0};
  tm.tm_year = 108;
  char narrow[8];
  wchar_t wide[8];
  memset(narrow, '?', sizeof(narrow));
  if (strftime(narrow, 0, "%Y", &tm) != 0 || narrow[0] != '?')
    return -1;
  if (strftime(narrow, 4, "%Y", &tm) != 0 || narrow[4] != '?')
    return -2;
  if (strftime(narrow, 5, "%Y", &tm) != 4 || strcmp(narrow, "2008") != 0 ||
      narrow[5] != '?')
    return -3;
  wmemset(wide, L'?', 8);
  if (wcsftime(wide, 0, L"%Y", &tm) != 0 || wide[0] != L'?')
    return -4;
  if (wcsftime(wide, 4, L"%Y", &tm) != 0 || wide[4] != L'?')
    return -5;
  if (wcsftime(wide, 5, L"%Y", &tm) != 4 || wcscmp(wide, L"2008") != 0 ||
      wide[5] != L'?')
    return -6;
  return 0;
}

int test_CFMutableString() {
  CFMutableStringRef mut_str = CFStringCreateMutable(NULL, 0);
  CFStringRef fmt = CFStringCreateWithCString(NULL, "%d %.2f", 0x0600);
  CFStringAppendFormat(mut_str, NULL, fmt, -100, 3.14);
  CFStringRef res = CFStringCreateWithCString(NULL, "-100 3.14", 0x0600);
  if (CFStringCompare(mut_str, res, 0) != 0) {
    return -1;
  }
  return 0;
}

int test_fwrite() {
  FILE *some_file = fopen("TestApp", "r");
  size_t res = fwrite(NULL, 1, 1, some_file);
  fclose(some_file);
  if (res != 0) {
    return -1;
  }
  return 0;
}

// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/tmpnam.3.html
int test_tmpnam_buffers(void) {
  char *(*generate)(char *) = dlsym(RTLD_DEFAULT, "tmpnam");
  char path[L_tmpnam];
  if (!generate || generate(path) != path || !path[0])
    return -1;
  if (access(path, F_OK) == 0 || errno != ENOENT)
    return -2;
  char *shared = generate(NULL);
  if (!shared || !*shared || !strcmp(shared, path))
    return -3;
  if (generate(NULL) != shared)
    return -4;
  return 0;
}

int test_tmpfile() {
  FILE *file = tmpfile();
  if (file == NULL)
    return -1;

  const char contents[] = "temporary data";
  if (fwrite(contents, 1, sizeof(contents), file) != sizeof(contents)) {
    fclose(file);
    return -2;
  }
  rewind(file);

  char read_back[sizeof(contents)] = {0};
  if (fread(read_back, 1, sizeof(read_back), file) != sizeof(read_back)) {
    fclose(file);
    return -3;
  }
  if (memcmp(contents, read_back, sizeof(contents)) != 0) {
    fclose(file);
    return -4;
  }
  return fclose(file) == 0 ? 0 : -5;
}

// === flockfile / funlockfile tests ===

int test_flockfile_basic() {
  FILE *file = fopen("TestApp", "r");
  if (file == NULL)
    return -1;

  flockfile(file);
  funlockfile(file);

  fclose(file);
  return 0;
}

// flockfile is required to be recursive: the same thread may acquire the
// lock multiple times and must release it the same number of times.
int test_flockfile_recursive() {
  FILE *file = fopen("TestApp", "r");
  if (file == NULL)
    return -1;

  flockfile(file);
  flockfile(file);
  flockfile(file);
  funlockfile(file);
  funlockfile(file);
  funlockfile(file);

  // After unlocking the matching number of times, the stream must be
  // available again, so ftrylockfile must succeed.
  if (ftrylockfile(file) != 0) {
    fclose(file);
    return -2;
  }
  funlockfile(file);

  fclose(file);
  return 0;
}

int test_ftrylockfile_unlocked() {
  FILE *file = fopen("TestApp", "r");
  if (file == NULL)
    return -1;

  if (ftrylockfile(file) != 0) {
    fclose(file);
    return -2;
  }
  funlockfile(file);

  fclose(file);
  return 0;
}

struct ftrylockfile_args {
  FILE *file;
  int result;
};

void *ftrylockfile_other_thread(void *arg) {
  struct ftrylockfile_args *a = arg;
  a->result = ftrylockfile(a->file);
  // If we somehow obtained the lock (we shouldn't), release it so the
  // main thread is not left blocked.
  if (a->result == 0)
    funlockfile(a->file);
  return NULL;
}

// When a stream is locked by one thread, ftrylockfile from another thread
// must fail (return non-zero).
int test_ftrylockfile_locked_by_other_thread() {
  FILE *file = fopen("TestApp", "r");
  if (file == NULL)
    return -1;

  flockfile(file);

  struct ftrylockfile_args args = {file, -1};
  pthread_t p;
  if (pthread_create(&p, NULL, ftrylockfile_other_thread, &args) != 0) {
    funlockfile(file);
    fclose(file);
    return -2;
  }
  if (pthread_join(p, NULL) != 0) {
    funlockfile(file);
    fclose(file);
    return -3;
  }

  funlockfile(file);
  fclose(file);

  if (args.result == 0)
    return -4;
  return 0;
}

struct flockfile_blocking_args {
  FILE *file;
  pthread_mutex_t *mu;
  pthread_cond_t *cv;
  int *started;
  int *acquired;
};

void *flockfile_blocking_thread(void *arg) {
  struct flockfile_blocking_args *a = arg;

  // Announce that we are about to attempt flockfile, so the main thread
  // does not have to rely on a sleep to know we have made progress.
  pthread_mutex_lock(a->mu);
  *(a->started) = 1;
  pthread_cond_signal(a->cv);
  pthread_mutex_unlock(a->mu);

  // This call must block until the main thread releases the stream lock.
  flockfile(a->file);

  pthread_mutex_lock(a->mu);
  *(a->acquired) = 1;
  pthread_cond_signal(a->cv);
  pthread_mutex_unlock(a->mu);

  funlockfile(a->file);
  return NULL;
}

// flockfile must block another thread until the lock is released by the
// thread that currently owns it.
int test_flockfile_blocks_other_thread() {
  FILE *file = fopen("TestApp", "r");
  if (file == NULL)
    return -1;

  pthread_mutex_t mu;
  if (pthread_mutex_init(&mu, NULL) != 0) {
    fclose(file);
    return -2;
  }
  pthread_cond_t cv;
  if (pthread_cond_init(&cv, NULL) != 0) {
    pthread_mutex_destroy(&mu);
    fclose(file);
    return -3;
  }

  int started = 0;
  int acquired = 0;
  struct flockfile_blocking_args args = {file, &mu, &cv, &started, &acquired};

  flockfile(file);

  pthread_t p;
  if (pthread_create(&p, NULL, flockfile_blocking_thread, &args) != 0) {
    funlockfile(file);
    pthread_cond_destroy(&cv);
    pthread_mutex_destroy(&mu);
    fclose(file);
    return -4;
  }

  // Wait until the worker thread has reached the point right before
  // flockfile, then yield so the scheduler can run it into the blocking
  // call.
  pthread_mutex_lock(&mu);
  while (!started)
    pthread_cond_wait(&cv, &mu);
  pthread_mutex_unlock(&mu);
  sched_yield();

  pthread_mutex_lock(&mu);
  int acquired_before_unlock = acquired;
  pthread_mutex_unlock(&mu);

  funlockfile(file);

  // Once we have released the stream lock, the worker must eventually be
  // able to acquire it. Wait for that signal rather than for thread join
  // so that a hang in flockfile is attributed to this assertion.
  pthread_mutex_lock(&mu);
  while (!acquired)
    pthread_cond_wait(&cv, &mu);
  pthread_mutex_unlock(&mu);

  if (pthread_join(p, NULL) != 0) {
    pthread_cond_destroy(&cv);
    pthread_mutex_destroy(&mu);
    fclose(file);
    return -5;
  }

  pthread_cond_destroy(&cv);
  pthread_mutex_destroy(&mu);
  fclose(file);

  if (acquired_before_unlock != 0)
    return -6;
  if (acquired != 1)
    return -7;
  return 0;
}

// flockfile is most commonly used to make a sequence of stdio calls atomic
// from the perspective of other threads. Verify that the main stdio entry
// points work normally while the current thread holds the stream lock.
int test_flockfile_io_while_locked() {
  FILE *file = fopen("TestApp", "r");
  if (file == NULL)
    return -1;

  flockfile(file);

  // ftello must succeed and report the initial position.
  if (ftello(file) != 0) {
    funlockfile(file);
    fclose(file);
    return -2;
  }

  // fread must succeed and advance the position.
  char buf[8];
  size_t n = fread(buf, 1, sizeof(buf), file);
  if (n != sizeof(buf)) {
    funlockfile(file);
    fclose(file);
    return -3;
  }
  if (ftello(file) != (off_t)sizeof(buf)) {
    funlockfile(file);
    fclose(file);
    return -4;
  }

  // fseeko must succeed and reset the position.
  if (fseeko(file, 0, SEEK_SET) != 0) {
    funlockfile(file);
    fclose(file);
    return -5;
  }
  if (ftello(file) != 0) {
    funlockfile(file);
    fclose(file);
    return -6;
  }

  // feof / clearerr / fflush / fileno must not abort while the lock is
  // held by the calling thread.
  (void)feof(file);
  clearerr(file);
  (void)fflush(file);
  if (fileno(file) < 0) {
    funlockfile(file);
    fclose(file);
    return -7;
  }

  funlockfile(file);
  fclose(file);
  return 0;
}

// === end flockfile / funlockfile tests ===

int test_open() {
  int fd;
  // Test opening directories
  fd = open("/usr", O_RDONLY);
  if (fd == -1) {
    return -1;
  }
  close(fd);

  fd = open("/usr", O_WRONLY);
  if (fd != -1) {
    close(fd);
    return -2;
  }

  fd = open("/usr", O_RDWR);
  if (fd != -1) {
    close(fd);
    return -3;
  }

  // Creating a file over a directory must fail, without modifying it.
  // https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/open.2.html
  errno = 0;
  fd = open("/usr", O_WRONLY | O_CREAT | O_TRUNC, 0600);
  if (fd != -1 || errno != EISDIR) {
    if (fd != -1)
      close(fd);
    return -4;
  }

  return 0;
}

int test_close() {
  if (close(0) != 0)
    return -1;
  if (close(-1) == 0)
    return -2;
  if (close(1000) == 0)
    return -3;
  return 0;
}

int test_CFMutableDictionary_NullCallbacks() {
  CFMutableDictionaryRef dict = CFDictionaryCreateMutable(NULL, 0, NULL, NULL);
  if (dict == NULL) {
    return -1;
  }

  const char *key = "Key";
  const char *value = "Value";
  CFDictionaryAddValue(dict, key, value);
  const void *retrievedValue = CFDictionaryGetValue(dict, key);
  if (retrievedValue != value) {
    CFRelease(dict);
    return -2;
  }

  const char *valueNew = "NewValue";
  CFDictionaryAddValue(dict, key, valueNew);
  retrievedValue = CFDictionaryGetValue(dict, key);
  if (retrievedValue != value) {
    CFRelease(dict);
    return -3;
  }

  CFDictionarySetValue(dict, key, NULL);
  retrievedValue = CFDictionaryGetValue(dict, key);
  if (retrievedValue != NULL) {
    CFRelease(dict);
    return -4;
  }

  CFDictionarySetValue(dict, key, valueNew);
  retrievedValue = CFDictionaryGetValue(dict, key);
  if (retrievedValue != valueNew) {
    CFRelease(dict);
    return -5;
  }

  CFDictionaryRemoveValue(dict, key);
  retrievedValue = CFDictionaryGetValue(dict, key);
  if (retrievedValue != NULL) {
    CFRelease(dict);
    return -6;
  }

  CFDictionaryAddValue(dict, key, value);
  retrievedValue = CFDictionaryGetValue(dict, key);
  if (retrievedValue != value) {
    CFRelease(dict);
    return -7;
  }

  CFIndex count = CFDictionaryGetCount(dict);
  if (count != 1) {
    CFRelease(dict);
    return -8;
  }

  const void **keys = malloc(sizeof(char *) * count);
  const void **values = malloc(sizeof(char *) * count);
  CFDictionaryGetKeysAndValues(dict, keys, values);
  if (keys[0] != key || values[0] != value) {
    free(keys);
    free(values);
    CFRelease(dict);
    return -9;
  }
  free(keys);
  free(values);

  CFDictionaryRemoveAllValues(dict);
  count = CFDictionaryGetCount(dict);
  if (count != 0) {
    CFRelease(dict);
    return -10;
  }

  count = CFDictionaryGetCount(dict);
  if (count != 0) {
    CFRelease(dict);
    return -11;
  }

  CFRelease(dict);
  return 0;
}

// Counters for checking key/value callbacks
static int keyRetainCount = 0;
static int keyReleaseCount = 0;
static int keyEqualCount = 0;
static int keyHashCount = 0;
static int valueRetainCount = 0;
static int valueReleaseCount = 0;
static int valueEqualCount = 0;

// Custom CFDictionary key/value callbacks
const void *TestKeyRetain(CFAllocatorRef allocator, const void *value) {
  keyRetainCount++;
  if (value == NULL) {
    return NULL;
  }
  return strdup((const char *)value);
}
void TestKeyRelease(CFAllocatorRef allocator, const void *value) {
  keyReleaseCount++;
  if (value == NULL) {
    return;
  }
  free((void *)value);
}
Boolean TestKeyEqual(const void *value1, const void *value2) {
  keyEqualCount++;
  if (value1 == value2) {
    return 1;
  }
  if (value1 == NULL || value2 == NULL) {
    return 0;
  }
  return strcmp((const char *)value1, (const char *)value2) == 0;
}
CFHashCode TestKeyHash(const void *value) {
  keyHashCount++;
  return (value == NULL) ? 0 : 5;
}
const void *TestValueRetain(CFAllocatorRef allocator, const void *value) {
  valueRetainCount++;
  return (value == NULL) ? NULL : strdup((const char *)value);
}
void TestValueRelease(CFAllocatorRef allocator, const void *value) {
  valueReleaseCount++;
  if (value == NULL) {
    return;
  }
  free((void *)value);
}
Boolean TestValueEqual(const void *value1, const void *value2) {
  valueEqualCount++;
  if (value1 == value2) {
    return 1;
  }
  if (value1 == NULL || value2 == NULL) {
    return 0;
  }
  return strcmp((const char *)value1, (const char *)value2) == 0;
}
CFDictionaryKeyCallBacks testKeyCallBacks = {0, // version
                                             TestKeyRetain,
                                             TestKeyRelease,
                                             NULL,
                                             TestKeyEqual,
                                             TestKeyHash};
CFDictionaryValueCallBacks testValueCallBacks = {
    0, // version
    TestValueRetain, TestValueRelease, NULL, TestValueEqual};

int test_CFMutableDictionary_CustomCallbacks_PrimitiveTypes() {
  // Reset counters
  keyRetainCount = keyReleaseCount = keyEqualCount = keyHashCount = 0;
  valueRetainCount = valueReleaseCount = valueEqualCount = 0;

  CFMutableDictionaryRef dict = CFDictionaryCreateMutable(
      NULL, 0, &testKeyCallBacks, &testValueCallBacks);
  if (dict == NULL) {
    return -1;
  }

  CFIndex count = CFDictionaryGetCount(dict);
  if (count != 0) {
    CFRelease(dict);
    return -2;
  }

  const char *key = "Key";
  const char *value = "Value";
  CFDictionaryAddValue(dict, key, value);

  // Hash key function should be called at least once
  if (keyRetainCount != 1 || keyHashCount < 1 || valueRetainCount != 1) {
    CFRelease(dict);
    return -3;
  }

  count = CFDictionaryGetCount(dict);
  if (count != 1) {
    CFRelease(dict);
    return -4;
  }

  const void *retrievedValue = CFDictionaryGetValue(dict, key);
  if (retrievedValue == NULL) {
    CFRelease(dict);
    return -5;
  }
  if (strcmp((const char *)retrievedValue, value) != 0) {
    CFRelease(dict);
    return -6;
  }
  if (keyEqualCount < 1) {
    CFRelease(dict);
    return -7;
  }

  const char *valueNew = "NewValue";
  CFDictionaryAddValue(dict, key, valueNew);
  // The key already exists, so the value should not be added
  if (keyRetainCount != 1 || valueRetainCount != 1) {
    CFRelease(dict);
    return -8;
  }

  count = CFDictionaryGetCount(dict);
  if (count != 1) {
    CFRelease(dict);
    return -9;
  }

  retrievedValue = CFDictionaryGetValue(dict, key);
  if (strcmp((const char *)retrievedValue, value) != 0) {
    CFRelease(dict);
    return -10;
  }

  CFDictionarySetValue(dict, key, NULL);
  if (valueReleaseCount != 1 || valueRetainCount != 2) {
    CFRelease(dict);
    return -11;
  }

  // Check that count is 1 after setting value to NULL
  // (NULL is a valid value for CFDictionary!)
  count = CFDictionaryGetCount(dict);
  if (count != 1) {
    CFRelease(dict);
    return -12;
  }

  retrievedValue = CFDictionaryGetValue(dict, key);
  if (retrievedValue != NULL) {
    CFRelease(dict);
    return -13;
  }
  if (keyReleaseCount != 1 || valueReleaseCount != 1) {
    CFRelease(dict);
    return -14;
  }

  CFDictionarySetValue(dict, key, valueNew);
  if (keyReleaseCount != 2 || valueReleaseCount != 2) {
    CFRelease(dict);
    return -15;
  }
  if (valueRetainCount != 3) {
    CFRelease(dict);
    return -16;
  }

  count = CFDictionaryGetCount(dict);
  if (count != 1) {
    CFRelease(dict);
    return -17;
  }

  retrievedValue = CFDictionaryGetValue(dict, key);
  if (retrievedValue == NULL ||
      strcmp((const char *)retrievedValue, valueNew) != 0) {
    CFRelease(dict);
    return -18;
  }
  if (keyReleaseCount != 2 || valueReleaseCount != 2) {
    CFRelease(dict);
    return -19;
  }

  CFDictionaryRemoveValue(dict, key);
  if (keyReleaseCount != 3 || valueReleaseCount != 3) {
    CFRelease(dict);
    return -20;
  }

  count = CFDictionaryGetCount(dict);
  if (count != 0) {
    CFRelease(dict);
    return -21;
  }

  retrievedValue = CFDictionaryGetValue(dict, key);
  if (retrievedValue != NULL) {
    CFRelease(dict);
    return -22;
  }
  if (keyRetainCount != 3 || valueRetainCount != 3) {
    CFRelease(dict);
    return -23;
  }

  CFDictionaryAddValue(dict, key, value);
  if (keyRetainCount != 4 || valueRetainCount != 4) {
    CFRelease(dict);
    return -24;
  }

  count = CFDictionaryGetCount(dict);
  if (count != 1) {
    CFRelease(dict);
    return -25;
  }

  retrievedValue = CFDictionaryGetValue(dict, key);
  if (retrievedValue == NULL ||
      strcmp((const char *)retrievedValue, value) != 0) {
    CFRelease(dict);
    return -26;
  }

  count = CFDictionaryGetCount(dict);
  if (count != 1) {
    CFRelease(dict);
    return -27;
  }

  const void **keys = malloc(sizeof(void *) * count);
  const void **values = malloc(sizeof(void *) * count);
  CFDictionaryGetKeysAndValues(dict, keys, values);
  if (strcmp((const char *)keys[0], key) != 0 ||
      strcmp((const char *)values[0], value) != 0) {
    free(keys);
    free(values);
    CFRelease(dict);
    return -28;
  }
  free(keys);
  free(values);
  if (keyReleaseCount != 3 || valueReleaseCount != 3) {
    CFRelease(dict);
    return -29;
  }

  CFDictionaryRemoveAllValues(dict);
  if (keyReleaseCount != 4 || valueReleaseCount != 4) {
    CFRelease(dict);
    return -30;
  }

  count = CFDictionaryGetCount(dict);
  if (count != 0) {
    CFRelease(dict);
    return -31;
  }

  // Check that value equality callback was not called (based on macOS behavior)
  if (valueEqualCount != 0) {
    CFRelease(dict);
    return -32;
  }

  CFRelease(dict);
  return 0;
}

// Counters for retain and release.
//
// We couldn't relay on the retainCounts of the objects directly
// as Objective-C retainCount method is meant to be for debug
// purposes only and modern versions are using tagged pointers anyway,
// thus return value of this method can be meaningless.
// Instead, we hook counter to the retain/release callbacks
// and check for changes in deltas
// (because actual counts could be different between implementations).
static int retainCount = 0;
static int releaseCount = 0;

// Callbacks similar to kCFTypeDictionaryKeyCallBacks and
// kCFTypeDictionaryValueCallBacks
const void *CFRetainWrapper(CFAllocatorRef allocator, const void *value) {
  retainCount++;
  return CFRetain(value);
}

void CFReleaseWrapper(CFAllocatorRef allocator, const void *value) {
  releaseCount++;
  CFRelease(value);
}
CFHashCode CFHashWrapper(const void *value) { return CFHash(value); }
Boolean CFEqualWrapper(const void *value1, const void *value2) {
  return CFEqual(value1, value2);
}
CFDictionaryKeyCallBacks testDefaultKeyCallBacks = {
    0, // version
    CFRetainWrapper,
    CFReleaseWrapper,
    NULL, // stub of CFCopyDescription
    CFEqualWrapper,
    CFHashWrapper};
CFDictionaryValueCallBacks testDefaultValueCallBacks = {
    0, // version
    CFRetainWrapper, CFReleaseWrapper,
    NULL, // stub of CFCopyDescription
    CFEqualWrapper};

int test_CFMutableDictionary_CustomCallbacks_CFTypes() {
  // Reset counters
  retainCount = 0;
  releaseCount = 0;

  CFMutableDictionaryRef dict = CFDictionaryCreateMutable(
      NULL, 0, &testDefaultKeyCallBacks, &testDefaultValueCallBacks);
  if (dict == NULL) {
    return -1;
  }

  CFStringRef key =
      CFStringCreateWithCString(NULL, "Key", kCFStringEncodingASCII);
  CFStringRef value =
      CFStringCreateWithCString(NULL, "Value", kCFStringEncodingASCII);
  if (key == NULL || value == NULL) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(dict);
    return -2;
  }

  // Create copies to be stored in the dictionary
  CFStringRef key1 =
      CFStringCreateWithCString(NULL, "Key", kCFStringEncodingASCII);
  CFStringRef value1 =
      CFStringCreateWithCString(NULL, "Value", kCFStringEncodingASCII);

  int retainCountBefore = retainCount;
  int releaseCountBefore = releaseCount;

  CFDictionaryAddValue(dict, key1, value1);

  int deltaRetain = retainCount - retainCountBefore;
  int deltaRelease = releaseCount - releaseCountBefore;
  // For the purpose of this test, we only care about delta between
  // retain and release counts, e.g. receiving 1 retain and 1 release
  // has the same net effect as receiving 2 retains and 2 releases,
  // as delta for both of them is 0
  int globalDelta = deltaRetain - deltaRelease;

  if (globalDelta != 2) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(key1);
    CFRelease(value1);
    CFRelease(dict);
    return -3;
  }

  // Release key1 and value1 since the dictionary has retained them
  CFRelease(key1);
  CFRelease(value1);

  const void *retrievedValue = CFDictionaryGetValue(dict, key);
  if (retrievedValue == NULL) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(dict);
    return -4;
  }
  if (!CFEqual((CFStringRef)retrievedValue, value)) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(dict);
    return -5;
  }

  CFStringRef valueNew =
      CFStringCreateWithCString(NULL, "NewValue", kCFStringEncodingASCII);
  if (valueNew == NULL) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(dict);
    return -6;
  }

  retainCountBefore = retainCount;
  releaseCountBefore = releaseCount;

  CFDictionaryAddValue(dict, key, valueNew);

  // Since the key already exists, the new value should not be added
  deltaRetain = retainCount - retainCountBefore;
  deltaRelease = releaseCount - releaseCountBefore;
  globalDelta = deltaRetain - deltaRelease;

  if (globalDelta != 0) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(valueNew);
    CFRelease(dict);
    return -7;
  }

  retrievedValue = CFDictionaryGetValue(dict, key);
  if (!CFEqual((CFStringRef)retrievedValue, value)) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(valueNew);
    CFRelease(dict);
    return -8;
  }

  retainCountBefore = retainCount;
  releaseCountBefore = releaseCount;

  CFDictionarySetValue(dict, key, valueNew);

  deltaRetain = retainCount - retainCountBefore;
  deltaRelease = releaseCount - releaseCountBefore;
  globalDelta = deltaRetain - deltaRelease;

  if (globalDelta != 0) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(valueNew);
    CFRelease(dict);
    return -9;
  }

  retrievedValue = CFDictionaryGetValue(dict, key);
  if (!CFEqual((CFStringRef)retrievedValue, valueNew)) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(valueNew);
    CFRelease(dict);
    return -10;
  }

  retainCountBefore = retainCount;
  releaseCountBefore = releaseCount;

  CFDictionaryRemoveValue(dict, key);

  deltaRetain = retainCount - retainCountBefore;
  deltaRelease = releaseCount - releaseCountBefore;
  // The dictionary should release the key and value
  // So delta should be -2
  globalDelta = deltaRetain - deltaRelease;

  if (globalDelta != -2) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(valueNew);
    CFRelease(dict);
    return -11;
  }

  retrievedValue = CFDictionaryGetValue(dict, key);
  if (retrievedValue != NULL) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(valueNew);
    CFRelease(dict);
    return -12;
  }

  retainCountBefore = retainCount;
  releaseCountBefore = releaseCount;

  CFDictionaryAddValue(dict, key, value);

  deltaRetain = retainCount - retainCountBefore;
  deltaRelease = releaseCount - releaseCountBefore;
  // The dictionary should retain the key and value
  // So delta should be +2
  globalDelta = deltaRetain - deltaRelease;

  if (globalDelta != 2) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(valueNew);
    CFRelease(dict);
    return -13;
  }

  retrievedValue = CFDictionaryGetValue(dict, key);
  if (!CFEqual((CFStringRef)retrievedValue, value)) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(valueNew);
    CFRelease(dict);
    return -14;
  }

  CFIndex count = CFDictionaryGetCount(dict);
  if (count != 1) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(valueNew);
    CFRelease(dict);
    return -15;
  }

  const void **keys = malloc(sizeof(void *) * count);
  const void **values = malloc(sizeof(void *) * count);
  if (keys == NULL || values == NULL) {
    free(keys);
    free(values);
    CFRelease(key);
    CFRelease(value);
    CFRelease(valueNew);
    CFRelease(dict);
    return -16;
  }
  CFDictionaryGetKeysAndValues(dict, keys, values);

  if (!CFEqual((CFStringRef)keys[0], key) ||
      !CFEqual((CFStringRef)values[0], value)) {
    free(keys);
    free(values);
    CFRelease(key);
    CFRelease(value);
    CFRelease(valueNew);
    CFRelease(dict);
    return -17;
  }
  free(keys);
  free(values);

  retainCountBefore = retainCount;
  releaseCountBefore = releaseCount;

  CFDictionaryRemoveAllValues(dict);

  deltaRetain = retainCount - retainCountBefore;
  deltaRelease = releaseCount - releaseCountBefore;
  // The dictionary should release the key and value
  // So delta should be -2
  globalDelta = deltaRetain - deltaRelease;

  if (globalDelta != -2) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(valueNew);
    CFRelease(dict);
    return -18;
  }

  count = CFDictionaryGetCount(dict);
  if (count != 0) {
    CFRelease(key);
    CFRelease(value);
    CFRelease(valueNew);
    CFRelease(dict);
    return -19;
  }

  CFRelease(key);
  CFRelease(value);
  CFRelease(valueNew);
  CFRelease(dict);

  return 0;
}

int test_lrint() {
  struct {
    double input;
    long int expected;
  } test_cases[] = {
      {0.0, 0L},
      {0.5, 0L},
      {1.0, 1L},
      {1.5, 2L},
      {2.0, 2L},
      {2.5, 2L},
      {3.0, 3L},
      {3.5, 4L},
      {4.5, 4L},
      {5.5, 6L},
      {-0.0, 0L},
      {-0.5, 0L},
      {-1.0, -1L},
      {-1.5, -2L},
      {-2.0, -2L},
      {-2.5, -2L},
      {-3.0, -3L},
      {-3.5, -4L},
      {-4.5, -4L},
      {-5.5, -6L},
      {1.4999999999, 1L},
      {1.5000000001, 2L},
      {-1.4999999999, -1L},
      {-1.5000000001, -2L},
      // Around INT_MAX
      {2147483647.0, 2147483647L},
      {2147483646.5, 2147483646L},
      {2147483647.4, 2147483647L},
      // Around INT_MIN
      {-2147483648.0, -2147483648L},
      {-2147483648.5, -2147483648L},
      {-2147483647.5, -2147483648L},
  };
  int num_tests = sizeof(test_cases) / sizeof(test_cases[0]);
  for (int i = 0; i < num_tests; i++) {
    double input = test_cases[i].input;
    long int expected = test_cases[i].expected;
    long int result = lrint(input);
    if (result != expected) {
      return -(i + 1);
    }
  }

  struct {
    float input;
    long int expected;
  } test_cases_f[] = {
      {0.0f, 0L},
      {0.5f, 0L},
      {1.0f, 1L},
      {1.5f, 2L},
      {2.0f, 2L},
      {2.5f, 2L},
      {3.0f, 3L},
      {3.5f, 4L},
      {4.5f, 4L},
      {5.5f, 6L},
      {-0.0f, 0L},
      {-0.5f, 0L},
      {-1.0f, -1L},
      {-1.5f, -2L},
      {-2.0f, -2L},
      {-2.5f, -2L},
      {-3.0f, -3L},
      {-3.5f, -4L},
      {-4.5f, -4L},
      {-5.5f, -6L},
      {1.4999999f, 1L},
      {1.5000001f, 2L},
      {-1.4999999f, -1L},
      {-1.5000001f, -2L},
#ifdef DEFINE_ME_WHEN_BUILDING_ON_MACOS
      // on macOS `long int` is 8 bytes
      {2147483648.0f, 2147483648L},
#else
      {2147483648.0f, 2147483647L}
#endif
  };
  int num_tests_f = sizeof(test_cases_f) / sizeof(test_cases_f[0]);
  for (int i = 0; i < num_tests_f; i++) {
    float input = test_cases_f[i].input;
    long int expected = test_cases_f[i].expected;
    long int result = lrintf(input);
    if (result != expected) {
      return -(num_tests + i + 1);
    }
  }

  return 0;
}

int test_fesetround() {
  int default_rounding = fegetround();
  if (default_rounding != FE_TONEAREST) {
    return -1;
  }
  if (lrint(+11.5) != +12.0 || lrint(+12.5) != +12.0 || lrint(-11.5) != -12.0) {
    return -2;
  }
  int res = fesetround(FE_TOWARDZERO);
  if (res != 0) {
    return -3;
  }
  if (lrint(+11.5) != +11.0 || lrint(+12.5) != +12.0 || lrint(-11.5) != -11.0) {
    return -4;
  }
  res = fesetround(default_rounding);
  if (res != 0) {
    return -5;
  }
  return 0;
}

int test_ldexp() {
  struct {
    double x;
    int n;
    double expected;
  } test_cases[] = {
      {0.0, 5, 0.0},  {-0.0, -3, -0.0}, {1.0, 0, 1.0},   {1.0, 1, 2.0},
      {1.0, -1, 0.5}, {2.5, 3, 20.0},   {3.0, -2, 0.75},
  };
  int num_tests = sizeof(test_cases) / sizeof(test_cases[0]);
  for (int i = 0; i < num_tests; i++) {
    double x = test_cases[i].x;
    int n = test_cases[i].n;
    double expected = test_cases[i].expected;
    double result = ldexp(x, n);

    if (expected != result) {
      return -(i + 1);
    }
  }

  struct {
    float x;
    int n;
    float expected;
  } test_cases_f[] = {
      {0.0f, 5, 0.0f},  {-0.0f, -3, -0.0f}, {1.0f, 0, 1.0f},   {1.0f, 1, 2.0f},
      {1.0f, -1, 0.5f}, {2.5f, 3, 20.0f},   {3.0f, -2, 0.75f},
  };
  int num_tests_f = sizeof(test_cases_f) / sizeof(test_cases_f[0]);
  for (int i = 0; i < num_tests_f; i++) {
    float x = test_cases_f[i].x;
    int n = test_cases_f[i].n;
    float expected = test_cases_f[i].expected;
    float result = ldexpf(x, n);

    if (expected != result) {
      return -(num_tests + i + 1);
    }
  }

  return 0;
}

// Just for readability, similar to _CTYPE_* constants
#define MASK_RUNE_ALPHA 0x00100L
#define MASK_RUNE_CONTROL 0x00200L
#define MASK_RUNE_DIGIT 0x00400L
#define MASK_RUNE_GRAPH 0x00800L
#define MASK_RUNE_LOWER 0x01000L
#define MASK_RUNE_PUNCT 0x02000L
#define MASK_RUNE_SPACE 0x04000L
#define MASK_RUNE_UPPER 0x08000L
#define MASK_RUNE_XDIGIT 0x10000L
#define MASK_RUNE_BLANK 0x20000L
#define MASK_RUNE_PRINT 0x40000L

int test_maskrune() {
  struct {
    char c;
    unsigned long mask;
    int expected;
  } test_cases[] = {
      {'A', MASK_RUNE_ALPHA, 256},    {'A', MASK_RUNE_UPPER, 32768},
      {'A', MASK_RUNE_GRAPH, 2048},   {'A', MASK_RUNE_LOWER, 0},

      {'z', MASK_RUNE_ALPHA, 256},    {'z', MASK_RUNE_LOWER, 4096},
      {'z', MASK_RUNE_GRAPH, 2048},   {'z', MASK_RUNE_UPPER, 0},

      {'5', MASK_RUNE_DIGIT, 1024},   {'5', MASK_RUNE_XDIGIT, 65536},
      {'5', MASK_RUNE_ALPHA, 0},

      {'?', MASK_RUNE_PUNCT, 8192},   {'?', MASK_RUNE_GRAPH, 2048},
      {'?', MASK_RUNE_PRINT, 262144}, {'?', MASK_RUNE_ALPHA, 0},

      {' ', MASK_RUNE_SPACE, 16384},  {' ', MASK_RUNE_BLANK, 131072},
      {' ', MASK_RUNE_PRINT, 262144}, {' ', MASK_RUNE_GRAPH, 0},

      {'\n', MASK_RUNE_CONTROL, 512}, {'\n', MASK_RUNE_PRINT, 0},
      {'\n', MASK_RUNE_GRAPH, 0},

      {'F', MASK_RUNE_XDIGIT, 65536}, {'G', MASK_RUNE_XDIGIT, 0},
  };

  int num_tests = sizeof(test_cases) / sizeof(test_cases[0]);
  for (int i = 0; i < num_tests; i++) {
    char c = test_cases[i].c;
    unsigned long mask = test_cases[i].mask;
    int expected = test_cases[i].expected;
    int result = __maskrune(c, mask);

    if (expected != result) {
      return -(i + 1);
    }
  }
  return 0;
}

int test_frexpf(void) {
  int exp_val;
  float m;

  /* Test 1: 8.0f = 0.5 * 2^4 */
  m = frexpf(8.0f, &exp_val);
  if (m != 0.5f || exp_val != 4)
    return -1;

  /* Test 2: 4.0f = 0.5 * 2^3 */
  m = frexpf(4.0f, &exp_val);
  if (m != 0.5f || exp_val != 3)
    return -2;

  /* Test 3: 0.75f is already normalized: 0.75f * 2^0 = 0.75f */
  m = frexpf(0.75f, &exp_val);
  if (m != 0.75f || exp_val != 0)
    return -3;

  /* Test 4: 1.0f = 0.5 * 2^1 */
  m = frexpf(1.0f, &exp_val);
  if (m != 0.5f || exp_val != 1)
    return -4;

  /* Test 5: 0.125f = 0.5 * 2^-2 */
  m = frexpf(0.125f, &exp_val);
  if (m != 0.5f || exp_val != -2)
    return -5;

  /* Test 6: 0.0f should return 0.0f and exponent 0 */
  m = frexpf(0.0f, &exp_val);
  if (m != 0.0f || exp_val != 0)
    return -6;

  /* Test 7: Negative value, -8.0f = -0.5 * 2^4 */
  m = frexpf(-8.0f, &exp_val);
  if (m != -0.5f || exp_val != 4)
    return -7;

  /* Test 8: -0.0f should be preserved (check with signbit) */
  m = frexpf(-0.0f, &exp_val);
  if (m != 0.0f || exp_val != 0)
    return -8;

  return 0;
}

int test_frexp() {
  double value, frac;
  int exp;

  // Test 1: 0.0 -> should return 0.0 and exponent 0.
  value = 0.0;
  frac = frexp(value, &exp);
  if (frac != 0.0 || exp != 0) {
    return -1;
  }

  // Test 2: 8.0 -> 8.0 = 0.5 * 2^4, so fraction 0.5 and exponent 4.
  value = 8.0;
  frac = frexp(value, &exp);
  if (frac != 0.5 || exp != 4) {
    return -2;
  }

  // Test 3: 0.75 -> already normalized, should return 0.75 and exponent 0.
  value = 0.75;
  frac = frexp(value, &exp);
  if (frac != 0.75 || exp != 0) {
    return -3;
  }

  // Test 4: -4.0 -> -4.0 = -0.5 * 2^3, so fraction -0.5 and exponent 3.
  value = -4.0;
  frac = frexp(value, &exp);
  if (frac != -0.5 || exp != 3) {
    return -4;
  }

  // Test 5: 1.0 -> 1.0 = 0.5 * 2^1, so fraction 0.5 and exponent 1.
  value = 1.0;
  frac = frexp(value, &exp);
  if (frac != 0.5 || exp != 1) {
    return -5;
  }

  // Test 6: pi -> 3.141592653589793 = (pi/4) * 2^2, expect fraction
  // ~0.7853981633974483 and exponent 2.
  value = 3.141592653589793;
  frac = frexp(value, &exp);
  if (exp != 2 || fabs(frac - (3.141592653589793 / 4.0)) > 1e-15) {
    return -6;
  }

  return 0;
}

// https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/mach/mach_time.h
int test_mach_wait_until_result() {
  mach_timebase_info_data_t timebase;
  if (mach_timebase_info(&timebase) != KERN_SUCCESS)
    return -1;
  uint64_t start = mach_absolute_time();
  // Past deadlines also return success, regardless of their low bits.
  if (mach_wait_until(start ? start - 1 : 0) != KERN_SUCCESS)
    return -2;
  uint64_t ticks = 1000000ULL * timebase.denom / timebase.numer + 1;
  uint64_t deadline = mach_absolute_time() + ticks;
  if (mach_wait_until(deadline) != KERN_SUCCESS)
    return -3;
  return mach_absolute_time() >= deadline ? 0 : -4;
}

// Invalid intervals must report EINVAL; a zero sleep succeeds without
// overwriting errno. Signal interruption is tested separately when supported.
// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/nanosleep.2.html
int test_nanosleep_intervals() {
  struct timespec invalid[] = {{-1, 0}, {0, -1}, {0, 1000000000}};
  for (unsigned int i = 0; i < sizeof(invalid) / sizeof(invalid[0]); ++i) {
    errno = 0;
    if (nanosleep(&invalid[i], NULL) != -1 || errno != EINVAL)
      return -1;
  }
  struct timespec zero = {0, 0};
  errno = EDOM;
  if (nanosleep(&zero, NULL) != 0 || errno != EDOM)
    return -2;
  return 0;
}

void jmpfunction(jmp_buf env_buf) { longjmp(env_buf, 432); }

int test_setjmp() {
  int val;
  jmp_buf env_buffer;

  /* save calling environment for longjmp */
  val = setjmp(env_buffer);

  if (val != 0) {
    return val == 432 ? 0 : -2;
  }

  jmpfunction(env_buffer);

  return -1;
}

// longjmp(0) must return 1, rather than re-entering initialization forever.
// https://github.com/apple-oss-distributions/Libc/blob/Libc-594.1.4/arm/sys/_longjmp.s
int test_longjmp_zero_and_negative() {
  jmp_buf buffer;
  volatile int attempts = 0;
  int status = setjmp(buffer);
  if (status == 0) {
    if (++attempts > 1)
      return -1;
    longjmp(buffer, 0);
  }
  if (status != 1)
    return -2;
  status = _setjmp(buffer);
  if (status == 0)
    _longjmp(buffer, -123);
  return status == -123 ? 0 : -3;
}

// Inspect the actual ARM save area as well as restoring d8-d15. Games and
// bundled runtimes can mix their own save/restore code with libc calls.
// https://github.com/apple-oss-distributions/Libc/blob/Libc-594.1.4/arm/sys/_setjmp.s
int test_setjmp_vfp_preserved() {
  jmp_buf buffer;
  unsigned int original[16], actual[16];
  const unsigned int expected[16] = {
      0x00000000, 0x3ff00000, 0x00000000, 0x40000000,
      0x00000000, 0x40080000, 0x00000000, 0x40100000,
      0x00000000, 0x40140000, 0x00000000, 0x40180000,
      0x00000000, 0x401c0000, 0x00000000, 0x40200000};
  const unsigned int cleared[16] = {0};
  int result = 0;
  __asm__ volatile("vstmia %0, {d8-d15}" : : "r"(original) : "memory");
  __asm__ volatile("vldmia %0, {d8-d15}"
                   : : "r"(expected)
                   : "d8", "d9", "d10", "d11", "d12", "d13", "d14", "d15");
  if (setjmp(buffer) == 0) {
    if (memcmp((char *)buffer + 0x24, expected, sizeof(expected)) != 0) {
      result = -1;
    } else {
      __asm__ volatile("vldmia %0, {d8-d15}"
                       : : "r"(cleared)
                       : "d8", "d9", "d10", "d11", "d12", "d13", "d14", "d15");
      longjmp(buffer, 1);
    }
  } else {
    __asm__ volatile("vstmia %0, {d8-d15}" : : "r"(actual) : "memory");
    if (memcmp(actual, expected, sizeof(expected)) != 0)
      result = -2;
  }
  __asm__ volatile("vldmia %0, {d8-d15}"
                   : : "r"(original)
                   : "d8", "d9", "d10", "d11", "d12", "d13", "d14", "d15");
  return result;
}

int test_inet_addr() {
  unsigned int res = inet_addr("127.0.0.1");
  if (res != 16777343) {
    return -1;
  }
  return 0;
}

int test_inet_ntop() {
  struct in_addr addr;
  char buffer[16]; // INET_ADDRSTRLEN

  unsigned int res = inet_addr("127.0.0.1");
  if (res != 16777343) {
    return -1;
  }

  addr.s_addr = res;
  if (inet_ntop(2, &addr, buffer, sizeof(buffer)) == NULL) {
    return -2;
  }

  if (strcmp(buffer, "127.0.0.1") != 0) {
    return -3;
  }

  return 0;
}

int test_inet_pton() {
  const char *ip_str = "127.0.0.1";
  struct in_addr addr;

  int res = inet_pton(2, ip_str, &addr);
  if (res <= 0) {
    return -1;
  }
  if (addr.s_addr != 16777343) {
    return -2;
  }
  return 0;
}

int test_case_CFURL(const char *basePathCStr, const char *urlPathCStr,
                    const char *fileNameCStr,
                    const char *expectedAppendedCStr) {
  CFURLRef url = CFURLCreateFromFileSystemRepresentation(
      NULL, (uint8_t *)urlPathCStr, strlen(urlPathCStr),
      1 // isDirectory
  );
  if (url == NULL) {
    return -1;
  }

  CFStringRef fileName =
      CFStringCreateWithCString(NULL, fileNameCStr, kCFStringEncodingASCII);
  CFURLRef appendedURL =
      CFURLCreateCopyAppendingPathComponent(NULL, url, fileName,
                                            0 // isDirectory
      );
  CFRelease(fileName);
  if (appendedURL == NULL) {
    CFRelease(url);
    return -2;
  }

  CFStringRef gotPath =
      CFURLCopyFileSystemPath(appendedURL, 0); // kCFURLPOSIXPathStyle
  if (gotPath == NULL) {
    CFRelease(appendedURL);
    CFRelease(url);
    return -3;
  }

  CFStringRef expectedAppended = CFStringCreateWithCString(
      NULL, expectedAppendedCStr, kCFStringEncodingASCII);
  if (!CFEqual(gotPath, expectedAppended)) {
    CFRelease(expectedAppended);
    CFRelease(gotPath);
    CFRelease(appendedURL);
    CFRelease(url);
    return -4;
  }
  CFRelease(expectedAppended);
  CFRelease(gotPath);

  CFURLRef deletedURL =
      CFURLCreateCopyDeletingLastPathComponent(NULL, appendedURL);
  if (deletedURL == NULL) {
    CFRelease(appendedURL);
    CFRelease(url);
    return -5;
  }

  gotPath = CFURLCopyFileSystemPath(deletedURL, 0); // kCFURLPOSIXPathStyle
  if (gotPath == NULL) {
    CFRelease(deletedURL);
    CFRelease(appendedURL);
    CFRelease(url);
    return -6;
  }

  CFStringRef expectedBase =
      CFStringCreateWithCString(NULL, basePathCStr, kCFStringEncodingASCII);
  if (!CFEqual(gotPath, expectedBase)) {
    CFRelease(expectedBase);
    CFRelease(gotPath);
    CFRelease(deletedURL);
    CFRelease(appendedURL);
    CFRelease(url);
    return -7;
  }

  CFRelease(expectedBase);
  CFRelease(gotPath);
  CFRelease(deletedURL);
  CFRelease(appendedURL);
  CFRelease(url);

  return 0;
}

int test_CFURL() {
  // base path, url path, filename, expected path
  int res = test_case_CFURL("/a/b/c", "/a/b/c", "test.txt", "/a/b/c/test.txt");
  if (res != 0) {
    return res;
  }
  res = test_case_CFURL("/a/b/c", "/a/b/c/", "test.txt", "/a/b/c/test.txt");
  if (res != 0) {
    return res - 10;
  }
  res = test_case_CFURL("/a/b/c", "/a/b/c/", "test.txt", "/a/b/c/test.txt");
  if (res != 0) {
    return res - 20;
  }
  return 0;
}

int test_CFNumberCompare_simple() {
  float a = 3.333;
  CFNumberRef aa = CFNumberCreate(NULL, 5, &a); // kCFNumberFloat32Type
  double b = 3.333;
  CFNumberRef bb = CFNumberCreate(NULL, 6, &b); // kCFNumberFloat64Type
  CFComparisonResult res = CFNumberCompare(aa, bb, NULL);
  // `3.333` looses precision as float, thus 2 numbers are not equal
  if (res != kCFCompareLessThan) {
    return -1;
  }
  res = CFNumberCompare(bb, aa, NULL);
  if (res != kCFCompareGreaterThan) {
    return -2;
  }
  int c = -1;
  CFNumberRef cc = CFNumberCreate(NULL, 3, &c); // kCFNumberSInt32Type
  long long d = -1;
  CFNumberRef dd = CFNumberCreate(NULL, 4, &d); // kCFNumberSInt64Type
  res = CFNumberCompare(cc, dd, NULL);
  if (res != kCFCompareEqualTo) {
    return -3;
  }
  char e = 0;
  CFNumberRef ee = CFNumberCreate(NULL, 1, &e); // kCFNumberSInt8Type
  double f = 0.0;
  CFNumberRef ff = CFNumberCreate(NULL, 6, &f); // kCFNumberFloat64Type
  res = CFNumberCompare(ee, ff, NULL);
  if (res != kCFCompareEqualTo) {
    return -4;
  }
  return 0;
}

// CFNumber's type queries describe the stored number, including its bridge
// to NSNumber, and never return a platform-width type alias.
// https://developer.apple.com/documentation/corefoundation/cfnumbergettype(_:)
@interface NSNumber (CFNumberTypeQueryTest)
+ (NSNumber *)numberWithDouble:(double)value;
@end

int test_CFNumber_type_queries(void) {
  const struct {
    CFNumberType requested;
    CFNumberType canonical;
    CFIndex bytes;
    Boolean floating;
  } cases[] = {
      {kCFNumberCharType, kCFNumberSInt8Type, 1, false},
      {kCFNumberShortType, kCFNumberSInt16Type, 2, false},
      {kCFNumberIntType, kCFNumberSInt32Type, 4, false},
      {kCFNumberLongType, kCFNumberSInt32Type, 4, false},
      {kCFNumberCFIndexType, kCFNumberSInt32Type, 4, false},
      {kCFNumberLongLongType, kCFNumberSInt64Type, 8, false},
      {kCFNumberFloatType, kCFNumberFloat32Type, 4, true},
      {kCFNumberDoubleType, kCFNumberFloat64Type, 8, true},
  };
  const uint64_t zero = 0;
  for (unsigned i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
    CFNumberRef number = CFNumberCreate(NULL, cases[i].requested, &zero);
    if (CFNumberGetType(number) != cases[i].canonical ||
        CFNumberGetByteSize(number) != cases[i].bytes ||
        CFNumberIsFloatType(number) != cases[i].floating) {
      CFRelease(number);
      return -(int)i - 1;
    }
    CFRelease(number);
  }
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  CFNumberRef bridged = (CFNumberRef)[NSNumber numberWithDouble:1.5];
  int result = CFNumberGetType(bridged) == kCFNumberFloat64Type &&
                       CFNumberGetByteSize(bridged) == 8 &&
                       CFNumberIsFloatType(bridged)
                   ? 0
                   : -9;
  [pool drain];
  return result;
}
#ifndef kCFNumberSInt8Type
#define kCFNumberSInt8Type 1
#define kCFNumberSInt16Type 2
#define kCFNumberSInt32Type 3
#define kCFNumberSInt64Type 4
#define kCFNumberFloat32Type 5
#define kCFNumberFloat64Type 6
#endif

static int cmp(CFNumberRef a, CFNumberRef b, CFComparisonResult expected,
               const char *label, int failCode) {
  CFComparisonResult r = CFNumberCompare(a, b, NULL);
  if (r != expected) {
    const char *expStr = expected == kCFCompareLessThan      ? "<"
                         : expected == kCFCompareGreaterThan ? ">"
                                                             : "==";
    const char *gotStr = r == kCFCompareLessThan      ? "<"
                         : r == kCFCompareGreaterThan ? ">"
                                                      : "==";
    printf("FAIL (%d): %s : expected %s, got %s\n", failCode, label, expStr,
           gotStr);
    return failCode;
  }
  return 0;
}

#define MAKE_NUM(var, typeEnum) CFNumberCreate(NULL, typeEnum, &(var))
#define TEST_CMP(aRef, bRef, expected, label, code)                            \
  {                                                                            \
    int _e = cmp(aRef, bRef, expected, label, code);                           \
    if (_e) {                                                                  \
      CFRelease(aRef);                                                         \
      CFRelease(bRef);                                                         \
      return _e;                                                               \
    }                                                                          \
    CFRelease(aRef);                                                           \
    CFRelease(bRef);                                                           \
  }

static int compare_integral_examples(void) {
  /* Cross-width equalities */
  {
    int32_t v32 = -1;
    int64_t v64 = -1;
    CFNumberRef n32 = MAKE_NUM(v32, kCFNumberSInt32Type);
    CFNumberRef n64 = MAKE_NUM(v64, kCFNumberSInt64Type);
    TEST_CMP(n32, n64, kCFCompareEqualTo, "SInt32 -1 == SInt64 -1", -10);
  }
  {
    int8_t z8 = 0;
    double zD = 0.0;
    CFNumberRef n8 = MAKE_NUM(z8, kCFNumberSInt8Type);
    CFNumberRef nD = MAKE_NUM(zD, kCFNumberFloat64Type);
    TEST_CMP(n8, nD, kCFCompareEqualTo, "SInt8 0 == Float64 0.0", -11);
  }

  /* Min / Max ordering across widths */
  {
    int64_t min64 = INT64_MIN;
    int32_t min32 = INT32_MIN;
    CFNumberRef n64 = MAKE_NUM(min64, kCFNumberSInt64Type);
    CFNumberRef n32 = MAKE_NUM(min32, kCFNumberSInt32Type);
    TEST_CMP(n64, n32, kCFCompareLessThan, "INT64_MIN < INT32_MIN", -12);
  }
  {
    int64_t max64 = INT64_MAX;
    int32_t max32 = INT32_MAX;
    CFNumberRef n64 = MAKE_NUM(max64, kCFNumberSInt64Type);
    CFNumberRef n32 = MAKE_NUM(max32, kCFNumberSInt32Type);
    TEST_CMP(n64, n32, kCFCompareGreaterThan, "INT64_MAX > INT32_MAX", -13);
  }
  {
    int16_t min16 = INT16_MIN; /* -32768 */
    int8_t min8 = INT8_MIN;    /* -128   */
    CFNumberRef n16 = MAKE_NUM(min16, kCFNumberSInt16Type);
    CFNumberRef n8 = MAKE_NUM(min8, kCFNumberSInt8Type);
    TEST_CMP(n16, n8, kCFCompareLessThan, "INT16_MIN < INT8_MIN", -14);
  }
  {
    int16_t max16 = INT16_MAX;
    int8_t max8 = INT8_MAX;
    CFNumberRef n16 = MAKE_NUM(max16, kCFNumberSInt16Type);
    CFNumberRef n8 = MAKE_NUM(max8, kCFNumberSInt8Type);
    TEST_CMP(n16, n8, kCFCompareGreaterThan, "INT16_MAX > INT8_MAX", -15);
  }

  /* Extremes vs -1 */
  {
    int64_t min64 = INT64_MIN;
    int64_t neg1 = -1;
    CFNumberRef nMin = MAKE_NUM(min64, kCFNumberSInt64Type);
    CFNumberRef nNeg1 = MAKE_NUM(neg1, kCFNumberSInt64Type);
    TEST_CMP(nMin, nNeg1, kCFCompareLessThan, "INT64_MIN < -1", -16);
  }

  return 0;
}

static int compare_precision_examples(void) {
  /* Original float vs double 3.333 */
  {
    float f = 3.333f;
    double d = 3.333;
    CFNumberRef nf = MAKE_NUM(f, kCFNumberFloat32Type);
    CFNumberRef nd = MAKE_NUM(d, kCFNumberFloat64Type);
    /* float loses precision => float < double (expected) */
    TEST_CMP(nf, nd, kCFCompareLessThan, "float 3.333f < double 3.333", -20);
    /* Reverse */
    float f2 = 3.333f;
    double d2 = 3.333;
    CFNumberRef nf2 = MAKE_NUM(f2, kCFNumberFloat32Type);
    CFNumberRef nd2 = MAKE_NUM(d2, kCFNumberFloat64Type);
    TEST_CMP(nd2, nf2, kCFCompareGreaterThan, "double 3.333 > float 3.333f",
             -21);
  }

  /* 0.1f vs 0.1 (0.1f rounds *up* relative to double literal 0.1) */
  {
    float f = 0.1f;
    double d = 0.1; /* double literal */
    CFNumberRef nf = MAKE_NUM(f, kCFNumberFloat32Type);
    CFNumberRef nd = MAKE_NUM(d, kCFNumberFloat64Type);
    /* 0.1f (promoted) is slightly greater than 0.1 double */
    TEST_CMP(nf, nd, kCFCompareGreaterThan, "0.1f > 0.1 (double)", -22);
  }

  /* INT64_MAX vs its double representation (double rounds) */
  {
    int64_t i = INT64_MAX;        /*  9223372036854775807 */
    double d = (double)INT64_MAX; /* Rounds to 9223372036854775808 */
    CFNumberRef ni = MAKE_NUM(i, kCFNumberSInt64Type);
    CFNumberRef nd = MAKE_NUM(d, kCFNumberFloat64Type);
    TEST_CMP(ni, nd, kCFCompareLessThan,
             "INT64_MAX (exact) < double(INT64_MAX) (rounded up)", -23);
  }

  return 0;
}

static int compare_special_float_values(void) {
  /* Positive vs negative zero */
  {
    double pz = 0.0;
    double nz = -0.0;
    CFNumberRef nP = MAKE_NUM(pz, kCFNumberFloat64Type);
    CFNumberRef nN = MAKE_NUM(nz, kCFNumberFloat64Type);
    /* https://github.com/apple-oss-distributions/CF/blob/main/CFNumber.c
       CFNumberCompare_new orders floats by sign before comparing values. */
    TEST_CMP(nP, nN, kCFCompareGreaterThan, "+0.0 > -0.0", -24);
    nP = MAKE_NUM(pz, kCFNumberFloat64Type);
    nN = MAKE_NUM(nz, kCFNumberFloat64Type);
    TEST_CMP(nN, nP, kCFCompareLessThan, "-0.0 < +0.0", -31);
  }

  /* Infinities */
  {
    double inf = INFINITY;
    double ninf = -INFINITY;
    double zero = 0.0;

    CFNumberRef nInf = MAKE_NUM(inf, kCFNumberFloat64Type);
    CFNumberRef nZero = MAKE_NUM(zero, kCFNumberFloat64Type);
    TEST_CMP(nInf, nZero, kCFCompareGreaterThan, "Inf  > 0", -25);

    nZero = MAKE_NUM(zero, kCFNumberFloat64Type);
    CFNumberRef nNInf = MAKE_NUM(ninf, kCFNumberFloat64Type);
    TEST_CMP(nNInf, nZero, kCFCompareLessThan, "-Inf < 0", -26);

    nInf = MAKE_NUM(inf, kCFNumberFloat64Type);
    nNInf = MAKE_NUM(ninf, kCFNumberFloat64Type);
    TEST_CMP(nInf, nNInf, kCFCompareGreaterThan, "Inf  > -Inf", -27);
  }

  return 0;
}

static int compare_unsigned_limit_examples(void) {
  /* UINT64_MAX cannot be stored exactly as a signed 64-bit CFNumber.
     We *demonstrate* by comparing a double approximation vs INT64_MAX. */
  {
    double u64d = (double)UINT64_MAX; /* ~1.844674407e19 (loses low bits) */
    int64_t i64max = INT64_MAX;       /*  9.223372036854775807e18 */
    CFNumberRef nUApprox = MAKE_NUM(u64d, kCFNumberFloat64Type);
    CFNumberRef nI64Max = MAKE_NUM(i64max, kCFNumberSInt64Type);
    TEST_CMP(nUApprox, nI64Max, kCFCompareGreaterThan,
             "double(UINT64_MAX) > INT64_MAX", -28);
  }

  /* Similar for smaller widths: compare UINT32_MAX via double vs INT32_MAX
   * (exact vs rounding) */
  {
    double u32d = (double)UINT32_MAX; /* 4294967295 exactly representable */
    int32_t s32max = INT32_MAX;       /* 2147483647 */
    CFNumberRef nU = MAKE_NUM(u32d, kCFNumberFloat64Type);
    CFNumberRef nS = MAKE_NUM(s32max, kCFNumberSInt32Type);
    TEST_CMP(nU, nS, kCFCompareGreaterThan, "double(UINT32_MAX) > INT32_MAX",
             -29);
  }

  /* UINT8_MAX vs INT8_MAX using a wider signed container (int16) for 255 */
  {
    int16_t u8max_as16 = 255; /* representable */
    int8_t s8max = INT8_MAX;  /* 127 */
    CFNumberRef nU = MAKE_NUM(u8max_as16, kCFNumberSInt16Type);
    CFNumberRef nS = MAKE_NUM(s8max, kCFNumberSInt8Type);
    TEST_CMP(nU, nS, kCFCompareGreaterThan, "255 (as SInt16) > INT8_MAX", -30);
  }

  return 0;
}

int test_CFNumberCompare_extended(void) {
  int r;

  r = compare_integral_examples();
  if (r)
    return r;
  r = compare_precision_examples();
  if (r)
    return r;
  r = compare_special_float_values();
  if (r)
    return r;
  r = compare_unsigned_limit_examples();
  if (r)
    return r;

  return 0;
}

int test_memset_pattern() {
  char buf[64];
  // memset_pattern4
  memset_pattern4(buf, "1234", sizeof(buf));
  if (strncmp(buf, "1234123412", 10) != 0) {
    return -1;
  }
  memset(buf, 0, sizeof(buf));
  memset_pattern4(buf, "abcd", 8);
  if (memcmp(buf, "abcdabcd", 8) != 0) {
    return -2;
  }
  memset(buf, 0, sizeof(buf));
  memset_pattern4(buf, "XYZW", 3);
  if (memcmp(buf, "XYZ", 3) != 0) {
    return -3;
  }
  char original_buf[sizeof(buf)];
  memset(buf, 0xAA, sizeof(buf)); // Fill buffer with a known value
  memcpy(original_buf, buf, sizeof(buf));
  memset_pattern4(buf, "1234", 0);
  if (memcmp(buf, original_buf, sizeof(buf)) != 0) {
    return -4;
  }
  memset(buf, 0, sizeof(buf));
  char pattern4_null[] = {'A', '\0', 'B', 'C'};
  char expected4_null[] = {'A', '\0', 'B', 'C', 'A', '\0', 'B'};
  memset_pattern4(buf, pattern4_null, 7);
  if (memcmp(buf, expected4_null, 7) != 0) {
    return -5;
  }
  // memset_pattern8
  unsigned long long pattern8 = 0x0102030405060708;
  char expected8_full[] = "\x08\x07\x06\x05\x04\x03\x02\x01";
  memset(buf, 0, sizeof(buf));
  memset_pattern8(buf, &pattern8, 10);
  if (memcmp(buf, expected8_full, 8) != 0 ||
      memcmp(buf + 8, expected8_full, 2) != 0) {
    return -6;
  }
  memset(buf, 0, sizeof(buf));
  memset_pattern8(buf, &pattern8, 16);
  if (memcmp(buf, expected8_full, 8) != 0 ||
      memcmp(buf + 8, expected8_full, 8) != 0) {
    return -7;
  }
  memset(buf, 0, sizeof(buf));
  memset_pattern8(buf, &pattern8, 5);
  if (memcmp(buf, expected8_full, 5) != 0) {
    return -8;
  }
  // memset_pattern16
  const char *pattern16 = "0123456789ABCDEF";
  memset(buf, 0, sizeof(buf));
  memset_pattern16(buf, pattern16, 20);
  char expected16_trunc[] = "0123456789ABCDEF0123";
  if (memcmp(buf, expected16_trunc, 20) != 0) {
    return -9;
  }
  memset(buf, 0, sizeof(buf));
  memset_pattern16(buf, pattern16, 32);
  char expected16_exact[] = "0123456789ABCDEF0123456789ABCDEF";
  if (memcmp(buf, expected16_exact, 32) != 0) {
    return -10;
  }
  return 0;
}
typedef struct {
  SyncTester *tester;
  BOOL res;
} sync_test_arg;

void *modify(sync_test_arg *arg) {
  SyncTester *tester = arg->tester;
  arg->res = [tester holdAndCheckCounter];
  return NULL;
}
void *try_modify(SyncTester *tester) {
  [tester tryModifyCounter];
  return NULL;
}

int test_synchronized() {
  SyncTester *sync_test = [SyncTester new];
  sync_test_arg *arg = malloc(sizeof(sync_test_arg));
  memset(arg, 0, sizeof(sync_test_arg));
  arg->tester = sync_test;
  pthread_t locking_thread;
  pthread_create(&locking_thread, NULL, (void *(*)(void *)) & modify, arg);
  pthread_t blocked_threads[10];
  for (int i = 0; i < 10; i++) {
    pthread_create(blocked_threads + i, NULL, (void *(*)(void *)) & try_modify,
                   sync_test);
  }
  if (pthread_join(locking_thread, NULL))
    return -1;
  if (!arg->res)
    return -1;
  [sync_test recursiveSyncEnter];
  if (!sync_test.test_ok)
    return -1;
  return 0;
}

bool test_case_CFURLHasDirectoryPath(const char *str) {
  CFURLRef url = CFURLCreateWithBytes(NULL, str, strlen(str),
                                      kCFStringEncodingASCII, NULL);

  if (!url) {
    return false;
  }

  Boolean res = CFURLHasDirectoryPath(url);
  CFRelease(url);
  return res;
}

int test_CFURLHasDirectoryPath() {
  if (test_case_CFURLHasDirectoryPath("/a/b"))
    return -1;
  if (!test_case_CFURLHasDirectoryPath("/a/b/"))
    return -2;
  if (!test_case_CFURLHasDirectoryPath("/"))
    return -3;
  if (test_case_CFURLHasDirectoryPath("//"))
    return -4;
  if (test_case_CFURLHasDirectoryPath("//a"))
    return -5;
  if (!test_case_CFURLHasDirectoryPath("//a/"))
    return -6;
  if (!test_case_CFURLHasDirectoryPath("///"))
    return -7;
  if (!test_case_CFURLHasDirectoryPath("////"))
    return -8;
  if (!test_case_CFURLHasDirectoryPath("."))
    return -9;
  if (!test_case_CFURLHasDirectoryPath(".."))
    return -10;
  if (test_case_CFURLHasDirectoryPath("..."))
    return -11;
  if (!test_case_CFURLHasDirectoryPath("/.."))
    return -12;
  if (test_case_CFURLHasDirectoryPath(""))
    return -13;
  return 0;
}

// https://developer.apple.com/documentation/foundation/nsunionrange(_:_:)
// https://developer.apple.com/documentation/foundation/nsintersectionrange(_:_:)
// https://developer.apple.com/documentation/foundation/nsrangefromstring(_:)
extern NSRange NSUnionRange(NSRange, NSRange);
extern NSRange NSIntersectionRange(NSRange, NSRange);
extern NSString *NSStringFromRange(NSRange);
extern NSRange NSRangeFromString(NSString *);

int test_NSRange_functions(void) {
  NSRange left = NSMakeRange(10, 5);
  NSRange overlap = NSMakeRange(13, 5);
  NSRange right = NSMakeRange(20, 3);
  NSRange range = NSUnionRange(left, right);
  if (range.location != 10 || range.length != 13)
    return -1;
  range = NSUnionRange(overlap, NSMakeRange(14, 1));
  if (range.location != 13 || range.length != 5)
    return -2;
  range = NSIntersectionRange(left, overlap);
  if (range.location != 13 || range.length != 2)
    return -3;
  if (NSIntersectionRange(left, right).length != 0 ||
      NSIntersectionRange(left, NSMakeRange(15, 2)).length != 0)
    return -4;
  if (![NSStringFromRange(left) isEqualToString:@"{10, 5}"])
    return -5;
  range = NSRangeFromString(NSStringFromRange(left));
  if (range.location != 10 || range.length != 5)
    return -6;
  range = NSRangeFromString(@"offset 23, length 45 (unused 67)");
  if (range.location != 23 || range.length != 45)
    return -7;
  range = NSRangeFromString(@"offset 8");
  if (range.location != 8 || range.length != 0)
    return -8;
  range = NSRangeFromString(@"no digits");
  if (range.location != 0 || range.length != 0)
    return -9;
  return 0;
}

// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/timegm.3.html
extern time_t timegm(struct tm *);

int test_timegm_utc_conversion(void) {
  const time_t samples[] = {INT32_MIN, -1, 0, 951782400, INT32_MAX};
  for (unsigned i = 0; i < sizeof(samples) / sizeof(samples[0]); i++) {
    struct tm date;
    if (!gmtime_r(&samples[i], &date))
      return -1;
    int weekday = date.tm_wday;
    int yearday = date.tm_yday;
    date.tm_wday = -10;
    date.tm_yday = -10;
    date.tm_isdst = 1;
    errno = 0;
    if (timegm(&date) != samples[i] || errno != 0)
      return -2;
    if (date.tm_wday != weekday || date.tm_yday != yearday ||
        date.tm_isdst != 0 || date.tm_gmtoff != 0 || !date.tm_zone ||
        strcmp(date.tm_zone, "GMT") != 0)
      return -3;
  }

  struct tm normalized = {.tm_year = 100, .tm_mon = 14,
                          .tm_mday = 0, .tm_hour = 24};
  if (timegm(&normalized) != 983404800 || normalized.tm_year != 101 ||
      normalized.tm_mon != 2 || normalized.tm_mday != 1 ||
      normalized.tm_hour != 0)
    return -4;

  struct tm outside = {.tm_year = INT_MAX, .tm_mon = INT_MAX, .tm_mday = 1};
  errno = 0;
  if (timegm(&outside) != (time_t)-1 || errno != EOVERFLOW)
    return -5;
  return 0;
}

int test_NSMutableString_deleteCharactersInRange() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSMutableString *str = [NSMutableString stringWithUTF8String:"abc"];
  NSRange r1 = {0, 3};
  [str deleteCharactersInRange:r1];
  NSString *expected = [NSString stringWithUTF8String:""];
  if (!CFEqual(str, expected)) {
    return -1;
  }
  str = [NSMutableString stringWithUTF8String:"abc"];
  NSRange r2 = {1, 1};
  [str deleteCharactersInRange:r2];
  expected = [NSString stringWithUTF8String:"ac"];
  if (!CFEqual(str, expected)) {
    return -2;
  }
  str = [NSMutableString stringWithUTF8String:"abc"];
  NSRange r3 = {0, 2};
  [str deleteCharactersInRange:r3];
  expected = [NSString stringWithUTF8String:"c"];
  if (!CFEqual(str, expected)) {
    return -3;
  }
  [pool drain];
  return 0;
}

int test_NSString_stringByReplacingOccurrencesOfString() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];

  // Simple replacement
  NSString *str = [NSString stringWithUTF8String:"hello world"];
  NSString *target = [NSString stringWithUTF8String:"world"];
  NSString *replacement = [NSString stringWithUTF8String:"touchHLE"];
  NSString *res = [str stringByReplacingOccurrencesOfString:target
                                                 withString:replacement];
  NSString *expected = [NSString stringWithUTF8String:"hello touchHLE"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -1;
  }

  // Multiple occurrences
  str = [NSString stringWithUTF8String:"aaa"];
  target = [NSString stringWithUTF8String:"a"];
  replacement = [NSString stringWithUTF8String:"b"];
  res = [str stringByReplacingOccurrencesOfString:target
                                       withString:replacement];
  expected = [NSString stringWithUTF8String:"bbb"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -2;
  }

  // Overlapping occurrences (should not be replaced multiple times)
  str = [NSString stringWithUTF8String:"aaaa"];
  target = [NSString stringWithUTF8String:"aa"];
  replacement = [NSString stringWithUTF8String:"b"];
  res = [str stringByReplacingOccurrencesOfString:target
                                       withString:replacement];
  expected = [NSString stringWithUTF8String:"bb"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -3;
  }

  // No occurrences
  str = [NSString stringWithUTF8String:"hello"];
  target = [NSString stringWithUTF8String:"world"];
  replacement = [NSString stringWithUTF8String:"!"];
  res = [str stringByReplacingOccurrencesOfString:target
                                       withString:replacement];
  expected = [NSString stringWithUTF8String:"hello"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -4;
  }

  // Replace with empty string
  str = [NSString stringWithUTF8String:"hello world"];
  target = [NSString stringWithUTF8String:"world"];
  replacement = [NSString stringWithUTF8String:""];
  res = [str stringByReplacingOccurrencesOfString:target
                                       withString:replacement];
  expected = [NSString stringWithUTF8String:"hello "];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -5;
  }

  // Replace whole string
  str = [NSString stringWithUTF8String:"hello"];
  target = [NSString stringWithUTF8String:"hello"];
  replacement = [NSString stringWithUTF8String:"world"];
  res = [str stringByReplacingOccurrencesOfString:target
                                       withString:replacement];
  expected = [NSString stringWithUTF8String:"world"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -6;
  }

  // Empty target (macOS behavior: returns original string)
  str = [NSString stringWithUTF8String:"hello"];
  target = [NSString stringWithUTF8String:""];
  replacement = [NSString stringWithUTF8String:"!"];
  res = [str stringByReplacingOccurrencesOfString:target
                                       withString:replacement];
  expected = [NSString stringWithUTF8String:"hello"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -7;
  }

  // Source, target and replacement empty
  str = [NSString stringWithUTF8String:""];
  target = [NSString stringWithUTF8String:""];
  replacement = [NSString stringWithUTF8String:""];
  res = [str stringByReplacingOccurrencesOfString:target
                                       withString:replacement];
  expected = [NSString stringWithUTF8String:""];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -8;
  }

  [pool drain];
  return 0;
}

int test_NSString_stringByReplacingOccurrencesOfString_options_range() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];

  // Case insensitive replacement
  NSString *str = [NSString stringWithUTF8String:"Hello HELLO hello"];
  NSString *target = [NSString stringWithUTF8String:"hello"];
  NSString *replacement = [NSString stringWithUTF8String:"hi"];
  NSRange range = NSMakeRange(0, 17);
  NSString *res =
      [str stringByReplacingOccurrencesOfString:target
                                     withString:replacement
                                        options:NSCaseInsensitiveSearch
                                          range:range];
  NSString *expected = [NSString stringWithUTF8String:"hi hi hi"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -1;
  }

  // Replacement within a range
  str = [NSString stringWithUTF8String:"[hello] hello [hello]"];
  target = [NSString stringWithUTF8String:"hello"];
  replacement = [NSString stringWithUTF8String:"hi"];
  range = NSMakeRange(7, 7); // Only the middle "hello"
  res = [str stringByReplacingOccurrencesOfString:target
                                       withString:replacement
                                          options:0
                                            range:range];
  expected = [NSString stringWithUTF8String:"[hello] hi [hello]"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -2;
  }

  // Case insensitive within a range
  str = [NSString stringWithUTF8String:"AAA aaa AAA"];
  target = [NSString stringWithUTF8String:"AAA"];
  replacement = [NSString stringWithUTF8String:"B"];
  range = NSMakeRange(0, 7); // "AAA aaa"
  res = [str stringByReplacingOccurrencesOfString:target
                                       withString:replacement
                                          options:NSCaseInsensitiveSearch
                                            range:range];
  expected = [NSString stringWithUTF8String:"B B AAA"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -3;
  }

  // Range at the end
  str = [NSString stringWithUTF8String:"hello hello"];
  target = [NSString stringWithUTF8String:"hello"];
  replacement = [NSString stringWithUTF8String:"world"];
  range = NSMakeRange(6, 5);
  res = [str stringByReplacingOccurrencesOfString:target
                                       withString:replacement
                                          options:0
                                            range:range];
  expected = [NSString stringWithUTF8String:"hello world"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -4;
  }

  // Empty range
  str = [NSString stringWithUTF8String:"hello"];
  target = [NSString stringWithUTF8String:"hello"];
  replacement = [NSString stringWithUTF8String:"world"];
  range = NSMakeRange(2, 0);
  res = [str stringByReplacingOccurrencesOfString:target
                                       withString:replacement
                                          options:0
                                            range:range];
  expected = [NSString stringWithUTF8String:"hello"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -5;
  }

  [pool drain];
  return 0;
}

int test_NSString_pathWithComponents() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];

  // Absolute path
  NSArray *components =
      [NSArray arrayWithObjects:[NSString stringWithUTF8String:"/"],
                                [NSString stringWithUTF8String:"a"],
                                [NSString stringWithUTF8String:"b"], nil];
  NSString *res = [NSString pathWithComponents:components];
  NSString *expected = [NSString stringWithUTF8String:"/a/b"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -1;
  }

  // Relative path
  components =
      [NSArray arrayWithObjects:[NSString stringWithUTF8String:"a"],
                                [NSString stringWithUTF8String:"b"], nil];
  res = [NSString pathWithComponents:components];
  expected = [NSString stringWithUTF8String:"a/b"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -2;
  }

  // No redundant slashes
  components =
      [NSArray arrayWithObjects:[NSString stringWithUTF8String:"a/"],
                                [NSString stringWithUTF8String:"/b"], nil];
  res = [NSString pathWithComponents:components];
  expected = [NSString stringWithUTF8String:"a/b"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -3;
  }

  // Single component
  components =
      [NSArray arrayWithObjects:[NSString stringWithUTF8String:"a"], nil];
  res = [NSString pathWithComponents:components];
  expected = [NSString stringWithUTF8String:"a"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -4;
  }

  // Empty array
  components = [NSArray array];
  res = [NSString pathWithComponents:components];
  expected = [NSString stringWithUTF8String:""];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -5;
  }

  // Empty strings inside components
  components =
      [NSArray arrayWithObjects:[NSString stringWithUTF8String:"a"],
                                [NSString stringWithUTF8String:""],
                                [NSString stringWithUTF8String:""],
                                [NSString stringWithUTF8String:"b"], nil];
  res = [NSString pathWithComponents:components];
  expected = [NSString stringWithUTF8String:"a/b"];
  if (![res isEqualToString:expected]) {
    [pool drain];
    return -6;
  }

  [pool drain];
  return 0;
}

int test_strptime() {
  struct tm tm;
  memset(&tm, 0, sizeof(struct tm));
  char *res = strptime("12:34:56,", "%H:%M:%S,", &tm);
  if (res == NULL || *res != '\0') {
    return -1;
  }
  if (tm.tm_hour != 12 || tm.tm_min != 34 || tm.tm_sec != 56) {
    return -2;
  }

  memset(&tm, 0, sizeof(struct tm));
  res = strptime("01:02:03,", "%H:%M:%S,", &tm);
  if (res == NULL || *res != '\0') {
    return -3;
  }
  if (tm.tm_hour != 1 || tm.tm_min != 2 || tm.tm_sec != 3) {
    return -4;
  }

  memset(&tm, 0, sizeof(struct tm));
  res = strptime("invalid", "%H:%M:%S,", &tm);
  if (res != NULL) {
    return -5;
  }

  memset(&tm, 0, sizeof(struct tm));
  res = strptime("12:34:56,extra", "%H:%M:%S,", &tm);
  if (res == NULL || strcmp(res, "extra") != 0) {
    return -6;
  }
  if (tm.tm_hour != 12 || tm.tm_min != 34 || tm.tm_sec != 56) {
    return -7;
  }

  memset(&tm, 0, sizeof(struct tm));
  res = strptime("12   :34: 56", "%H : %M : %S", &tm);
  if (res == NULL || *res != '\0') {
    return -8;
  }
  if (tm.tm_hour != 12 || tm.tm_min != 34 || tm.tm_sec != 56) {
    return -9;
  }

  memset(&tm, 0, sizeof(struct tm));
  res = strptime("12:34:56", "%H :%M :%S", &tm);
  if (res == NULL || *res != '\0') {
    return -10;
  }
  if (tm.tm_hour != 12 || tm.tm_min != 34 || tm.tm_sec != 56) {
    return -11;
  }

  memset(&tm, 0, sizeof(struct tm));
  res = strptime("12\t\n :34\f:56", "%H :%M :%S", &tm);
  if (res == NULL || *res != '\0') {
    return -12;
  }
  if (tm.tm_hour != 12 || tm.tm_min != 34 || tm.tm_sec != 56) {
    return -13;
  }

  memset(&tm, 0, sizeof(struct tm));
  res = strptime("  12:34:56  ", " %H:%M:%S ", &tm);
  if (res == NULL || *res != '\0') {
    return -14;
  }
  if (tm.tm_hour != 12 || tm.tm_min != 34 || tm.tm_sec != 56) {
    return -15;
  }

  memset(&tm, 0, sizeof(struct tm));
  res = strptime("XX:34:56", "%H:%M:%S", &tm);
  if (res != NULL) {
    return -16;
  }

  memset(&tm, 0, sizeof(struct tm));
  res = strptime("12:XX:56", "%H:%M:%S", &tm);
  if (res != NULL) {
    return -17;
  }

  memset(&tm, 0, sizeof(struct tm));
  res = strptime("12:34:XX", "%H:%M:%S", &tm);
  if (res != NULL) {
    return -18;
  }

  memset(&tm, 0, sizeof(struct tm));
  res = strptime("10\r\n", "%H:%M:%S,", &tm);
  if (res != NULL) {
    return -19;
  }

  return 0;
}

int test_strftime() {
  struct tm tm;
  char buf[64];
  memset(&tm, 0, sizeof(struct tm));
  tm.tm_mon = 0; // January
  tm.tm_mday = 31;
  tm.tm_hour = 12;
  tm.tm_min = 34;

  size_t res = strftime(buf, sizeof(buf), "%m/%d     %H:%M", &tm);
  if (res == 0) {
    return -1;
  }
  if (strcmp(buf, "01/31     12:34") != 0) {
    return -2;
  }

  memset(&tm, 0, sizeof(struct tm));
  tm.tm_mon = 10; // November
  tm.tm_mday = 5;
  tm.tm_hour = 9;
  tm.tm_min = 7;

  res = strftime(buf, sizeof(buf), "%m/%d     %H:%M", &tm);
  if (res == 0) {
    return -3;
  }
  if (strcmp(buf, "11/05     09:07") != 0) {
    return -4;
  }

  return 0;
}

@interface InvocationTarget : NSObject {
@public
  id receivedValue;
  const char *cstringValue;
  int intValue;
}
- (void)storeValue:(id)value;
- (void)clearValue;
- (void)storeCString:(const char *)str;
- (void)storeIntPtr:(int *)ptr;
@end

@implementation InvocationTarget
- (void)storeValue:(id)value {
  receivedValue = value;
}
- (void)clearValue {
  receivedValue = nil;
}
- (void)storeCString:(const char *)str {
  cstringValue = str;
}
- (void)storeIntPtr:(int *)ptr {
  intValue = *ptr;
}
@end

static BOOL g_deallocTrackerDidDealloc = NO;

@interface DeallocTracker : NSObject
@end

@implementation DeallocTracker
- (void)dealloc {
  g_deallocTrackerDidDealloc = YES;
  [super dealloc];
}
@end

int test_NSMethodSignature() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];

  // "v12@0:4@8" = void return, 3 args: self(@), _cmd(:), one id(@)
  NSMethodSignature *sig =
      [NSMethodSignature signatureWithObjCTypes:"v12@0:4@8"];

  if ([sig numberOfArguments] != 3) {
    [pool drain];
    return -1;
  }

  // methodReturnType should be "v"
  if (strcmp([sig methodReturnType], "v") != 0) {
    [pool drain];
    return -2;
  }

  // arg 0 = "@" (self)
  if (strcmp([sig getArgumentTypeAtIndex:0], "@") != 0) {
    [pool drain];
    return -3;
  }

  // arg 1 = ":" (SEL)
  if (strcmp([sig getArgumentTypeAtIndex:1], ":") != 0) {
    [pool drain];
    return -4;
  }

  // arg 2 = "@" (id argument)
  if (strcmp([sig getArgumentTypeAtIndex:2], "@") != 0) {
    [pool drain];
    return -5;
  }

  // "v8@0:4" = void return, 2 args: self, _cmd (no extra args)
  NSMethodSignature *sig2 = [NSMethodSignature signatureWithObjCTypes:"v8@0:4"];
  if ([sig2 numberOfArguments] != 2) {
    [pool drain];
    return -6;
  }
  if (strcmp([sig2 methodReturnType], "v") != 0) {
    [pool drain];
    return -7;
  }

  // "v12@0:4^i8" = void return, 3 args: self(@), _cmd(:), pointer-to-int(^i)
  NSMethodSignature *sig3 =
      [NSMethodSignature signatureWithObjCTypes:"v12@0:4^i8"];
  if ([sig3 numberOfArguments] != 3) {
    [pool drain];
    return -8;
  }
  if (strcmp([sig3 methodReturnType], "v") != 0) {
    [pool drain];
    return -9;
  }
  if (strcmp([sig3 getArgumentTypeAtIndex:2], "^i") != 0) {
    [pool drain];
    return -10;
  }

  [pool drain];
  return 0;
}

int test_stringByReplacingCharactersInRange(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  // The emoji is two UTF-16 code units long.
  NSString *strings[3] = {@"a😀bcd", nil, nil};
  strings[1] = [NSString stringWithFormat:@"a%@", @"😀bcd"];
  strings[2] = [NSMutableString stringWithString:strings[0]];
  int result = 0;
  for (int i = 0; i < 3; i++) {
    id replaced = [strings[i] stringByReplacingCharactersInRange:NSMakeRange(3, 2)
                                                      withString:@"XYZ"];
    id inserted = [strings[i] stringByReplacingCharactersInRange:NSMakeRange(0, 0)
                                                      withString:@"-"];
    if (![replaced isEqualToString:@"a😀XYZd"] ||
        ![inserted isEqualToString:@"-a😀bcd"] ||
        ![strings[i] isEqualToString:@"a😀bcd"])
      result = -1 - i;
  }
  [pool drain];
  return result;
}

id objc_initWeak(id *location, id object);
id objc_loadWeakRetained(id *location);
void objc_destroyWeak(id *location);

static id weakSlot, weakSlotSetInDealloc;
static int weakDeallocResult;
@interface WeakReferenceProbe : NSObject
@end
@implementation WeakReferenceProbe
- (void)dealloc {
  weakDeallocResult = objc_loadWeakRetained(&weakSlot) ? -1 : 1;
  objc_initWeak(&weakSlotSetInDealloc, self);
  [super dealloc];
}
@end

// https://github.com/apple-oss-distributions/objc4/blob/main/runtime/NSObject.mm
int test_weak_reference_during_dealloc(void) {
  WeakReferenceProbe *probe = [WeakReferenceProbe new];
  objc_initWeak(&weakSlot, probe);
  id loaded = objc_loadWeakRetained(&weakSlot);
  if (loaded != probe || [probe retainCount] != 2)
    return -1;
  [loaded release];
  [probe release];
  if (weakDeallocResult != 1)
    return -2;
  if (weakSlot || weakSlotSetInDealloc)
    return -3;

  const struct TestBlockDescriptor descriptor = {0, sizeof(struct TestBlock),
                                                 NULL, NULL};
  struct TestBlock stack = {NULL, 0, 0, test_block_invoke, &descriptor, 0};
  id block = _Block_copy(&stack);
  objc_initWeak(&weakSlot, block);
  _Block_release(block);
  return weakSlot ? -4 : 0;
}

@interface FourMethodsProbe : NSObject
@end
@implementation FourMethodsProbe
- (void)one {
}
- (void)two {
}
- (void)three {
}
- (void)four {
}
@end

void **class_copyMethodList(Class cls, unsigned *count);
unsigned long malloc_size(const void *pointer);

// "The array contains *outCount pointers followed by a NULL terminator."
// https://github.com/apple-oss-distributions/objc4/blob/main/runtime/runtime.h
int test_class_copyMethodList_terminator(void) {
  unsigned count = 0;
  void **methods = class_copyMethodList([FourMethodsProbe class], &count);
  if (!methods || count != 4)
    return -1;
  // Four pointers fill a 16-byte allocation, the terminator needs more space.
  if (malloc_size(methods) < 5 * sizeof(void *))
    return -2;
  int length = 0;
  while (methods[length])
    length++;
  free(methods);
  return length == 4 ? 0 : -3;
}

int test_NSJSONSerialization_ownership(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  const char *json = "{\"key\": [\"value\"]}";
  NSData *data = [NSData dataWithBytes:json length:strlen(json)];
  id serialization = NSClassFromString(@"NSJSONSerialization");
  int result = 0;
  // Immutable and NSJSONReadingMutableContainers
  for (unsigned options = 0; options < 2; options++) {
    NSAutoreleasePool *inner = [NSAutoreleasePool new];
    id root = [[serialization JSONObjectWithData:data
                                         options:options
                                           error:(id *)NULL] retain];
    NSArray *array = [[root objectForKey:@"key"] retain];
    id string = [[array objectAtIndex:0] retain];
    [inner drain];
    if ([root retainCount] != 1)
      result = -1;
    [root release];
    if ([array retainCount] != 1)
      result = -2;
    [array release];
    if ([string retainCount] != 1 || ![string isEqualToString:@"value"])
      result = -3;
    [string release];
  }
  [pool drain];
  return result;
}

int test_NSEnumerator_allObjects(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSArray *array = [NSArray arrayWithObjects:@"a", @"b", @"c", nil];
  id enumerator = [array objectEnumerator];
  int result = 0;
  if ([enumerator nextObject] != [array objectAtIndex:0])
    result = -1;
  // Only what was not enumerated yet, and nothing is left afterwards.
  NSArray *rest = [enumerator allObjects];
  if ([rest count] != 2 || [rest objectAtIndex:1] != [array objectAtIndex:2])
    result = -2;
  if ([enumerator nextObject] || [[enumerator allObjects] count] != 0)
    result = -3;
  [pool drain];
  return result;
}

int test_stringByAppending_is_autoreleased(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSString *appended = [[@"ab" stringByAppendingString:@"cd"] retain];
  NSString *formatted = [[@"ab" stringByAppendingFormat:@"%d", 12] retain];
  [pool drain];
  int result = 0;
  if ([appended retainCount] != 1 || [formatted retainCount] != 1)
    result = -1;
  else if (![appended isEqualToString:@"abcd"] ||
           ![formatted isEqualToString:@"ab12"])
    result = -2;
  [appended release];
  [formatted release];
  return result;
}

int test_method_signature_of_missing_method(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  InvocationTarget *target = [[InvocationTarget new] autorelease];
  SEL existing = NSSelectorFromString(@"storeValue:");
  SEL missing = NSSelectorFromString(@"thisMethodDoesNotExist:");
  int result = 0;
  if (![target methodSignatureForSelector:existing] ||
      ![InvocationTarget instanceMethodSignatureForSelector:existing] ||
      ![target methodSignatureForSelector:@selector(description)])
    result = -1;
  else if ([target methodSignatureForSelector:missing] ||
           [InvocationTarget instanceMethodSignatureForSelector:missing] ||
           [InvocationTarget instanceMethodSignatureForSelector:NULL])
    result = -2;
  [pool drain];
  return result;
}

int test_NSInvocation() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];

  InvocationTarget *target = [InvocationTarget new];
  NSMethodSignature *sig =
      [NSMethodSignature signatureWithObjCTypes:"v12@0:4@8"];
  NSInvocation *inv = [NSInvocation invocationWithMethodSignature:sig];

  [inv setTarget:target];
  SEL sel = NSSelectorFromString([NSString stringWithUTF8String:"storeValue:"]);
  [inv setSelector:sel];

  // setArgument:atIndex: takes a pointer to the argument value
  NSObject *val = [NSObject new];
  [inv setArgument:&val atIndex:2];
  [inv invoke];

  if (target->receivedValue != val) {
    [pool drain];
    return -1;
  }

  [pool drain];
  return 0;
}

int test_NSInvocation_invokeWithTarget() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];

  InvocationTarget *target1 = [InvocationTarget new];
  InvocationTarget *target2 = [InvocationTarget new];
  NSMethodSignature *sig =
      [NSMethodSignature signatureWithObjCTypes:"v12@0:4@8"];
  NSInvocation *inv = [NSInvocation invocationWithMethodSignature:sig];

  [inv setTarget:target1];
  SEL sel = NSSelectorFromString([NSString stringWithUTF8String:"storeValue:"]);
  [inv setSelector:sel];

  NSObject *val = [NSObject new];
  [inv setArgument:&val atIndex:2];

  // invokeWithTarget: should use target2, not target1
  [inv invokeWithTarget:target2];

  if (target2->receivedValue != val) {
    [pool drain];
    return -1;
  }

  [pool drain];
  return 0;
}

int test_NSInvocation_retainArguments() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];

  // Test 1: object argument is retained by the invocation.
  {
    InvocationTarget *target = [InvocationTarget new];
    NSMethodSignature *sig =
        [NSMethodSignature signatureWithObjCTypes:"v12@0:4@8"];
    NSInvocation *inv = [NSInvocation invocationWithMethodSignature:sig];
    [inv setTarget:target];
    SEL sel =
        NSSelectorFromString([NSString stringWithUTF8String:"storeValue:"]);
    [inv setSelector:sel];

    NSObject *val = [[NSObject alloc] init]; // retainCount = 1
    NSUInteger before = [val retainCount];
    [inv setArgument:&val atIndex:2];
    [inv retainArguments]; // invocation must retain val
    if ([val retainCount] != before + 1) {
      [pool drain];
      return -1;
    }
    // Invoke still works; val is alive because the invocation holds it.
    [inv invoke];
    if (target->receivedValue != val) {
      [pool drain];
      return -2;
    }
    [val release]; // balance our alloc; invocation still holds one ref
  }

  // Test 2: C string argument is copied so the invocation owns the bytes.
  {
    InvocationTarget *target = [InvocationTarget new];
    // "v12@0:4*8" = void, self(@), _cmd(:), const char *(*)
    NSMethodSignature *sig =
        [NSMethodSignature signatureWithObjCTypes:"v12@0:4*8"];
    NSInvocation *inv = [NSInvocation invocationWithMethodSignature:sig];
    [inv setTarget:target];
    SEL sel =
        NSSelectorFromString([NSString stringWithUTF8String:"storeCString:"]);
    [inv setSelector:sel];

    char buf[16];
    strcpy(buf, "hello");
    const char *ptr = buf;
    [inv setArgument:&ptr atIndex:2];
    [inv retainArguments]; // must copy "hello" into invocation-owned memory

    // Overwrite original buffer; invocation must pass its copy, not buf.
    strcpy(buf, "world");

    [inv invoke];
    if (strcmp(target->cstringValue, "hello") != 0) {
      [pool drain];
      return -3;
    }
  }

  // Test 3: invocation keeps @ arg alive after caller drops its reference.
  {
    InvocationTarget *target = [InvocationTarget new];
    NSMethodSignature *sig =
        [NSMethodSignature signatureWithObjCTypes:"v12@0:4@8"];
    NSInvocation *inv = [NSInvocation invocationWithMethodSignature:sig];
    [inv setTarget:target];
    SEL sel =
        NSSelectorFromString([NSString stringWithUTF8String:"storeValue:"]);
    [inv setSelector:sel];

    g_deallocTrackerDidDealloc = NO;
    DeallocTracker *val = [[DeallocTracker alloc] init];
    DeallocTracker *weakVal = val; // un-retained alias
    [inv setArgument:&val atIndex:2];
    [inv retainArguments]; // invocation owns its own reference now
    [val release];         // caller drops its reference
    val = nil;

    // Without the invocation's retain, val would now be deallocated.
    if (g_deallocTrackerDidDealloc) {
      [pool drain];
      return -4;
    }
    [inv invoke];
    if (target->receivedValue != weakVal) {
      [pool drain];
      return -5;
    }
    if (g_deallocTrackerDidDealloc) {
      [pool drain];
      return -6;
    }
  }

  [pool drain];
  return 0;
}

int test_NSInvocation_pointer() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];

  InvocationTarget *target = [InvocationTarget new];
  // "v12@0:4^i8" = void, self(@), _cmd(:), int *(^i)
  NSMethodSignature *sig =
      [NSMethodSignature signatureWithObjCTypes:"v12@0:4^i8"];
  NSInvocation *inv = [NSInvocation invocationWithMethodSignature:sig];

  [inv setTarget:target];
  SEL sel =
      NSSelectorFromString([NSString stringWithUTF8String:"storeIntPtr:"]);
  [inv setSelector:sel];

  int x = 42;
  int *ptr = &x;
  [inv setArgument:&ptr atIndex:2];
  [inv invoke];

  if (target->intValue != 42) {
    [pool drain];
    return -1;
  }

  [pool drain];
  return 0;
}

// The Cocos2D pattern behind Gravity Guy's scene changes: a guest method
// invokes an invocation whose target method is guest code too, and uses the
// return value right away.
@interface InvocationReturnTarget : NSObject {
  NSObject *made;
}
- (id)makeObject;
- (double)scale:(double)value by:(short)factor minus:(signed char)offset;
- (CGRect)rectAt:(CGPoint)origin side:(CGFloat)side;
@end
@implementation InvocationReturnTarget
- (id)makeObject {
  made = [[NSObject new] autorelease];
  return made;
}
- (double)scale:(double)value by:(short)factor minus:(signed char)offset {
  return value * factor - offset;
}
- (CGRect)rectAt:(CGPoint)origin side:(CGFloat)side {
  return (CGRect){origin, {side, side + 1}};
}
@end
@interface NSObject (InvocationReturnTest)
- (NSMethodSignature *)methodSignatureForSelector:(SEL)selector;
@end
@interface NSInvocation (InvocationReturnTest)
- (void)getReturnValue:(void *)buffer;
@end

int test_NSInvocation_return_value(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  InvocationReturnTarget *target =
      [[InvocationReturnTarget new] autorelease];
  int result = 0;

  SEL sel = @selector(makeObject);
  NSInvocation *inv = [NSInvocation
      invocationWithMethodSignature:[target methodSignatureForSelector:sel]];
  [inv setTarget:target];
  [inv setSelector:sel];
  [inv invoke];
  id object = nil;
  [inv getReturnValue:&object];
  if (object == nil || object == target || [object class] != [NSObject class])
    result = -1;

  // Arguments that take two words or less than one
  sel = @selector(scale:by:minus:);
  inv = [NSInvocation
      invocationWithMethodSignature:[target methodSignatureForSelector:sel]];
  double value = 1.5, scaled = 0;
  short factor = -4;
  signed char offset = -1;
  [inv setSelector:sel];
  [inv setArgument:&value atIndex:2];
  [inv setArgument:&factor atIndex:3];
  [inv setArgument:&offset atIndex:4];
  [inv invokeWithTarget:target];
  [inv getReturnValue:&scaled];
  if (result == 0 && scaled != -5.0)
    result = -2;

  // Structs in both directions
  sel = @selector(rectAt:side:);
  inv = [NSInvocation
      invocationWithMethodSignature:[target methodSignatureForSelector:sel]];
  CGPoint origin = {3, 4};
  CGFloat side = 5;
  CGRect rect = {{0, 0}, {0, 0}};
  [inv setSelector:sel];
  [inv setArgument:&origin atIndex:2];
  [inv setArgument:&side atIndex:3];
  [inv invokeWithTarget:target];
  [inv getReturnValue:&rect];
  if (result == 0 && (rect.origin.x != 3 || rect.origin.y != 4 ||
                      rect.size.width != 5 || rect.size.height != 6))
    result = -3;

  [pool drain];
  return result;
}

@interface CharBufferObject : NSObject {
@public
  char *buffer;
  NSUInteger length;

  char *badKeyBuffer;
  NSUInteger badKeyLength;
}
@end

@implementation CharBufferObject
- (instancetype)initWithBytes:(const char *)b length:(NSUInteger)l {
  self = [super init];
  length = l;
  buffer = b;
  badKeyLength = -1;
  badKeyBuffer = b;
  return self;
}

- (void)dealloc {
  free(buffer);
}

- (void)encodeWithCoder:(NSCoder *)coder {
  [coder encodeBytes:buffer
              length:length
              forKey:[NSString stringWithUTF8String:"buffer"]];
}

- (instancetype)initWithCoder:(NSCoder *)coder {
  self = [super init];
  char *temp_buffer =
      [coder decodeBytesForKey:[NSString stringWithUTF8String:"buffer"]
                returnedLength:&length];
  buffer = malloc(length);
  memcpy(buffer, temp_buffer, length);

  badKeyBuffer =
      [coder decodeBytesForKey:[NSString stringWithUTF8String:"badKey"]
                returnedLength:&badKeyLength];

  return self;
}
@end

@interface IntCoderObject : NSObject {
@public
  int value;
}
@end

@implementation IntCoderObject
- (instancetype)initWithValue:(int)v {
  self = [super init];
  value = v;
  return self;
}

- (void)encodeWithCoder:(NSCoder *)coder {
  [coder encodeInt:value forKey:[NSString stringWithUTF8String:"value"]];
}

- (instancetype)initWithCoder:(NSCoder *)coder {
  self = [super init];
  value = [coder decodeIntForKey:[NSString stringWithUTF8String:"value"]];
  return self;
}
@end

int test_NSKeyedArchiver_encodeIntForKey() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];

  int values[] = {12345, 0, -1, -12345, 0x7FFFFFFF, -0x80000000};
  int count = sizeof(values) / sizeof(int);

  for (int i = 0; i < count; i++) {
    IntCoderObject *obj = [[IntCoderObject alloc] initWithValue:values[i]];
    NSData *archivedData = [NSKeyedArchiver archivedDataWithRootObject:obj];
    IntCoderObject *unarchivedObj =
        [NSKeyedUnarchiver unarchiveObjectWithData:archivedData];

    if (unarchivedObj->value != values[i]) {
      [pool drain];
      return -(i + 1);
    }
  }

  [pool drain];
  return 0;
}

int test_NSKeyedArchiver_NSKeyedUnarchiver() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  char buffer[100];
  for (char i = 0; i < 100; i++) {
    buffer[i] = i;
  }
  CharBufferObject *obj = [[CharBufferObject alloc] initWithBytes:buffer
                                                           length:100];
  NSData *archivedData = [NSKeyedArchiver archivedDataWithRootObject:obj];
  CharBufferObject *unarchivedObj =
      [NSKeyedUnarchiver unarchiveObjectWithData:archivedData];
  if (unarchivedObj->length != obj->length) {
    return -1;
  }
  if (memcmp(unarchivedObj->buffer, obj->buffer, 100) != 0) {
    return -2;
  }
  if (unarchivedObj->badKeyLength != 0) {
    return -3;
  }
  if (unarchivedObj->badKeyBuffer != NULL) {
    return -4;
  }
  [pool drain];
  return 0;
}

int test_NSKeyedArchiver_NSDictionary_of_NSArray_of_NSStrings() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];

  NSArray *fruits =
      [NSArray arrayWithObjects:[NSString stringWithUTF8String:"apple"],
                                [NSString stringWithUTF8String:"banana"],
                                [NSString stringWithUTF8String:"cherry"], nil];
  NSArray *colors =
      [NSArray arrayWithObjects:[NSString stringWithUTF8String:"red"],
                                [NSString stringWithUTF8String:"green"],
                                [NSString stringWithUTF8String:"blue"], nil];
  NSArray *values = [NSArray arrayWithObjects:fruits, colors, nil];
  NSArray *keys =
      [NSArray arrayWithObjects:[NSString stringWithUTF8String:"fruits"],
                                [NSString stringWithUTF8String:"colors"], nil];
  NSDictionary *dict = [NSDictionary dictionaryWithObjects:values forKeys:keys];

  NSData *archivedData = [NSKeyedArchiver archivedDataWithRootObject:dict];
  NSDictionary *unarchivedDict =
      [NSKeyedUnarchiver unarchiveObjectWithData:archivedData];

  if (![unarchivedDict isKindOfClass:[NSDictionary class]]) {
    [pool drain];
    return -1;
  }
  if ([unarchivedDict count] != [dict count]) {
    [pool drain];
    return -2;
  }
  if (![unarchivedDict isEqualToDictionary:dict]) {
    [pool drain];
    return -3;
  }

  NSArray *unarchivedFruits =
      [unarchivedDict objectForKey:[NSString stringWithUTF8String:"fruits"]];
  if (![unarchivedFruits isKindOfClass:[NSArray class]]) {
    [pool drain];
    return -4;
  }
  if (![unarchivedFruits isEqualToArray:fruits]) {
    [pool drain];
    return -5;
  }

  NSArray *unarchivedColors =
      [unarchivedDict objectForKey:[NSString stringWithUTF8String:"colors"]];
  if (![unarchivedColors isKindOfClass:[NSArray class]]) {
    [pool drain];
    return -6;
  }
  if (![unarchivedColors isEqualToArray:colors]) {
    [pool drain];
    return -7;
  }

  for (NSUInteger i = 0; i < [unarchivedFruits count]; i++) {
    if (![[unarchivedFruits objectAtIndex:i] isKindOfClass:[NSString class]]) {
      [pool drain];
      return -8;
    }
  }

  [pool drain];
  return 0;
}

// Core Foundation has one immortal object per boolean and per integer from -1
// to 12. A game's animation context outlived its autorelease pool this way.
// https://github.com/swiftlang/swift-corelibs-foundation/blob/main/Sources/CoreFoundation/CFNumber.c
int test_NSNumber_shares_small_integers() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSNumber *seven = [NSNumber numberWithInt:7];
  NSNumber *yes = [NSNumber numberWithBool:YES];
  int cf_value = 7;
  CFNumberRef cf_seven =
      CFNumberCreate(kCFAllocatorDefault, kCFNumberIntType, &cf_value);
  int ok = seven == [NSNumber numberWithInt:7] && (id)cf_seven == seven &&
           yes == (id)kCFBooleanTrue && [NSNumber numberWithInt:0] != yes &&
           [NSNumber numberWithInt:1] != yes;
  CFRelease(cf_seven);
  [pool drain];

  pool = [NSAutoreleasePool new];
  for (int i = 0; i < 100; i++)
    [NSNumber numberWithInt:1000 + i];
  ok = ok && [seven intValue] == 7 && [yes boolValue] &&
       [[NSNumber numberWithInt:-1] intValue] == -1 &&
       [[NSNumber numberWithInt:13] intValue] == 13 &&
       [NSNumber numberWithFloat:7.0f] != seven;
  [pool drain];
  return ok ? 0 : -1;
}

int test_NSNumber_stringValue() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];

  NSNumber *num;
  NSString *result;
  NSString *expected;

  // Bool: YES -> "1"
  num = [NSNumber numberWithBool:YES];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"1"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -1;
  }

  // Bool: NO -> "0"
  num = [NSNumber numberWithBool:NO];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"0"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -2;
  }

  // Int: 0 -> "0"
  num = [NSNumber numberWithInt:0];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"0"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -3;
  }

  // Int: 42 -> "42"
  num = [NSNumber numberWithInt:42];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"42"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -4;
  }

  // Int: -100 -> "-100"
  num = [NSNumber numberWithInt:-100];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"-100"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -5;
  }

  // Int: INT_MAX -> "2147483647"
  num = [NSNumber numberWithInt:2147483647];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"2147483647"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -6;
  }

  // Int: INT_MIN -> "-2147483648"
  num = [NSNumber numberWithInt:-2147483648];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"-2147483648"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -7;
  }

  // LongLong: 0 -> "0"
  num = [NSNumber numberWithLongLong:0LL];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"0"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -8;
  }

  // LongLong: 9999999999 -> "9999999999"
  num = [NSNumber numberWithLongLong:9999999999LL];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"9999999999"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -9;
  }

  // LongLong: -9999999999 -> "-9999999999"
  num = [NSNumber numberWithLongLong:-9999999999LL];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"-9999999999"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -10;
  }

  // UnsignedInt: 0 -> "0"
  num = [NSNumber numberWithUnsignedInt:0U];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"0"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -11;
  }

  // UnsignedLongLong: 0 -> "0"
  num = [NSNumber numberWithUnsignedLongLong:0ULL];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"0"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -12;
  }

  // Float: 0.0 -> "0"
  num = [NSNumber numberWithFloat:0.0f];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"0"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -13;
  }

  // Float: 1.5 -> "1.5"
  num = [NSNumber numberWithFloat:1.5f];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"1.5"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -14;
  }

  // Float: -1.25 -> "-1.25"
  num = [NSNumber numberWithFloat:-1.25f];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"-1.25"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -15;
  }

  // Double: 0.0 -> "0"
  num = [NSNumber numberWithDouble:0.0];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"0"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -16;
  }

  // Double: 1.5 -> "1.5"
  num = [NSNumber numberWithDouble:1.5];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"1.5"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -17;
  }

  // Double: -1.25 -> "-1.25"
  num = [NSNumber numberWithDouble:-1.25];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"-1.25"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -18;
  }

  // Short: 0 -> "0"
  num = [NSNumber numberWithShort:0];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"0"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -19;
  }

  // Short: 100 -> "100"
  num = [NSNumber numberWithShort:100];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"100"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -20;
  }

  // Short: SHRT_MIN -> "-32768"
  num = [NSNumber numberWithShort:-32768];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"-32768"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -21;
  }

  // Short: SHRT_MAX -> "32767"
  num = [NSNumber numberWithShort:32767];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"32767"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -22;
  }

  // UnsignedShort: 0 -> "0"
  num = [NSNumber numberWithUnsignedShort:0];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"0"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -23;
  }

  // Char: 0 -> "0"
  num = [NSNumber numberWithChar:0];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"0"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -24;
  }

  // Char: 65 -> "65"
  num = [NSNumber numberWithChar:65];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"65"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -25;
  }

  // Char: SCHAR_MIN -> "-128"
  num = [NSNumber numberWithChar:-128];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"-128"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -26;
  }

  // Char: SCHAR_MAX -> "127"
  num = [NSNumber numberWithChar:127];
  result = [num stringValue];
  expected = [NSString stringWithUTF8String:"127"];
  if (![result isEqualToString:expected]) {
    [pool drain];
    return -27;
  }

  [pool drain];
  return 0;
}

@interface NotificationObserver : NSObject {
@public
  int receivedCount;
  id lastNotification;
}
- (void)handleNotification:(NSNotification *)notification;
@end

@implementation NotificationObserver
- (void)handleNotification:(NSNotification *)notification {
  receivedCount++;
  [lastNotification release];
  lastNotification = [notification retain];
}
- (void)dealloc {
  [lastNotification release];
  [super dealloc];
}
@end

// When name is nil, the observer should receive notifications of any name.
int test_NSNotificationCenter_addObserver_nilName() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];

  NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
  NotificationObserver *observer = [NotificationObserver new];
  SEL sel = NSSelectorFromString(
      [NSString stringWithUTF8String:"handleNotification:"]);

  [center addObserver:observer selector:sel name:nil object:nil];

  [center postNotificationName:[NSString stringWithUTF8String:"FirstName"]
                        object:nil];
  if (observer->receivedCount != 1) {
    [center removeObserver:observer];
    [observer release];
    [pool drain];
    return -1;
  }

  [center postNotificationName:[NSString stringWithUTF8String:"SecondName"]
                        object:nil];
  if (observer->receivedCount != 2) {
    [center removeObserver:observer];
    [observer release];
    [pool drain];
    return -2;
  }

  // The last notification's name should match the most recently posted one.
  NSString *lastName = [observer->lastNotification name];
  NSString *expectedName = [NSString stringWithUTF8String:"SecondName"];
  if (![lastName isEqualToString:expectedName]) {
    [center removeObserver:observer];
    [observer release];
    [pool drain];
    return -3;
  }

  [center removeObserver:observer];
  [observer release];
  [pool drain];
  return 0;
}

// When name is nil but object is specified, only notifications from that
// sender (with any name) should be delivered to the observer.
int test_NSNotificationCenter_addObserver_nilName_withObject() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];

  NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
  NotificationObserver *observer = [NotificationObserver new];
  SEL sel = NSSelectorFromString(
      [NSString stringWithUTF8String:"handleNotification:"]);

  NSObject *sender = [NSObject new];
  NSObject *otherSender = [NSObject new];

  [center addObserver:observer selector:sel name:nil object:sender];

  // Notification from the matching sender should be delivered, regardless of
  // the notification's name.
  [center postNotificationName:[NSString stringWithUTF8String:"AnyName"]
                        object:sender];
  if (observer->receivedCount != 1) {
    [center removeObserver:observer];
    [sender release];
    [otherSender release];
    [observer release];
    [pool drain];
    return -1;
  }

  // Notification from a different sender should be filtered out, even though
  // name is nil.
  [center postNotificationName:[NSString stringWithUTF8String:"AnyName"]
                        object:otherSender];
  if (observer->receivedCount != 1) {
    [center removeObserver:observer];
    [sender release];
    [otherSender release];
    [observer release];
    [pool drain];
    return -2;
  }

  // A different notification name from the matching sender should still be
  // delivered.
  [center postNotificationName:[NSString stringWithUTF8String:"OtherName"]
                        object:sender];
  if (observer->receivedCount != 2) {
    [center removeObserver:observer];
    [sender release];
    [otherSender release];
    [observer release];
    [pool drain];
    return -3;
  }

  [center removeObserver:observer];
  [sender release];
  [otherSender release];
  [observer release];
  [pool drain];
  return 0;
}

// An observer registered with name=nil should be properly unregistered by
// removeObserver:, so it must not receive any further notifications.
int test_NSNotificationCenter_addObserver_nilName_removeObserver() {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];

  NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
  NotificationObserver *observer = [NotificationObserver new];
  SEL sel = NSSelectorFromString(
      [NSString stringWithUTF8String:"handleNotification:"]);

  [center addObserver:observer selector:sel name:nil object:nil];

  [center postNotificationName:[NSString stringWithUTF8String:"BeforeRemove"]
                        object:nil];
  if (observer->receivedCount != 1) {
    [center removeObserver:observer];
    [observer release];
    [pool drain];
    return -1;
  }

  [center removeObserver:observer];

  [center postNotificationName:[NSString stringWithUTF8String:"AfterRemove"]
                        object:nil];
  if (observer->receivedCount != 1) {
    [observer release];
    [pool drain];
    return -2;
  }

  // Posting under a different name after removal should not deliver either.
  [center postNotificationName:[NSString stringWithUTF8String:"OtherName"]
                        object:nil];
  if (observer->receivedCount != 1) {
    [observer release];
    [pool drain];
    return -3;
  }

  [observer release];
  [pool drain];
  return 0;
}

// https://developer.apple.com/documentation/corefoundation/kcftimezonesystemtimezonedidchangenotification
static int test_CFTimeZone_notification_name(void) {
  CFStringRef name = kCFTimeZoneSystemTimeZoneDidChangeNotification;
  return name && CFEqual(name, CFSTR("kCFTimeZoneSystemTimeZoneDidChangeNotification"))
             ? 0
             : -1;
}

// https://developer.apple.com/documentation/corefoundation/cfuuidcreatestring(_:_:)
static int test_CFUUIDCreateString_ownership(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  CFUUIDRef uuid = CFUUIDCreate(kCFAllocatorDefault);
  CFStringRef text = CFUUIDCreateString(kCFAllocatorDefault, uuid);
  CFRelease(uuid);
  [pool drain];
  int result = text && CFStringGetLength(text) == 36 ? 0 : -1;
  if (text)
    CFRelease(text);
  return result;
}

// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/posix_memalign.3.html
static int test_aligned_heap_allocations(void) {
  const size_t alignment = 16 * 1024;
  const size_t size = 837;
  void *memory = NULL;
  if (posix_memalign(&memory, alignment, size) || !memory)
    return -1;
  if ((uintptr_t)memory % alignment || malloc_size(memory) < size) {
    free(memory);
    return -2;
  }
  memset(memory, 0xa5, size);
  free(memory);

  malloc_zone_t *zone = malloc_default_zone();
  memory = malloc_zone_memalign(zone, alignment, size);
  if (!memory)
    return -3;
  if ((uintptr_t)memory % alignment || malloc_size(memory) < size) {
    malloc_zone_free(zone, memory);
    return -4;
  }
  memset(memory, 0x5a, size);
  malloc_zone_free(zone, memory);
  return 0;
}

@interface FirstDrawView : UIView {
@public
  unsigned draws;
  CGRect drawnRect;
}
@end

@implementation FirstDrawView
- (void)drawRect:(CGRect)rect {
  ++draws;
  drawnRect = rect;
  if (draws == 1) {
    UIView *child = [[UIView alloc] initWithFrame:rect];
    [self addSubview:child];
    [child release];
  }
}
@end

@interface InheritedDrawView : FirstDrawView
@end
@implementation InheritedDrawView
@end

@interface DisplayProbeLayer : CALayer {
@public
  unsigned displays;
}
@end
@implementation DisplayProbeLayer
- (void)display {
  if (++displays == 1)
    [self setNeedsDisplay];
}
@end

// https://developer.apple.com/documentation/uikit/uiview/draw(_:)
// https://developer.apple.com/documentation/quartzcore/calayer/displayifneeded()
static int test_first_view_display(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  CGRect bounds = {{3, 5}, {64, 40}};
  UIView *plain = [[UIView alloc] initWithFrame:bounds];
  InheritedDrawView *view =
      [[InheritedDrawView alloc] initWithFrame:(CGRect){{0, 0}, {0, 0}}];
  CALayer *layer = [view layer];
  int result = 0;
  if ([[plain layer] needsDisplay] || view->draws != 0)
    result = -1;
  [layer displayIfNeeded];
  if (view->draws != 0)
    result = -2;
  [view setBounds:bounds];
  [layer displayIfNeeded];
  [layer displayIfNeeded];
  if (view->draws != 1 || [[view subviews] count] != 1 ||
      view->drawnRect.origin.x != 3 || view->drawnRect.origin.y != 5 ||
      view->drawnRect.size.width != 64 || view->drawnRect.size.height != 40)
    result = -3;
  [view setNeedsDisplay];
  [view setNeedsDisplayInRect:bounds];
  [layer displayIfNeeded];
  if (view->draws != 2)
    result = -4;
  [view release];
  [plain release];

  DisplayProbeLayer *custom = [[DisplayProbeLayer alloc] init];
  [custom setBounds:bounds];
  [custom setNeedsDisplay];
  [custom displayIfNeeded];
  [custom displayIfNeeded];
  [custom displayIfNeeded];
  if (custom->displays != 2)
    result = -5;
  [custom release];
  [pool release];
  return result;
}

@interface LayerTextProbe : UILabel {
@public
  unsigned drawings;
}
@end

@implementation LayerTextProbe
- (void)drawRect:(CGRect)rect {
  ++drawings;
  [super drawRect:rect];
}
@end

// https://developer.apple.com/documentation/quartzcore/calayerdelegate/draw(_:in:)
static int test_label_layer_draws_text(void) {
  LayerTextProbe *label = [[LayerTextProbe alloc]
      initWithFrame:(CGRect){{0, 0}, {100, 30}}];
  [label setText:@"Draw text"];
  [label setTextColor:[UIColor blackColor]];
  [[label layer] displayIfNeeded];
  int result = label->drawings == 1 ? 0 : -1;
  unsigned char pixels[100 * 30 * 4] = {0};
  CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
  CGContextRef context = CGBitmapContextCreate(
      pixels, 100, 30, 8, 100 * 4, space, kCGImageAlphaPremultipliedLast);
  [[label layer] renderInContext:context];
  CGContextRelease(context);
  CGColorSpaceRelease(space);
  [label release];
  if (result != 0)
    return result;
  size_t painted = 0;
  for (size_t i = 3; i < sizeof pixels; i += 4)
    painted += pixels[i] != 0;
  if (painted == 0 || painted == 100 * 30) {
    fprintf(stderr, "Unexpected label pixel coverage: %zu of 3000\n", painted);
    return -2;
  }
  return 0;
}

// A snapshot stays in the receiver's coordinate space and preserves the row
// order of image contents when rendered through a UIKit image context.
static int test_layer_snapshot_coordinates(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
  unsigned char rows[] = {255, 0, 0, 255, 0, 0, 255, 255};
  CGContextRef strip = CGBitmapContextCreate(
      rows, 1, 2, 8, 4, space, kCGImageAlphaPremultipliedLast);
  CGImageRef image = CGBitmapContextCreateImage(strip);
  CGContextRelease(strip);

  CGRect bounds = {{0, 0}, {8, 8}};
  UIView *view = [[UIView alloc] initWithFrame:(CGRect){{42, 60}, {8, 8}}];
  CALayer *tile = [[CALayer alloc] init];
  [tile setFrame:(CGRect){{1, 2}, {4, 4}}];
  [tile setContents:(id)image];
  [[view layer] addSublayer:tile];

  UIGraphicsBeginImageContextWithOptions(bounds.size, NO, 2);
  [[view layer] renderInContext:UIGraphicsGetCurrentContext()];
  UIImage *snapshot = UIGraphicsGetImageFromCurrentImageContext();
  UIGraphicsEndImageContext();
  UIGraphicsBeginImageContextWithOptions(bounds.size, YES, 2);
  [snapshot drawInRect:bounds];
  UIImage *redrawn = UIGraphicsGetImageFromCurrentImageContext();
  UIGraphicsEndImageContext();
  CGImageRelease(image);
  [tile release];
  [view release];
  int result = 0;
  CGImageRef snapshotImage = [redrawn CGImage];
  CGSize snapshotSize = [snapshot size];
  if (snapshotSize.width != 8 || snapshotSize.height != 8 ||
      CGImageGetWidth(snapshotImage) != 16 || CGImageGetHeight(snapshotImage) != 16) {
    result = -1;
  } else {
    // Normalize every platform's image format into known RGBA bytes.
    unsigned char pixels[16 * 16 * 4] = {0};
    CGContextRef target = CGBitmapContextCreate(
        pixels, 16, 16, 8, 16 * 4, space, kCGImageAlphaPremultipliedLast);
    CGContextDrawImage(target, (CGRect){{0, 0}, {16, 16}}, snapshotImage);
    CGContextRelease(target);
    unsigned char *top = &pixels[(5 * 16 + 4) * 4];
    unsigned char *bottom = &pixels[(10 * 16 + 4) * 4];
    if (top[0] < 220 || top[2] > 35 || bottom[2] < 220 || bottom[0] > 35)
      result = -2;
  }
  CGColorSpaceRelease(space);
  [pool drain];
  return result;
}

@interface ButtonFactoryProbe : UIButton
- (int)probe;
@end

@implementation ButtonFactoryProbe
- (int)probe {
  return 42;
}
@end

// https://developer.apple.com/documentation/uikit/uibutton/init(type:)
static int test_button_factory_uses_receiver(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  ButtonFactoryProbe *button =
      [ButtonFactoryProbe buttonWithType:UIButtonTypeCustom];
  int result = [button isKindOfClass:[ButtonFactoryProbe class]] &&
                       [button probe] == 42
                   ? 0
                   : -1;
  [pool drain];
  return result;
}

typedef struct {
  CGFloat top, left, bottom, right;
} ButtonTestInsets;
@interface UIFont : NSObject
+ (instancetype)systemFontOfSize:(CGFloat)size;
- (CGFloat)lineHeight;
@end

// https://developer.apple.com/documentation/uikit/uifont/lineheight
static int test_UIFont_lineHeight(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UIFont *font = [UIFont systemFontOfSize:17];
  CGFloat height = [font lineHeight];
  // It was twice as much once.
  BOOL ok = height >= 17 && height <= 17 * 1.5;
  [pool drain];
  return ok ? 0 : -1;
}

@interface UILabel (ButtonLayoutTest)
- (void)setFont:(UIFont *)font;
@end
@interface UIButton (LayoutTest)
- (UILabel *)titleLabel;
- (UIImageView *)imageView;
- (void)setImage:(UIImage *)image forState:(UIControlState)state;
- (void)setContentHorizontalAlignment:(int)alignment;
- (void)setTitleEdgeInsets:(ButtonTestInsets)insets;
- (void)setTitleShadowColor:(UIColor *)color forState:(UIControlState)state;
- (UIColor *)titleShadowColorForState:(UIControlState)state;
- (void)layoutIfNeeded;
@end

// UIKit keeps its fonts, so an app that doesn't retain one can still use it.
static int test_UIFont_is_shared(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  UIFont *font = [UIFont systemFontOfSize:23];
  [pool drain];
  pool = [[NSAutoreleasePool alloc] init];
  int result = 0;
  if ([UIFont systemFontOfSize:23] != font || ![font isKindOfClass:[UIFont class]])
    result = -1;
  else if ([UIFont systemFontOfSize:24] == font)
    result = -2;
  [pool drain];
  return result;
}

// The title is next to the image, and both are centered together.
// https://developer.apple.com/documentation/uikit/uibutton
static int test_UIButton_image_and_title(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
  CGContextRef context = CGBitmapContextCreate(
      NULL, 20, 10, 8, 20 * 4, space, kCGImageAlphaPremultipliedLast);
  CGImageRef pixels = CGBitmapContextCreateImage(context);
  UIImage *image = [UIImage imageWithCGImage:pixels];
  CGImageRelease(pixels);
  CGContextRelease(context);
  CGColorSpaceRelease(space);

  UIButton *button = [UIButton buttonWithType:UIButtonTypeCustom];
  [button setFrame:(CGRect){{0, 0}, {200, 50}}];
  [button setImage:image forState:UIControlStateNormal];
  int result = 0;
  if ([[button imageView] frame].origin.x != 90)
    result = -1; // only an image
  [button setTitle:@"Skip" forState:UIControlStateNormal];
  CGRect i = [[button imageView] frame], t = [[button titleLabel] frame];
  if (!result && ([[button titleLabel] isHidden] || t.size.width < 10))
    result = -2;
  if (!result && (i.size.width != 20 || t.origin.x < i.origin.x + 20 ||
                  t.origin.x > i.origin.x + 21))
    result = -3;
  float left = i.origin.x, right = 200 - t.origin.x - t.size.width;
  if (!result && (left < right - 2 || left > right + 2))
    result = -4;

  // The layout follows the font of the label.
  float width = t.size.width;
  [[button titleLabel] setFont:[UIFont systemFontOfSize:30]];
  [button layoutIfNeeded];
  if (!result && [[button titleLabel] frame].size.width <= width)
    result = -5;

  // The title gets the space that the image leaves.
  [button setFrame:(CGRect){{0, 0}, {30, 10}}];
  i = [[button imageView] frame], t = [[button titleLabel] frame];
  if (!result && (i.origin.x != 0 || i.size.width != 20 || t.origin.x != 20 ||
                  t.size.width != 10))
    result = -6;

  // A title in front of the image
  [button setFrame:(CGRect){{0, 0}, {200, 50}}];
  [button setContentHorizontalAlignment:1]; // left
  [button setTitleEdgeInsets:(ButtonTestInsets){0, -20, 0, 0}];
  if (!result && ([[button imageView] frame].origin.x != 0 ||
                  [[button titleLabel] frame].origin.x != 0))
    result = -7;

  [button setTitleShadowColor:[UIColor redColor] forState:UIControlStateNormal];
  if (!result && [button titleShadowColorForState:1 /* highlighted */] !=
                     [UIColor redColor])
    result = -8;
  [pool drain];
  return result;
}

// https://developer.apple.com/documentation/quartzcore/cakeyframeanimation
static int test_keyframe_animation_inherits_timing(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  CAKeyframeAnimation *animation =
      [CAKeyframeAnimation animationWithKeyPath:@"opacity"];
  [animation setBeginTime:2.5];
  [animation setRepeatCount:3];
  NSMutableArray *values = [NSMutableArray array];
  [values addObject:[NSNumber numberWithInt:0]];
  [animation setValues:values];
  [values addObject:[NSNumber numberWithInt:1]];
  int result = [animation beginTime] == 2.5 && [animation repeatCount] == 3 &&
                       [[animation values] count] == 1
                   ? 0
                   : -1;
  [pool drain];
  return result;
}

// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/open.2.html
static int test_sandbox_file_permissions(void) {
  char directory[1024], file[1024];
  const char *tmp = getenv("TMPDIR");
  if (!tmp || snprintf(directory, sizeof directory, "%s/modes-%d", tmp, getpid()) >= sizeof directory ||
      snprintf(file, sizeof file, "%s/data", directory) >= sizeof file)
    return -1;
  mode_t old_mask = umask(0027);
  int result = 0, fd = -1;
  struct stat info;
  if (mkdir(directory, 0777) != 0 || lstat(directory, &info) != 0 ||
      (info.st_mode & 0777) != 0750 || info.st_uid != geteuid())
    result = -2;
  else if ((fd = open(file, O_RDWR | O_CREAT | O_EXCL, 0666)) < 0 ||
           fstat(fd, &info) != 0 || (info.st_mode & 0777) != 0640 ||
           info.st_uid != geteuid() || info.st_nlink != 1)
    result = -3;
  else if (chmod(file, 0600) != 0 || fstat(fd, &info) != 0 ||
           (info.st_mode & 0777) != 0600)
    result = -4;
  else if (fchmod(fd, 0400) != 0 || lstat(file, &info) != 0 ||
           (info.st_mode & 0777) != 0400)
    result = -5;
  if (fd >= 0)
    close(fd);
  unlink(file);
  rmdir(directory);
  umask(old_mask);
  return result;
}

// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/dup.2.html
static int test_stdio_descriptor_redirection(void) {
  int ends[2];
  if (pipe(ends) != 0)
    return -1;
  int saved = dup(STDERR_FILENO);
  int flags = fcntl(ends[1], F_GETFL);
  int result = 0;
  struct stat info;
  struct timeval timeout = {0};
  fd_set writable;
  FD_ZERO(&writable);
  FD_SET(STDERR_FILENO, &writable);
  if (saved < 0 || dup2(ends[1], STDERR_FILENO) != STDERR_FILENO)
    result = -2;
  else if (flags < 0 || fstat(STDERR_FILENO, &info) != 0 ||
           !S_ISFIFO(info.st_mode) || isatty(STDERR_FILENO) ||
           select(STDERR_FILENO + 1, NULL, &writable, NULL, &timeout) != 1 ||
           !FD_ISSET(STDERR_FILENO, &writable))
    result = -3;
  else if (fcntl(ends[1], F_SETFL, flags | O_NONBLOCK) != 0 ||
           !(fcntl(STDERR_FILENO, F_GETFL) & O_NONBLOCK) ||
           fcntl(ends[1], F_SETFD, FD_CLOEXEC) != 0 ||
           fcntl(STDERR_FILENO, F_GETFD) != 0)
    result = -4;
  else if (fprintf(stderr, "%s:%d", "pipe", 42) != 7 ||
           fwrite("!", 1, 1, stderr) != 1 || fflush(stderr) != 0)
    result = -5;

  if (saved >= 0) {
    if (dup2(saved, STDERR_FILENO) != STDERR_FILENO)
      result = -6;
    close(saved);
  }
  close(ends[1]);
  char buffer[8];
  if (result == 0 &&
      (read(ends[0], buffer, sizeof buffer) != sizeof buffer ||
       memcmp(buffer, "pipe:42!", sizeof buffer) != 0 ||
       read(ends[0], buffer, 1) != 0))
    result = -7;
  close(ends[0]);
  return result;
}

static void *write_after_yield(void *argument) {
  int fd = *(int *)argument;
  usleep(10000);
  write(fd, "x", 1);
  close(fd);
  return NULL;
}

static int test_pipe_blocking_read(void) {
  int ends[2];
  if (pipe(ends) != 0)
    return -1;
  pthread_t writer;
  if (pthread_create(&writer, NULL, write_after_yield, &ends[1]) != 0) {
    close(ends[0]);
    close(ends[1]);
    return -2;
  }
  char byte;
  int result = read(ends[0], &byte, 1) == 1 && byte == 'x' &&
                       read(ends[0], &byte, 1) == 0
                   ? 0
                   : -3;
  pthread_join(writer, NULL);
  close(ends[0]);
  return result;
}

// clang-format off
// The tests re-ported from the post-merge commits of PR #259 sit after the
// FUNC_DEF table, so they have to be declared before it, like they were
// before the revert.

// The 3.0 SDK stubs omit several CFRunLoopSource symbols. Resolve them as
// older apps do when supporting multiple OS versions.
// https://developer.apple.com/documentation/corefoundation/cfrunloopstop(_:)
struct NestedLoopProbe {
  void *source;
  void (*signal)(void *);
  void (*stop)(CFRunLoopRef);
  int (*run)(CFStringRef, double, Boolean);
  int calls, inner;
};

static void nested_loop_perform(void *info) {
  struct NestedLoopProbe *probe = info;
  if (++probe->calls == 1) {
    probe->signal(probe->source);
    probe->inner = probe->run(CFSTR("NestedProbe"), 0, false);
  } else {
    probe->stop(CFRunLoopGetCurrent());
  }
}

int test_CFRunLoop_nested_stop(void) {
  struct NestedLoopProbe probe = {0};
  probe.signal = dlsym(RTLD_DEFAULT, "CFRunLoopSourceSignal");
  probe.stop = dlsym(RTLD_DEFAULT, "CFRunLoopStop");
  probe.run = dlsym(RTLD_DEFAULT, "CFRunLoopRunInMode");
  void *(*create)(CFAllocatorRef, CFIndex, void *) =
      dlsym(RTLD_DEFAULT, "CFRunLoopSourceCreate");
  void (*add)(CFRunLoopRef, void *, CFStringRef) =
      dlsym(RTLD_DEFAULT, "CFRunLoopAddSource");
  void (*removeSource)(CFRunLoopRef, void *, CFStringRef) =
      dlsym(RTLD_DEFAULT, "CFRunLoopRemoveSource");
  if (!create || !add || !removeSource || !probe.signal || !probe.stop ||
      !probe.run)
    return -1;
  // Version zero CFRunLoopSourceContext, with no ownership callbacks.
  struct {
    CFIndex version;
    void *info;
    void *callbacks[7];
    void (*perform)(void *);
  } context = {0, &probe, {0}, nested_loop_perform};
  probe.source = create(NULL, 0, &context);
  if (!probe.source)
    return -2;
  CFRunLoopRef loop = CFRunLoopGetCurrent();
  CFStringRef mode = CFSTR("NestedProbe");
  add(loop, probe.source, mode);
  probe.signal(probe.source);
  int outer = probe.run(mode, 0, true);
  int next = probe.run(mode, 0, false);
  removeSource(loop, probe.source, mode);
  CFRelease(probe.source);
  // The inner activation stopped, the outer handled its source, and
  // the next zero-duration poll timed out.
  return probe.calls == 2 && probe.inner == 2 && outer == 4 && next == 3 ? 0 : -3;
}

int test_CFRunLoopTimerCreate_callout(void);
int test_libxml_xpath_public_structs(void);
int test_libxml_xpath_scalar_layouts(void);
int test_libxml_xpath_document_and_namespace_nodes(void);
int test_CFRunLoopTimerSetNextFireDate_NSTimer(void);
int test_CFRunLoopContainsTimer(void);
int test_CFURLCreatePropertyFromResource(void);
int test_stat_inode_identifies_file(void);
int test_access_mode_bits_and_TMPDIR(void);
int test_random_device_filesystem(void);
int test_NSPredicate_predicateWithBlock(void);
int test_NSPredicate_format(void);
int test_NSExpression(void);
int test_key_paths(void);
int test_CFSet_CFDictionary_values(void);
int test_CLGeocoder(void);
int test_CALayer_key_paths(void);
int test_NSString_longLongValue(void);
int test_munmap_partial_mapping(void);
int test_mmap_short_length(void);
int test_munmap_rounded_tail(void);
int test_munmap_split_mapping(void);
int test_sys_icache_invalidate(void);
int test_vm_remap_fixed_code_page(void);
int test_vm_map_memory_entry(void);
int test_mach_thread_list(void);
int test_NSUserDefaults_persistentDomain(void);
int test_NSData_base64EncodedStringWithOptions(void);
int test_NSPropertyListSerialization_write(void);
int test_NSString_propertyList(void);
int test_pthread_static_tls(void);
int test_pthread_dynamic_tls(void);
int test_pthread_values_in_thread_structure(void);
int test_UIView_animation_default_delegate_selectors(void);
int test_UIApplication_headless_orientation_and_idle_timer(void);
int test_UIDevice_orientation_notifications(void);
int test_UIWindow_manual_orientation_lock(void);
int test_UIWindow_lazy_root_view(void);
int test_UIViewController_archived_view(void);
int test_status_bar_orientation_during_autorotation(void);
int test_NSData_enumerateByteRanges(void);
int test_CGContextSetBlendMode_fill(void);
int test_glGen_without_context(void);
int test_CFDate(void);
int test_NSBundle_class_paths_for_resources(void);
int test_MPVolumeSettingsAlert(void);
int test_AudioQueue_buffer_capacities(void);
int test_AudioFileStream_wave_pcm_and_openal_static_buffer(void);
int test_ExtAudioFile_audio_file(void);
int test_object_getClassName(void);
int test_OSAtomicQueue(void);
int test_NSDecimalNumber_as_number(void);
int test_AudioConverter_properties(void);
int test_AudioConverter_aac_file(void);
int test_cStringUsingEncoding_padding(void);
#ifndef DEFINE_ME_WHEN_BUILDING_ON_MACOS
int test_OpenAL_source_bank_and_stream(void);
#endif
int test_NSManagedObject_attribute_accessors(void);
int test_NSFetchRequest_predicate_sort_and_limit(void);
int test_NSSortDescriptor_comparator(void);
int test_UITableViewCell_accessories(void);
int test_UITextView_content_size(void);
// clang-format on

int test_munmap_partial_mapping(void) {
  size_t page = (size_t)getpagesize();
  unsigned char *mapping = mmap(NULL, 3 * page, PROT_READ | PROT_WRITE,
                                MAP_PRIVATE | MAP_ANON, -1, 0);
  if (mapping == MAP_FAILED)
    return 1;
  mapping[0] = 42;
  mapping[2 * page] = 73;
  if (munmap(mapping + page, 1))
    return 2;
  void *middle = mmap(mapping + page, page, PROT_READ | PROT_WRITE,
                      MAP_PRIVATE | MAP_ANON, -1, 0);
  int result =
      middle != mapping + page || mapping[0] != 42 || mapping[2 * page] != 73
          ? 3
          : 0;
  if (middle != MAP_FAILED && middle != mapping + page)
    munmap(middle, page);
  if (munmap(mapping, 3 * page) && result == 0)
    result = 4;
  return result;
}

// Darwin maps whole pages even when len is smaller than a page, and rejects
// zero-length mappings.
// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/mmap.2.html
int test_mmap_short_length(void) {
  size_t page = (size_t)getpagesize();
  void *empty = mmap(NULL, 0, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON,
                     -1, 0);
  if (empty != MAP_FAILED) {
    munmap(empty, 0);
    return 1;
  }
  unsigned char *mapping = mmap(NULL, 1, PROT_READ | PROT_WRITE,
                                MAP_PRIVATE | MAP_ANON, -1, 0);
  if (mapping == MAP_FAILED)
    return 2;
  int result = (size_t)mapping % page == 0 ? 0 : 3;
  if (result == 0)
    mapping[page - 1] = 42;
  if (munmap(mapping, 1) && result == 0)
    result = 4;
  return result;
}

// A non-page-multiple mapping still owns its complete last page. Unmapping
// and remapping that page must not disturb the preceding page.
int test_munmap_rounded_tail(void) {
  size_t page = (size_t)getpagesize();
  unsigned char *mapping = mmap(NULL, page + 1, PROT_READ | PROT_WRITE,
                                MAP_PRIVATE | MAP_ANON, -1, 0);
  if (mapping == MAP_FAILED)
    return 1;
  mapping[0] = 42;
  mapping[page] = 73;
  if (munmap(mapping + page, 1)) {
    munmap(mapping, page + 1);
    return 2;
  }
  unsigned char *tail = mmap(mapping + page, page, PROT_READ | PROT_WRITE,
                             MAP_PRIVATE | MAP_ANON, -1, 0);
  int result = 0;
  if (tail != mapping + page)
    result = 3;
  else if (tail[0] != 0 || mapping[0] != 42)
    result = 4;
  if (tail != MAP_FAILED && tail != mapping + page)
    munmap(tail, page);
  if (munmap(mapping, page + 1) && result == 0)
    result = 5;
  return result;
}

// Releasing the pages separately should leave the whole range reusable without
// freeing the second page while it is still in use.
int test_munmap_split_mapping(void) {
  size_t page = (size_t)getpagesize();
  unsigned char *mapping = mmap(NULL, 2 * page, PROT_READ | PROT_WRITE,
                                MAP_PRIVATE | MAP_ANON, -1, 0);
  if (mapping == MAP_FAILED)
    return 1;
  mapping[page] = 73;
  if (munmap(mapping, 1)) {
    munmap(mapping, 2 * page);
    return 2;
  }
  if (mapping[page] != 73) {
    munmap(mapping + page, page);
    return 3;
  }
  if (munmap(mapping + page, 1))
    return 4;
  unsigned char *remapped = mmap(mapping, 2 * page, PROT_READ | PROT_WRITE,
                                 MAP_PRIVATE | MAP_ANON, -1, 0);
  int result = remapped == mapping ? 0 : 5;
  if (remapped != MAP_FAILED) {
    if (result == 0 && (remapped[0] != 0 || remapped[page] != 0))
      result = 6;
    munmap(remapped, 2 * page);
  }
  return result;
}

// Constructors that mutable collections inherit create mutable objects.
// https://developer.apple.com/documentation/foundation/nsarray/1460091-arraywithobject
@interface NSArray (MutableConstructorsTest)
+ (instancetype)arrayWithObject:(id)object;
@end
@interface NSDictionary (MutableConstructorsTest)
+ (instancetype)dictionaryWithObject:(id)object forKey:(id)key;
@end
int test_mutable_collection_constructors(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  int result = 0;
  id object = [[NSObject new] autorelease];
  NSMutableArray *array = [NSMutableArray arrayWithObject:object];
  [array addObject:object];
  if ([array count] != 2)
    result = 1;
  [array removeAllObjects];
  if (result == 0 && [array count] != 0)
    result = 2;
  NSMutableDictionary *dictionary =
      [NSMutableDictionary dictionaryWithObject:object forKey:@"a"];
  [dictionary setObject:object forKey:@"b"];
  if (result == 0 && ([dictionary count] != 2 ||
                      [dictionary objectForKey:@"a"] != object ||
                      [dictionary objectForKey:@"b"] != object))
    result = 3;
  [pool drain];
  return result;
}

@interface NSArray (SharedDomainsTest)
- (BOOL)containsObject:(id)object;
@end

@interface NSUserDefaults (SharedDomainsTest)
+ (void)resetStandardUserDefaults;
- (instancetype)initWithSuiteName:(NSString *)name;
- (void)addSuiteNamed:(NSString *)name;
- (void)removeSuiteNamed:(NSString *)name;
- (void)removePersistentDomainForName:(NSString *)name;
- (void)setPersistentDomain:(NSDictionary *)values forName:(NSString *)name;
- (void)setVolatileDomain:(NSDictionary *)values forName:(NSString *)name;
- (NSDictionary *)volatileDomainForName:(NSString *)name;
- (void)removeVolatileDomainForName:(NSString *)name;
- (NSArray *)volatileDomainNames;
- (NSDictionary *)dictionaryRepresentation;
- (void)setInteger:(NSInteger)value forKey:(NSString *)key;
- (NSInteger)integerForKey:(NSString *)key;
- (id)dataForKey:(NSString *)key;
@end

// A native front end and a game engine can create independent defaults
// objects. In-process visibility must not depend on a disk flush.
// https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/UserDefaults/AboutPreferenceDomains/AboutPreferenceDomains.html
// https://github.com/apple-oss-distributions/CF/blob/main/CFApplicationPreferences.c
// https://github.com/swiftlang/swift-corelibs-foundation/blob/main/Sources/Foundation/UserDefaults.swift
// https://github.com/touchHLE/touchHLE/blob/trunk/src/frameworks/foundation/ns_user_defaults.rs
// https://developer.apple.com/documentation/foundation/userdefaults/addsuite(named:)
// https://developer.apple.com/documentation/foundation/userdefaults/volatiledomainnames
int test_NSUserDefaults_shared_domains(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSString *key = @"TestAppSharedSetting";
  NSString *suite = @"org.touchhle.TestApp.SharedSuite";
  NSUserDefaults *reader = [NSUserDefaults new];
  NSUserDefaults *writer = [NSUserDefaults new];
  [writer registerDefaults:@{key : @"12"}];
  [writer setInteger:53 forKey:key];
  [writer release];
  int result = 0;
  if ([reader integerForKey:key] != 53 || [reader dataForKey:key] != nil)
    result = -1;
  NSUserDefaults *later = [NSUserDefaults new];
  if ([later integerForKey:key] != 53 ||
      [[NSUserDefaults standardUserDefaults] integerForKey:key] != 53)
    result = -2;
  [NSUserDefaults resetStandardUserDefaults];
  if ([[NSUserDefaults standardUserDefaults] integerForKey:key] != 53)
    result = -3;
  NSUserDefaults *other = [[NSUserDefaults alloc] initWithSuiteName:suite];
  [other setInteger:77 forKey:key];
  [other setInteger:42 forKey:@"OldSetting"];
  [later addSuiteNamed:suite];
  if ([later integerForKey:key] != 53)
    result = -4;
  [reader removeObjectForKey:key];
  if ([later integerForKey:key] != 77 || [reader integerForKey:key] != 12)
    result = -5;
  [reader setPersistentDomain:@{key : @"88"} forName:suite];
  if ([other integerForKey:key] != 88 || [later integerForKey:key] != 88 ||
      [other objectForKey:@"OldSetting"])
    result = -6;
  NSString *second = @"org.touchhle.TestApp.SecondSuite";
  [reader setPersistentDomain:@{key : @"99"} forName:second];
  [later addSuiteNamed:second];
  if ([later integerForKey:key] != 88 ||
      ![[[later dictionaryRepresentation] objectForKey:key] isEqual:@"88"])
    result = -7;
  [later removeSuiteNamed:suite];
  if ([later integerForKey:key] != 99 || [other integerForKey:key] != 88)
    result = -8;
  [later removeSuiteNamed:second];
  [reader removePersistentDomainForName:second];
  [reader removePersistentDomainForName:suite];
  if ([other integerForKey:key] != 12 || [later integerForKey:key] != 12)
    result = -9;

  NSString *args = @"NSArgumentDomain";
  [reader setInteger:53 forKey:key];
  [reader setVolatileDomain:@{key : @"7"} forName:args];
  if ([reader integerForKey:key] != 7 || [later integerForKey:key] != 53 ||
      ![[reader volatileDomainNames] containsObject:args] ||
      ![[[reader dictionaryRepresentation] objectForKey:key] isEqual:@"7"])
    result = -10;
  [reader setVolatileDomain:@{@"Other" : @"5"} forName:args];
  if ([reader integerForKey:key] != 53 || [later volatileDomainForName:args] ||
      ![[[reader volatileDomainForName:args] objectForKey:@"Other"] isEqual:@"5"])
    result = -11;
  [reader removeVolatileDomainForName:args];
  if ([reader volatileDomainForName:args] || [[reader volatileDomainNames] containsObject:args])
    result = -12;
  [reader removeObjectForKey:key];
  [reader release];
  [later release];
  [other release];
  [pool drain];
  return result;
}

int test_NSUserDefaults_persistentDomain(void) {
  NSUserDefaults *defaults = [NSUserDefaults standardUserDefaults];
  NSString *domain = [[NSBundle mainBundle] bundleIdentifier];
  NSString *key = @"PodroidPersistentDomainTest";
  id previous = [[defaults objectForKey:key] retain];
  [defaults registerDefaults:@{@"PodroidRegisteredOnlyTest" : @"fallback"}];
  [defaults setObject:@"before" forKey:key];
  NSDictionary *snapshot = [[defaults persistentDomainForName:domain] retain];
  int result = 0;
  if (![[snapshot objectForKey:key] isEqual:@"before"])
    result = 1;
  if ([snapshot objectForKey:@"PodroidRegisteredOnlyTest"] != nil)
    result = 2;
  [defaults setObject:@"after" forKey:key];
  if (![[snapshot objectForKey:key] isEqual:@"before"])
    result = 3;
  if ([defaults persistentDomainForName:@"PodroidMissingDomainTest"] != nil)
    result = 4;
  if ([defaults persistentDomainForName:@"NSRegistrationDomain"] != nil)
    result = 5;
  if (previous)
    [defaults setObject:previous forKey:key];
  else
    [defaults removeObjectForKey:key];
  [snapshot release];
  [previous release];
  return result;
}

@interface NSScanner : NSObject
+ (id)scannerWithString:(NSString *)string;
- (BOOL)caseSensitive;
- (void)setCaseSensitive:(BOOL)sensitive;
- (NSUInteger)scanLocation;
- (void)setScanLocation:(NSUInteger)location;
- (BOOL)scanString:(NSString *)string intoString:(NSString **)result;
- (BOOL)scanUpToString:(NSString *)string intoString:(NSString **)result;
- (BOOL)scanInt:(int *)result;
@end

// https://developer.apple.com/documentation/foundation/scanner/casesensitive
// https://github.com/swiftlang/swift-corelibs-foundation/blob/main/Sources/Foundation/Scanner.swift
int test_NSScanner_case_sensitivity(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  NSScanner *scanner = [NSScanner scannerWithString:@"AbC 42 END Tail"];
  NSString *out = @"unchanged";
  int number = 0;
  int result = 0;
  if ([scanner caseSensitive] || ![scanner scanString:@"abc" intoString:&out] ||
      ![out isEqualToString:@"AbC"] || [scanner scanLocation] != 3)
    result = -1;
  [scanner setScanLocation:0];
  [scanner setCaseSensitive:YES];
  out = @"unchanged";
  if (![scanner caseSensitive] || [scanner scanString:@"abc" intoString:&out] ||
      [scanner scanLocation] != 0 || ![out isEqualToString:@"unchanged"])
    result = -2;
  if (![scanner scanString:@"AbC" intoString:NULL] ||
      ![scanner scanInt:&number] || number != 42 || ![scanner caseSensitive])
    result = -3;
  if (![scanner scanUpToString:@"end" intoString:&out] ||
      ![out isEqualToString:@"END Tail"] || ![scanner caseSensitive])
    result = -4;
  [scanner setScanLocation:3];
  [scanner setCaseSensitive:NO];
  if (![scanner scanUpToString:@"end" intoString:&out] ||
      ![out isEqualToString:@"42 "] || [scanner scanLocation] != 7 ||
      [scanner caseSensitive])
    result = -5;
  if (![scanner scanString:@"end" intoString:&out] ||
      ![out isEqualToString:@"END"] || [scanner scanLocation] != 10)
    result = -6;
  // A string scan matches at the current location, never farther ahead.
  [scanner setScanLocation:0];
  if ([scanner scanString:@"42" intoString:NULL] || [scanner scanLocation] != 0)
    result = -7;
  NSScanner *unicode = [NSScanner scannerWithString:@"\u00c9lan!"];
  if (![unicode scanString:@"\u00e9LAN" intoString:&out] ||
      ![out isEqualToString:@"\u00c9lan"] || [unicode scanLocation] != 4)
    result = -8;
  NSScanner *empty = [NSScanner scannerWithString:@""];
  if ([empty scanString:@"" intoString:NULL] || [empty scanUpToString:@"x"
                                                           intoString:NULL])
    result = -9;
  [pool drain];
  return result;
}

int test_objc_struct_return_imp(void);
int test_objc_struct_return_super(void);
int test_NSProcessInfo_allocated_instance(void);
int test_objc_struct_return_imp_initialization(void);
int test_CTFont_registration_names_descriptors(void);
int test_attributed_string_drawing(void);
int test_CTFont_draw_glyphs_bitmap(void);
int test_CTFont_cff_symbol_bitmap(void);
int test_CTFont_descriptor_attribute_merging(void);
int test_CTFontCreateForString(void);
int test_NSString_boundingRectWithSize(void);
int test_CTTypesetter_ranges_utf16_metrics(void);

// CoreFoundation doesn't check the range, and copies the terminating zero.
// https://github.com/swiftlang/swift-corelibs-foundation/blob/main/Sources/CoreFoundation/CFStringEncodings.c
static int test_NSString_getBytes_past_end(void) {
  char buf[12];
  memset(buf, 'x', sizeof(buf));
  NSString *string = @"device";
  if (![string getBytes:buf
               maxLength:10
              usedLength:NULL
                encoding:4
                 options:0
                   range:NSMakeRange(0, 10)
          remainingRange:NULL])
    return 1;
  if (strcmp(buf, "device") || buf[10] != 'x')
    return 2;
  // A range within the string doesn't get a terminator.
  memset(buf, 'x', sizeof(buf));
  [string getBytes:buf
           maxLength:10
          usedLength:NULL
            encoding:4
             options:0
               range:NSMakeRange(0, 6)
      remainingRange:NULL];
  if (memcmp(buf, "devicexx", 8))
    return 3;
  if (CFStringGetBytes((CFStringRef)string, CFRangeMake(2, 8),
                       kCFStringEncodingUTF8, 0, false, (UInt8 *)buf, 10,
                       NULL) < 4)
    return 4;
  if (strcmp(buf, "vice"))
    return 5;
  return 0;
}

// https://github.com/apple-oss-distributions/Libc/blob/main/string/FreeBSD/memccpy.3
// https://github.com/apple-oss-distributions/Libinfo/blob/main/gen.subproj/getprotoent.3
static int test_memccpy_and_protocols(void) {
  char buf[] = "xxxx";
  if (memccpy(buf, "a\0bc", 256, 4) != buf + 2 || memcmp(buf, "a\0xx", 4))
    return 1;
  if (memccpy(buf, "abcd", 'z', 3) || memcmp(buf, "abcx", 4))
    return 2;
  if (memccpy(buf, "z", 'z', 0) || buf[0] != 'a')
    return 3;
  struct protoent *p = getprotobyname("TCP");
  if (!p || p->p_proto != 6 || strcmp(p->p_name, "tcp") || !p->p_aliases)
    return 4;
  p = getprotobynumber(17);
  if (!p || strcmp(p->p_name, "udp") || getprotobyname("no-such-protocol"))
    return 5;
  return 0;
}

#ifndef DEFINE_ME_WHEN_BUILDING_ON_MACOS
// https://developer.apple.com/documentation/gamekit/gksession/disconnecttimeout
// https://developer.apple.com/documentation/mediaplayer/mpmusicplayercontroller/repeatmode
@protocol TestPlayerModes
+ (id)applicationMusicPlayer;
+ (id)systemMusicPlayer;
- (int)repeatMode;
- (void)setRepeatMode:(int)mode;
- (double)disconnectTimeout;
- (void)setDisconnectTimeout:(double)timeout;
@end

static int test_session_and_player_properties(void) {
  id<TestPlayerModes> session = [[objc_getClass("GKSession") alloc] init];
  if ([session disconnectTimeout] != 20.0)
    return 1;
  [session setDisconnectTimeout:2.5];
  if ([session disconnectTimeout] != 2.5)
    return 2;
  [(id)session release];
  Class<TestPlayerModes> cls = objc_getClass("MPMusicPlayerController");
  id<TestPlayerModes> app = [cls applicationMusicPlayer];
  id<TestPlayerModes> system = [cls systemMusicPlayer];
  [app setRepeatMode:2];
  if (!system || [system repeatMode] != 0 || [app repeatMode] != 2)
    return 3;
  [app setRepeatMode:0];
  return 0;
}
#endif

// clang-format off
// Tests marked XFUNC_DEF assert behaviour that PR #259 ("fix testapp
// failures") added and that its revert (24a2107) removed again, because the
// audio work in that PR made Talking Tom Gold Run hang. They are still run and
// reported as XFAIL, but they don't fail the suite; switch them back to
// FUNC_DEF once the non-audio parts of PR #259 are re-applied.
#define FUNC_DEF(func)                                                         \
  { &func, #func, 0 }
#define XFUNC_DEF(func)                                                        \
  { &func, #func, 1 }
struct {
  int (*func)();
  const char *name;
  int known_fail;
} test_func_array[] = {
    FUNC_DEF(test_memccpy_and_protocols),
#ifndef DEFINE_ME_WHEN_BUILDING_ON_MACOS
    FUNC_DEF(test_session_and_player_properties),
#endif
    FUNC_DEF(test_CTFont_registration_names_descriptors),
    FUNC_DEF(test_custom_input_view),
    FUNC_DEF(test_keyboard_notification_order),
    FUNC_DEF(test_url_loading_delegate_queue),
    FUNC_DEF(test_CFString_create_rule),
    FUNC_DEF(test_CGFontGetFontBBox),
    FUNC_DEF(test_attributed_string_drawing),
    FUNC_DEF(test_CTFont_draw_glyphs_bitmap),
    FUNC_DEF(test_CTFont_cff_symbol_bitmap),
    FUNC_DEF(test_CTFont_descriptor_attribute_merging),
    FUNC_DEF(test_NSString_boundingRectWithSize),
    FUNC_DEF(test_NSString_getBytes_past_end),
    FUNC_DEF(test_CTFontCreateForString),
    FUNC_DEF(test_CTTypesetter_ranges_utf16_metrics),
    FUNC_DEF(test_NSScanner_case_sensitivity),
    FUNC_DEF(test_NSProcessInfo_allocated_instance),
    FUNC_DEF(test_objc_struct_return_imp),
    FUNC_DEF(test_objc_struct_return_imp_initialization),
    FUNC_DEF(test_objc_struct_return_super),
#ifndef DEFINE_ME_WHEN_BUILDING_ON_MACOS
    // below tests are failing on macOS,
    // so we skip them
    XFUNC_DEF(test_getcwd_chdir),
    FUNC_DEF(test_synchronized),
    FUNC_DEF(test_read_directory_as_fd),
    FUNC_DEF(test_pthread_get_stacksize_np),
    FUNC_DEF(test_pthread_scheduling_attributes),
    FUNC_DEF(test_pthread_custom_stack),
    FUNC_DEF(test_guest_priority),
    FUNC_DEF(test_sigsuspend),
    FUNC_DEF(test_signal_while_waiting_for_condition),
    FUNC_DEF(test_local_socketpair_stream),
    FUNC_DEF(test_local_socketpair_datagram),
    FUNC_DEF(test_pthread_static_tls),
    FUNC_DEF(test_pthread_dynamic_tls),
    FUNC_DEF(test_pthread_values_in_thread_structure),
    FUNC_DEF(test_cpp_virtual_inheritance),
    FUNC_DEF(test_cpp_string_this_return),
#endif
    FUNC_DEF(test_qsort),
    FUNC_DEF(test_qsort_r),
    XFUNC_DEF(test_vsnprintf),
    XFUNC_DEF(test_sscanf),
    FUNC_DEF(test_swscanf),
    FUNC_DEF(test_realloc),
    FUNC_DEF(test_atof),
    FUNC_DEF(test_strtof),
    FUNC_DEF(test_sem),
    FUNC_DEF(test_mach_semaphore_destroy),
    FUNC_DEF(test_mach_semaphore_handoff),
    FUNC_DEF(test_mtsem),
    FUNC_DEF(test_thread_suspend_resume),
    FUNC_DEF(test_CGAffineTransform),
    FUNC_DEF(test_strncpy),
    FUNC_DEF(test_strncat),
    FUNC_DEF(test_strlcpy),
    FUNC_DEF(test_uname_reports_guest_platform),
    FUNC_DEF(test_arm_cpu_capabilities),
    FUNC_DEF(test_setlocale),
    FUNC_DEF(test_strtoul),
    FUNC_DEF(test_strtol),
    FUNC_DEF(test_dirent),
    FUNC_DEF(test_scandir),
    FUNC_DEF(test_nftw),
    FUNC_DEF(test_glob),
    FUNC_DEF(test_fclose_twice),
    FUNC_DEF(test_NSString_NoCopy_buffer),
    FUNC_DEF(test_SCError),
    FUNC_DEF(test_strerror_r),
    FUNC_DEF(test_CGImageCreate_short_provider),
    FUNC_DEF(test_ctime_r_asctime_r),
    FUNC_DEF(test_pthread_system_tsd),
    FUNC_DEF(test_fnmatch),
    FUNC_DEF(test_strchr),
    FUNC_DEF(test_swprintf),
    FUNC_DEF(test_realpath),
    FUNC_DEF(test_ungetc),
    FUNC_DEF(test_fread_consumes_pushback_as_items),
    FUNC_DEF(test_stdio_macros),
    FUNC_DEF(test_fscanf),
    XFUNC_DEF(test_fscanf_new),
    FUNC_DEF(test_CFStringFind),
    FUNC_DEF(test_strcspn),
    FUNC_DEF(test_mbstowcs),
    FUNC_DEF(test_calculate_expression),
    FUNC_DEF(test_decimal_round_trip),
    FUNC_DEF(test_UIApplication_subclass_storage),
    FUNC_DEF(test_AVPlayerItem_preparation),
    FUNC_DEF(test_AVPlayerLayer_videoGravity),
    FUNC_DEF(test_UITextField_return_in_alert),
    FUNC_DEF(test_UIAlertView),
    FUNC_DEF(test_UIView_move_notifications),
    FUNC_DEF(test_NSAllocateObject_pool),
    FUNC_DEF(test_NSAllocateObject_builtin_superclass),
    FUNC_DEF(test_inflate_window_from_header),
    FUNC_DEF(test_KVC_instance_variables),
    FUNC_DEF(test_KVC_strings_for_scalar_setters),
    FUNC_DEF(test_disabled_ad_classes),
    FUNC_DEF(test_SecKeyRawVerify),
    FUNC_DEF(test_c_locale_codecs_and_collation),
    FUNC_DEF(test_time_format_buffer_limits),
    FUNC_DEF(test_wide_numeric_prefixes),
    FUNC_DEF(test_CFMutableString),
    FUNC_DEF(test_fwrite),
    FUNC_DEF(test_tmpnam_buffers),
    FUNC_DEF(test_tmpfile),
    FUNC_DEF(test_flockfile_basic),
    FUNC_DEF(test_flockfile_recursive),
    FUNC_DEF(test_ftrylockfile_unlocked),
    XFUNC_DEF(test_ftrylockfile_locked_by_other_thread),
    XFUNC_DEF(test_flockfile_blocks_other_thread),
    FUNC_DEF(test_flockfile_io_while_locked),
    FUNC_DEF(test_open),
    FUNC_DEF(test_close),
    FUNC_DEF(test_cond_var),
    FUNC_DEF(test_cond_var_static),
    FUNC_DEF(test_cond_destroy_with_waiter),
    FUNC_DEF(test_cond_timedwait_signaled_before_timeout),
    FUNC_DEF(test_cond_timedwait_past_deadline),
    FUNC_DEF(test_cond_timedwait_broadcast),
    FUNC_DEF(test_cond_timedwait_flag_not_sticky),
    FUNC_DEF(test_cond_timedwait_sibling_not_dropped),
    FUNC_DEF(test_cond_timedwait_relative_keeps_subsecond_timeout),
    FUNC_DEF(test_pthread_mutex_errors),
    FUNC_DEF(test_pthread_mutex_normal),
    FUNC_DEF(test_pthread_mutex_as_signal),
    FUNC_DEF(test_pthread_mutex_recursive_trylock),
    XFUNC_DEF(test_CFMutableDictionary_NullCallbacks),
    XFUNC_DEF(test_CFMutableDictionary_CustomCallbacks_PrimitiveTypes),
    FUNC_DEF(test_CFMutableDictionary_CustomCallbacks_CFTypes),
    FUNC_DEF(test_lrint),
    FUNC_DEF(test_fesetround),
    FUNC_DEF(test_ldexp),
    FUNC_DEF(test_maskrune),
    FUNC_DEF(test_frexpf),
    FUNC_DEF(test_frexp),
    FUNC_DEF(test_mach_wait_until_result),
    FUNC_DEF(test_nanosleep_intervals),
    FUNC_DEF(test_setjmp),
    FUNC_DEF(test_longjmp_zero_and_negative),
    FUNC_DEF(test_setjmp_vfp_preserved),
    FUNC_DEF(test_inet_addr),
    FUNC_DEF(test_inet_ntop),
    FUNC_DEF(test_inet_pton),
    FUNC_DEF(test_CFURL),
    FUNC_DEF(test_CFHost_result_ownership),
    FUNC_DEF(test_CFBitVector_operations),
    FUNC_DEF(test_UITextField_text_snapshot_and_selection),
    FUNC_DEF(test_CFTimeZone_notification_name),
    FUNC_DEF(test_NSNetServices_error_keys),
    FUNC_DEF(test_dictionary_class_keys),
    FUNC_DEF(test_cxa_finalize_callbacks),
    FUNC_DEF(test_CFUUIDCreateString_ownership),
    FUNC_DEF(test_aligned_heap_allocations),
    FUNC_DEF(test_first_view_display),
    FUNC_DEF(test_label_layer_draws_text),
    FUNC_DEF(test_layer_snapshot_coordinates),
    FUNC_DEF(test_button_factory_uses_receiver),
    FUNC_DEF(test_UIButton_image_and_title),
    FUNC_DEF(test_UIFont_is_shared),
    FUNC_DEF(test_keyframe_animation_inherits_timing),
    FUNC_DEF(test_CFNumberCompare_simple),
    FUNC_DEF(test_CFNumber_type_queries),
    FUNC_DEF(test_ObjC_exception_catch_rethrow_cleanup),
    FUNC_DEF(test_ObjC_exception_nested_message_dispatch),
    FUNC_DEF(test_NSString_range_exceptions),
    FUNC_DEF(test_CFNumberCompare_extended),
    FUNC_DEF(test_memset_pattern),
    FUNC_DEF(test_CGGeometry),
    FUNC_DEF(test_CFURLHasDirectoryPath),
    FUNC_DEF(test_CGImage_JPEG),
    FUNC_DEF(test_CGImage_grayscale_PNG),
    FUNC_DEF(test_CGImage_without_alpha),
    FUNC_DEF(test_NSRange_functions),
    FUNC_DEF(test_timegm_utc_conversion),
    FUNC_DEF(test_NSMutableString_deleteCharactersInRange),
    FUNC_DEF(test_NSString_stringByReplacingOccurrencesOfString),
    FUNC_DEF(test_NSString_stringByReplacingOccurrencesOfString_options_range),
    FUNC_DEF(test_NSString_pathWithComponents),
    FUNC_DEF(test_strptime),
    FUNC_DEF(test_strftime),
    FUNC_DEF(test_RespondsToSelector),
    XFUNC_DEF(test_NSKeyedArchiver_encodeIntForKey),
    FUNC_DEF(test_NSKeyedArchiver_NSKeyedUnarchiver),
    FUNC_DEF(test_NSKeyedArchiver_NSDictionary_of_NSArray_of_NSStrings),
    FUNC_DEF(test_AutoreleasePool),
    FUNC_DEF(test_UIColor_equality),
    FUNC_DEF(test_UIFont_lineHeight),
    FUNC_DEF(test_NSNumber_shares_small_integers),
    FUNC_DEF(test_AVAudioPlayer_end_and_position),
    FUNC_DEF(test_NSNumber_stringValue),
    FUNC_DEF(test_NSMethodSignature),
    FUNC_DEF(test_method_signature_of_missing_method),
    FUNC_DEF(test_stringByReplacingCharactersInRange),
    FUNC_DEF(test_stringByAppending_is_autoreleased),
    FUNC_DEF(test_weak_reference_during_dealloc),
    FUNC_DEF(test_NSEnumerator_allObjects),
    FUNC_DEF(test_class_copyMethodList_terminator),
    FUNC_DEF(test_NSJSONSerialization_ownership),
    FUNC_DEF(test_NSInvocation),
    FUNC_DEF(test_NSInvocation_invokeWithTarget),
    FUNC_DEF(test_NSInvocation_retainArguments),
    FUNC_DEF(test_NSInvocation_pointer),
    FUNC_DEF(test_NSInvocation_return_value),
    FUNC_DEF(test_Initialize),
    FUNC_DEF(test_Block_lifetime),
    FUNC_DEF(test_Block_autorelease),
    FUNC_DEF(test_Block_byref_lifetime),
    FUNC_DEF(test_GKLocalPlayer_authenticateWithCompletionHandler),
    FUNC_DEF(test_GKLocalPlayer_authenticateHandler),
    FUNC_DEF(test_GKLocalPlayer_authenticateHandler_clearedByHandler),
    FUNC_DEF(test_GKLocalPlayer_authenticateHandler_clearedByObserver),
    FUNC_DEF(test_NSNotificationCenter_addObserver_nilName),
    FUNC_DEF(test_NSNotificationCenter_addObserver_nilName_withObject),
    FUNC_DEF(test_NSNotificationCenter_addObserver_nilName_removeObserver),
    FUNC_DEF(test_delayed_selector_worker),
    FUNC_DEF(test_performSelectorOnMainThread_mainThreadDeferred),
    FUNC_DEF(test_main_thread_playback),
    FUNC_DEF(test_movie_view_ownership),
    FUNC_DEF(test_movie_stop_notification),
    FUNC_DEF(test_dispatch_main_queue_async),
    FUNC_DEF(test_operation_blocks),
    FUNC_DEF(test_dispatch_objc_ownership),
    FUNC_DEF(test_run_loop_block_modes),
    FUNC_DEF(test_value_transformer_registry),
    FUNC_DEF(test_runtime_import_helpers),
    FUNC_DEF(test_binary_heap_callbacks),
    FUNC_DEF(test_dispatch_main_queue_serial),
    FUNC_DEF(test_dispatch_main_queue_sync),
    FUNC_DEF(test_dispatch_queue_thread_identity),
    FUNC_DEF(test_dispatch_background_async),
    FUNC_DEF(test_dispatch_background_serial),
    FUNC_DEF(test_dispatch_background_deadline),
    FUNC_DEF(test_dispatch_background_group),
    FUNC_DEF(test_dispatch_background_barrier),
    FUNC_DEF(test_dispatch_sync_after_barrier),
    FUNC_DEF(test_dispatch_deferred_queue_lifetime),
    FUNC_DEF(test_CADisplayLink_refresh_clock),
    FUNC_DEF(test_GLKViewController_render_loop),
    FUNC_DEF(test_NSLock_deadlines),
    FUNC_DEF(test_UIApplication_canOpenURL_own_registered_scheme),
    FUNC_DEF(test_NSFileManager_sharedLifetime),
    FUNC_DEF(test_NSBundle_subbundleCacheRetainsAutoreleasedBundle),
    FUNC_DEF(test_NSBundle_resource_subdirectory),
    FUNC_DEF(test_dlsym_executable_exports),
    FUNC_DEF(test_dladdr_image_and_symbols),
    FUNC_DEF(test_libsystem_images),
    FUNC_DEF(test_dlopen_handle_lifetime_and_constants),
    FUNC_DEF(test_core_surface_buffer),
    FUNC_DEF(test_state_of_uikit_superclasses),
    FUNC_DEF(test_GKAchievement),
    FUNC_DEF(test_GKScore_and_GKLeaderboard),
    FUNC_DEF(test_achievement_libraries),
    FUNC_DEF(test_GKViewControllers),
    FUNC_DEF(test_GKMatchmakerViewController),
    FUNC_DEF(test_achievement_library_screens),
    FUNC_DEF(test_view_backing_layer),
    FUNC_DEF(test_UIImage_imageNamed_missing_returns_nil),
    FUNC_DEF(test_UIImage_imageNamed_after_overrelease),
    FUNC_DEF(test_UIImage_failedInitialization),
    FUNC_DEF(test_NSManagedObject_attribute_accessors),
    FUNC_DEF(test_NSFetchRequest_predicate_sort_and_limit),
    FUNC_DEF(test_NSSortDescriptor_comparator),
    FUNC_DEF(test_UITableViewCell_accessories),
    FUNC_DEF(test_UITextView_content_size),
    FUNC_DEF(test_objc_dynamic_class_pair),
    FUNC_DEF(test_UIViewController_nib_name_selection),
    FUNC_DEF(test_UIView_flexible_margins),
    FUNC_DEF(test_UINavigationController_legacy_orientation),
    FUNC_DEF(test_UIWindow_app_rotates_next_view),
    FUNC_DEF(test_UINavigationController_modal_layout),
    FUNC_DEF(test_UINavigationController_replaced_view),
    FUNC_DEF(test_UIViewController_appearance_in_window),
    FUNC_DEF(test_UINib_top_level_objects_exclude_proxies),
    FUNC_DEF(test_UINib_visible_windows_become_key),
    FUNC_DEF(test_archived_view_properties),
    FUNC_DEF(test_web_view_delegate_decides),
    FUNC_DEF(test_table_touch_and_progress),
    FUNC_DEF(test_UITableViewCell_nib_controls),
    XFUNC_DEF(test_CFRunLoopTimerCreate_callout),
    XFUNC_DEF(test_CFRunLoopTimerSetNextFireDate_NSTimer),
    FUNC_DEF(test_CFRunLoopContainsTimer),
    FUNC_DEF(test_CFRunLoop_nested_stop),
    FUNC_DEF(test_CFURLCreatePropertyFromResource),
    FUNC_DEF(test_stat_inode_identifies_file),
    FUNC_DEF(test_sandbox_file_permissions),
    FUNC_DEF(test_stdio_descriptor_redirection),
    FUNC_DEF(test_pipe_blocking_read),
    FUNC_DEF(test_access_mode_bits_and_TMPDIR),
    FUNC_DEF(test_random_device_filesystem),
    FUNC_DEF(test_NSPredicate_predicateWithBlock),
    FUNC_DEF(test_NSPredicate_format),
    FUNC_DEF(test_NSExpression),
    FUNC_DEF(test_key_paths),
    FUNC_DEF(test_CFSet_CFDictionary_values),
    FUNC_DEF(test_CLGeocoder),
    FUNC_DEF(test_CALayer_key_paths),
    FUNC_DEF(test_NSString_longLongValue),
    FUNC_DEF(test_NSData_base64EncodedStringWithOptions),
    FUNC_DEF(test_NSPropertyListSerialization_write),
    FUNC_DEF(test_NSString_propertyList),
    FUNC_DEF(test_munmap_partial_mapping),
    FUNC_DEF(test_mmap_short_length),
    FUNC_DEF(test_munmap_rounded_tail),
    FUNC_DEF(test_munmap_split_mapping),
    FUNC_DEF(test_sys_icache_invalidate),
    FUNC_DEF(test_vm_remap_fixed_code_page),
    FUNC_DEF(test_vm_map_memory_entry),
    FUNC_DEF(test_mach_thread_list),
    FUNC_DEF(test_NSUserDefaults_persistentDomain),
    FUNC_DEF(test_NSUserDefaults_shared_domains),
    FUNC_DEF(test_mutable_collection_constructors),
    FUNC_DEF(test_libxml_xpath_public_structs),
    FUNC_DEF(test_libxml_xpath_scalar_layouts),
    FUNC_DEF(test_libxml_xpath_document_and_namespace_nodes),
    FUNC_DEF(test_UIView_animation_default_delegate_selectors),
    FUNC_DEF(test_UIApplication_headless_orientation_and_idle_timer),
    FUNC_DEF(test_UIDevice_orientation_notifications),
    FUNC_DEF(test_UIWindow_manual_orientation_lock),
    FUNC_DEF(test_UIWindow_lazy_root_view),
    FUNC_DEF(test_UIViewController_archived_view),
    FUNC_DEF(test_status_bar_orientation_during_autorotation),
    FUNC_DEF(test_NSData_enumerateByteRanges),
    FUNC_DEF(test_CGContextSetBlendMode_fill),
    FUNC_DEF(test_glGen_without_context),
    FUNC_DEF(test_CFDate),
    FUNC_DEF(test_NSBundle_class_paths_for_resources),
    FUNC_DEF(test_MPVolumeSettingsAlert),
    FUNC_DEF(test_AudioQueue_buffer_capacities),
    FUNC_DEF(test_AudioFileStream_wave_pcm_and_openal_static_buffer),
    FUNC_DEF(test_ExtAudioFile_audio_file),
    FUNC_DEF(test_object_getClassName),
    FUNC_DEF(test_OSAtomicQueue),
    FUNC_DEF(test_NSDecimalNumber_as_number),
    FUNC_DEF(test_AudioConverter_properties),
    FUNC_DEF(test_AudioConverter_aac_file),
    FUNC_DEF(test_cStringUsingEncoding_padding),
    FUNC_DEF(test_message_forwarding),
    FUNC_DEF(test_NSProxy_grabs_invocations),
    FUNC_DEF(test_dynamic_method_resolution),
    FUNC_DEF(test_NSUndoManager),
    FUNC_DEF(test_NSHashTable_copy_is_independent),
    FUNC_DEF(test_NSData_base64_data),
    FUNC_DEF(test_NSMutableArray_sortUsingDescriptors),
#ifndef DEFINE_ME_WHEN_BUILDING_ON_MACOS
    FUNC_DEF(test_OpenAL_source_bank_and_stream),
#endif
};

// The dispatch tests that used to live here are gone with the revert of
// PR #259 (24a2107), and they cannot be restored on their own: they were left
// behind calling helpers (`check_dispatch_async_global_queue`,
// `current_queue_worker`) and using a `dispatch_queue_t` typedef that the same
// revert deleted, so clang failed to compile TestApp at all. They also assert
// the queue-aware `dispatch_after` that the revert removed, so they would fail
// at runtime even if the declarations came back. Restore them together with
// that machinery, not before it.


// CFRunLoopTimerCreate returns a timer that calls its callout with the
// context's info, first at fireDate, then every interval (never if 0).
// https://developer.apple.com/documentation/corefoundation/1542501-cfrunlooptimercreate
// Heavy Gunner and Illusia drive their game loops with such timers.
static int cf_timer_calls;
static CFRunLoopTimerRef cf_timer_last_timer;
static void cf_timer_callout(CFRunLoopTimerRef timer, void *info) {
  cf_timer_calls += (int)(intptr_t)info;
  cf_timer_last_timer = timer;
}

int test_CFRunLoopTimerCreate_callout(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  CFStringRef mode = CFSTR("TestAppCFTimerMode");
  CFRunLoopTimerContext context = {0};
  context.info = (void *)(intptr_t)1;
  CFRunLoopTimerRef timer =
      CFRunLoopTimerCreate(NULL, CFAbsoluteTimeGetCurrent() + 0.01, 0, 0, 0,
                           cf_timer_callout, &context);
  int result = 0;
  if (timer == NULL || CFRunLoopTimerDoesRepeat(timer) ||
      !CFRunLoopTimerIsValid(timer))
    result = -1;
  CFRunLoopTimerContext same;
  memset(&same, 0xff, sizeof(same));
  CFRunLoopTimerGetContext(timer, &same);
  if (result == 0 && memcmp(&same, &context, sizeof(same)) != 0)
    result = -20;
  CFRunLoopAddTimer(CFRunLoopGetCurrent(), timer, mode);
  cf_timer_calls = 0;
  cf_timer_last_timer = NULL;
  [[NSRunLoop mainRunLoop] runMode:(id)mode
                        beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.1]];
  if (result == 0 && (cf_timer_calls != 1 || cf_timer_last_timer != timer))
    result = -2;
  // A one-shot timer is invalidated after it fires.
  if (result == 0 && CFRunLoopTimerIsValid(timer))
    result = -3;
  CFRelease(timer);

  // A repeating timer keeps firing until it is invalidated.
  context.info = (void *)(intptr_t)10;
  timer = CFRunLoopTimerCreate(NULL, CFAbsoluteTimeGetCurrent() + 0.01, 0.02, 0,
                               0, cf_timer_callout, &context);
  if (result == 0 && (!CFRunLoopTimerDoesRepeat(timer) ||
                      fabs(CFRunLoopTimerGetInterval(timer) - 0.02) > 0.001))
    result = -4;
  CFRunLoopAddTimer(CFRunLoopGetCurrent(), timer, mode);
  cf_timer_calls = 0;
  [[NSRunLoop mainRunLoop] runMode:(id)mode
                        beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.1]];
  if (result == 0 && cf_timer_calls < 20)
    result = -5;
  CFRunLoopTimerInvalidate(timer);
  if (result == 0 && CFRunLoopTimerIsValid(timer))
    result = -6;
  CFRelease(timer);
  [pool drain];
  return result;
}


// CFRunLoopContainsTimer reports whether a timer is currently scheduled in the
// run loop, and invalidating it unschedules it. HYBRID checks this before
// invalidating and releasing its per-stream audio poll timers; a stub that
// always answered false left them scheduled, and they later fired on freed
// audio streams (issue #424).
// https://developer.apple.com/documentation/corefoundation/1542503-cfrunloopcontainstimer
int test_CFRunLoopContainsTimer(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  CFStringRef mode = CFSTR("TestAppContainsTimerMode");
  CFRunLoopTimerContext context = {0};
  CFRunLoopTimerRef timer =
      CFRunLoopTimerCreate(NULL, CFAbsoluteTimeGetCurrent() + 100.0, 0, 0, 0,
                           cf_timer_callout, &context);
  int result = 0;
  if (CFRunLoopContainsTimer(CFRunLoopGetCurrent(), timer, mode))
    result = -1; // not added yet
  CFRunLoopAddTimer(CFRunLoopGetCurrent(), timer, mode);
  if (result == 0 &&
      !CFRunLoopContainsTimer(CFRunLoopGetCurrent(), timer, mode))
    result = -2; // scheduled now
  CFRunLoopTimerInvalidate(timer);
  if (result == 0 &&
      CFRunLoopContainsTimer(CFRunLoopGetCurrent(), timer, mode))
    result = -3; // invalidating removes it from the run loop
  CFRelease(timer);
  [pool drain];
  return result;
}


// CFRunLoopTimer is toll-free bridged to NSTimer, and
// CFRunLoopTimerSetNextFireDate reschedules it like -[NSTimer setFireDate:].
// https://developer.apple.com/documentation/corefoundation/1543570-cfrunlooptimersetnextfiredate
// PAC-MAN Remix schedules each frame this way on a timer whose interval is
// effectively infinite.
int test_CFRunLoopTimerSetNextFireDate_NSTimer(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  PerformSelectorOnMainThreadProbe *probe =
      [[PerformSelectorOnMainThreadProbe alloc] init];
  CFStringRef mode = CFSTR("TestAppNextFireDateMode");
  NSTimer *timer = [NSTimer timerWithTimeInterval:1e9
                                           target:probe
                                         selector:@selector(signal:)
                                         userInfo:nil
                                          repeats:YES];
  CFRunLoopTimerRef cfTimer = (CFRunLoopTimerRef)timer;
  CFRunLoopAddTimer(CFRunLoopGetCurrent(), cfTimer, mode);
  CFAbsoluteTime fireDate = CFAbsoluteTimeGetCurrent() + 0.01;
  CFRunLoopTimerSetNextFireDate(cfTimer, fireDate);
  int result = 0;
  if (fabs(CFRunLoopTimerGetNextFireDate(cfTimer) - fireDate) > 0.001)
    result = -1;
  perform_selector_on_main_thread_calls = 0;
  [[NSRunLoop mainRunLoop] runMode:(id)mode
                        beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.1]];
  if (result == 0 && perform_selector_on_main_thread_calls != 1)
    result = -2;
  [timer invalidate];
  [probe release];
  [pool drain];
  return result;
}


// CFURLCreatePropertyFromResource returns one property of a resource, or
// NULL with a CFURLError. See CFURLAccess.h and
// https://developer.apple.com/documentation/corefoundation/1543376-cfurlcreatepropertyfromresource
// Illusia sizes every resource it loads with kCFURLFileLength.
int test_CFURLCreatePropertyFromResource(void) {
  CFBundleRef mainBundle = CFBundleGetMainBundle();
  CFURLRef url = CFBundleCopyResourceURL(
      mainBundle, CFSTR("test_1x1_black_pixel"), CFSTR("jpg"), NULL);
  if (url == NULL)
    return -1;
  int result = 0;
  SInt32 error = 1;
  CFNumberRef length =
      CFURLCreatePropertyFromResource(NULL, url, kCFURLFileLength, &error);
  SInt32 size = 0;
  if (length == NULL || error != 0 ||
      !CFNumberGetValue(length, kCFNumberSInt32Type, &size) || size != 720)
    result = -2;
  if (length != NULL)
    CFRelease(length);
  CFBooleanRef exists =
      CFURLCreatePropertyFromResource(NULL, url, kCFURLFileExists, NULL);
  if (result == 0 && (exists == NULL || !CFBooleanGetValue(exists)))
    result = -3;
  if (exists != NULL)
    CFRelease(exists);
  CFDictionaryRef properties = NULL;
  if (result == 0 &&
      (!CFURLCreateDataAndPropertiesFromResource(NULL, url, NULL, &properties,
                                                 NULL, &error) ||
       properties == NULL ||
       !CFNumberGetValue(CFDictionaryGetValue(properties, kCFURLFileLength),
                         kCFNumberSInt32Type, &size) ||
       size != 720))
    result = -4;
  if (properties != NULL)
    CFRelease(properties);
  CFRelease(url);

  url = CFURLCreateWithFileSystemPath(NULL, CFSTR("/no/such/file"),
                                      kCFURLPOSIXPathStyle, false);
  error = 0;
  length = CFURLCreatePropertyFromResource(NULL, url, kCFURLFileLength, &error);
  if (result == 0 && (length != NULL || error != kCFURLResourceNotFoundError))
    result = -5;
  exists = CFURLCreatePropertyFromResource(NULL, url, kCFURLFileExists, NULL);
  if (result == 0 && (exists == NULL || CFBooleanGetValue(exists)))
    result = -6;
  if (exists != NULL)
    CFRelease(exists);
  CFRelease(url);
  return result;
}


// Every file has its own serial number, and (st_dev, st_ino) identifies it:
// stat() and fstat() of the same file agree, and different files differ.
// IL2CPP's FileStream enforces FileShare by that pair, so if every file
// reported the same inode, Sponge on the Run's log file open failed with a
// "Sharing violation".
// https://pubs.opengroup.org/onlinepubs/9699919799/basedefs/sys_stat.h.html
int test_stat_inode_identifies_file(void) {
  struct stat jpg_stat, jpg_fstat, ttf_fstat;
  if (stat("test_1x1_black_pixel.jpg", &jpg_stat) != 0)
    return -1;
  int jpg = open("test_1x1_black_pixel.jpg", O_RDONLY);
  int ttf = open("LiberationMono-Regular.ttf", O_RDONLY);
  if (jpg < 0 || ttf < 0)
    return -2;
  int result = 0;
  if (fstat(jpg, &jpg_fstat) != 0 || fstat(ttf, &ttf_fstat) != 0)
    result = -3;
  else if (jpg_stat.st_ino == 0 || jpg_stat.st_ino != jpg_fstat.st_ino ||
           jpg_stat.st_dev != jpg_fstat.st_dev)
    result = -4;
  else if (jpg_fstat.st_dev == ttf_fstat.st_dev &&
           jpg_fstat.st_ino == ttf_fstat.st_ino)
    result = -5;
  close(jpg);
  close(ttf);
  return result;
}
// access() takes F_OK or any combination of R_OK, W_OK and X_OK, and only
// other bits are invalid. iOS also points TMPDIR at the app's writable tmp/
// directory. SQLite picks its temporary directory with exactly these: it
// takes TMPDIR if access(dir, 07) succeeds, else falls back to "." (the
// read-only app bundle), so the Firebase SDK in Subway Surfers 2.1.1 could
// not create its temporary files.
// https://pubs.opengroup.org/onlinepubs/9699919799/functions/access.html
int test_access_mode_bits_and_TMPDIR(void) {
  const char *tmpdir = getenv("TMPDIR");
  if (tmpdir == NULL || tmpdir[0] != '/')
    return -1;
  if (access(tmpdir, R_OK | W_OK | X_OK) != 0)
    return -2;
  if (access(tmpdir, W_OK | X_OK) != 0 || access(tmpdir, F_OK) != 0)
    return -3;
  if (access("test_1x1_black_pixel.jpg", R_OK) != 0)
    return -4;
  errno = 0;
  if (access("test_1x1_black_pixel.jpg", 8) != -1 || errno != EINVAL)
    return -5;
  char path[1024];
  snprintf(path, sizeof(path), "%s/etilqs_access_test", tmpdir);
  FILE *file = fopen(path, "w");
  if (file == NULL)
    return -6;
  fclose(file);
  if (unlink(path) != 0)
    return -7;
  return 0;
}

// predicateWithBlock: evaluates the block, BOOL (^)(id evaluatedObject,
// NSDictionary *bindings), and keeps its own copy of it. The block is built
// by hand like in test_Block_lifetime, since TestApp is built without
// -fblocks.
// https://developer.apple.com/documentation/foundation/nspredicate/1416185-predicatewithblock
@interface NSPredicate : NSObject
+ (id)predicateWithBlock:(id)block;
- (BOOL)evaluateWithObject:(id)object;
- (BOOL)evaluateWithObject:(id)object substitutionVariables:(id)bindings;
@end

struct PredicateTestBlock {
  void *isa;
  unsigned int flags, reserved;
  BOOL (*invoke)(const struct PredicateTestBlock *, id, id);
  const struct TestBlockDescriptor *descriptor;
  id expected;
};
static id predicate_test_last_bindings;
static BOOL predicate_test_invoke(const struct PredicateTestBlock *block,
                                  id object, id bindings) {
  predicate_test_last_bindings = bindings;
  return object == block->expected;
}

int test_random_device_filesystem(void) {
  const char *paths[] = {"/dev/random", "/dev/urandom"};
  for (int i = 0; i < 2; i++) {
    const char *path = paths[i];
    if (access(path, F_OK) != 0 || access(path, R_OK | W_OK) != 0 ||
        access(path, X_OK) != -1 || errno != EACCES)
      return -1;

    struct stat by_path, by_fd;
    if (stat(path, &by_path) != 0 || !S_ISCHR(by_path.st_mode) || by_path.st_size != 0)
      return -2;

    int fd = open(path, O_RDONLY | O_NONBLOCK);
    if (fd < 0)
      return -3;
    if (fstat(fd, &by_fd) != 0 || by_path.st_mode != by_fd.st_mode ||
        by_path.st_ino != by_fd.st_ino || by_path.st_rdev != by_fd.st_rdev) {
      close(fd);
      return -4;
    }
    unsigned char bytes[32];
    if (read(fd, bytes, sizeof(bytes)) != sizeof(bytes)) {
      close(fd);
      return -5;
    }
    int result = write(fd, bytes, sizeof(bytes)) == -1 && errno == EBADF;
    close(fd);
    if (!result)
      return -6;

    fd = open(path, O_RDONLY | O_CREAT | O_EXCL, 0600);
    if (fd >= 0) {
      close(fd);
      return -7;
    }
    if (errno != EEXIST)
      return -7;
  }

  DIR *dir = opendir("/dev");
  if (dir == NULL)
    return -8;
  int found = 0;
  struct dirent *entry;
  while ((entry = readdir(dir)) != NULL) {
    if ((strcmp(entry->d_name, "random") == 0 ||
         strcmp(entry->d_name, "urandom") == 0) && entry->d_type == DT_CHR)
      found++;
  }
  closedir(dir);
  return found == 2 ? 0 : -9;
}

int test_NSPredicate_predicateWithBlock(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  id expected = [[NSObject alloc] init];
  id other = [[NSObject alloc] init];
  const struct TestBlockDescriptor descriptor = {
      0, sizeof(struct PredicateTestBlock), NULL, NULL};
  struct PredicateTestBlock stack = {
      NULL, 0, 0, predicate_test_invoke, &descriptor, expected};
  NSPredicate *predicate = [[NSPredicate predicateWithBlock:(id)&stack] retain];
  // The predicate must have copied the block off the stack.
  memset(&stack, 0, sizeof(stack));
  int result = 0;
  if (![predicate evaluateWithObject:expected])
    result = -1;
  else if ([predicate evaluateWithObject:other])
    result = -2;
  else if (predicate_test_last_bindings != nil)
    result = -3;
  else if (![predicate evaluateWithObject:expected substitutionVariables:other])
    result = -4;
  else if (predicate_test_last_bindings != other)
    result = -5;
  [predicate release];
  [expected release];
  [other release];
  [pool drain];
  return result;
}

// -longLongValue reads a decimal number after leading whitespace, like
// -intValue, and both saturate on overflow.
// https://developer.apple.com/documentation/foundation/nsstring/1414309-longlongvalue
// https://developer.apple.com/documentation/foundation/nsstring/1414104-intvalue
@interface NSString (LongLongValueTest)
- (int)intValue;
- (long long)longLongValue;
- (NSString *)stringByPaddingToLength:(NSUInteger)length
                           withString:(NSString *)padding
                      startingAtIndex:(NSUInteger)index;
@end

int test_NSString_longLongValue(void) {
  if ([@"  -1700000000123abc" longLongValue] != -1700000000123LL)
    return -1;
  if ([@"+42" longLongValue] != 42 || [@"abc" longLongValue] != 0)
    return -2;
  if ([@"99999999999999999999" longLongValue] != LLONG_MAX)
    return -3;
  if ([@"-99999999999999999999" longLongValue] != LLONG_MIN)
    return -4;
  if ([@"99999999999" intValue] != INT_MAX || [@"-99999999999" intValue] != INT_MIN)
    return -5;
  return 0;
}

// base64EncodedStringWithOptions: (iOS 7) returns the Base64 encoding as a
// string. With a line length option, lines are joined by the requested line
// ending, CR LF by default, with none after the last line.
// https://developer.apple.com/documentation/foundation/nsdata/1413546-base64encodedstringwithoptions
@interface NSData (Base64StringTest)
+ (id)dataWithBytes:(const void *)bytes length:(NSUInteger)length;
- (NSString *)base64EncodedStringWithOptions:(NSUInteger)options;
@end

int test_NSData_base64EncodedStringWithOptions(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  int result = 0;
  NSData *foobar = [NSData dataWithBytes:"foobar" length:6];
  unsigned char zeros[60] = {0};
  NSData *long_data = [NSData dataWithBytes:zeros length:sizeof(zeros)];
  // 80 characters: 64 + 16.
  NSString *line = [@"" stringByPaddingToLength:64
                                     withString:@"A"
                                startingAtIndex:0];
  NSString *rest = [@"" stringByPaddingToLength:16
                                     withString:@"A"
                                startingAtIndex:0];
  NSString *crlf = [NSString stringWithFormat:@"%@\r\n%@", line, rest];
  NSString *lf = [NSString stringWithFormat:@"%@\n%@", line, rest];
  if (![[foobar base64EncodedStringWithOptions:0] isEqualToString:@"Zm9vYmFy"])
    result = -1;
  else if (![[[NSData dataWithBytes:"" length:0]
                 base64EncodedStringWithOptions:0] isEqualToString:@""])
    result = -2;
  else if (![[long_data base64EncodedStringWithOptions:1] isEqualToString:crlf])
    result = -3;
  else if (![[long_data base64EncodedStringWithOptions:(1 | 32)]
                 isEqualToString:lf])
    result = -4;
  [pool drain];
  return result;
}
// The common-3.0 SDK omits this interface. Look up the real class at runtime
// and declare the selectors here to preserve their ABI in the test.
@class NSError;
@interface NSObject (TestAppPropertyListSerialization)
+ (NSData *)dataWithPropertyList:(id)plist
                         format:(NSUInteger)format
                        options:(NSUInteger)options
                          error:(NSError **)error;
+ (NSData *)dataFromPropertyList:(id)plist
                         format:(NSUInteger)format
               errorDescription:(NSString **)description;
+ (id)propertyListWithData:(NSData *)data
                  options:(NSUInteger)options
                   format:(NSUInteger *)format
                    error:(NSError **)error;
+ (BOOL)propertyList:(id)plist isValidForFormat:(NSUInteger)format;
@end

@interface NSString (TestAppPropertyList)
- (id)propertyList;
@end

int test_NSString_propertyList(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  const unsigned char expectedBytes[] = {0xde, 0xad};
  NSData *expectedData = [NSData dataWithBytes:expectedBytes length:sizeof(expectedBytes)];
  NSArray *expected = [NSArray arrayWithObjects:@"level", expectedData, nil];
  NSDictionary *decoded = [@"{ progress = (level, <de ad>); }" propertyList];
  NSArray *xml = [@"<?xml version=\"1.0\"?><plist version=\"1.0\">"
                  "<array><string>level</string><data>3q0=</data></array></plist>" propertyList];
  int result = [[decoded objectForKey:@"progress"] isEqual:expected] && [xml isEqual:expected]
                   ? 0
                   : -1;
  [pool drain];
  return result;
}

int test_NSPropertyListSerialization_write(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  Class serialization = objc_getClass("NSPropertyListSerialization");
  enum {
    NSPropertyListOpenStepFormat = 1,
    NSPropertyListXMLFormat_v1_0 = 100,
    NSPropertyListBinaryFormat_v1_0 = 200,
    NSPropertyListImmutable = 0
  };
  int result = 0;
  NSString *text = @"<é &>";
  NSDate *date = [NSDate dateWithTimeIntervalSinceReferenceDate:-123.0];
  NSArray *shared = [NSArray arrayWithObjects:text, date, [NSNumber numberWithBool:YES],
                                              [NSData dataWithBytes:"test" length:4], nil];
  NSDictionary *plist = [NSDictionary dictionaryWithObjectsAndKeys:
      shared, @"first", shared, @"second", nil];
  const NSUInteger formats[] = {NSPropertyListXMLFormat_v1_0,
                                          NSPropertyListBinaryFormat_v1_0};
  for (int i = 0; i < 2 && result == 0; i++) {
    NSError *error = nil;
    NSUInteger detected = 0;
    NSData *data = [serialization dataWithPropertyList:plist
                                                format:formats[i] options:0 error:&error];
    if (!data || error) {
      result = -1;
      break;
    }
    id decoded = [serialization propertyListWithData:data
                          options:NSPropertyListImmutable format:&detected error:&error];
    if (![decoded isEqual:plist] || detected != formats[i] || error) {
      result = -2;
      break;
    }
    // CoreFoundation creates mutable containers in any case.
    // https://github.com/swiftlang/swift-corelibs-foundation/blob/main/Sources/CoreFoundation/CFPropertyList.c
    NSMutableArray *nested = [decoded objectForKey:@"first"];
    [nested replaceObjectAtIndex:0 withObject:@"new"];
    [decoded removeObjectForKey:@"second"];
    if (![[nested objectAtIndex:0] isEqual:@"new"] || [decoded count] != 1) {
      result = -4;
      break;
    }
    NSString *description = nil;
    NSData *legacy = [serialization dataFromPropertyList:text
                                        format:formats[i] errorDescription:&description];
    if (!legacy || description ||
        ![[serialization propertyListWithData:legacy
                   options:NSPropertyListImmutable format:&detected error:&error] isEqual:text] ||
        detected != formats[i]) {
      [description release];
      result = -3;
    }
  }
  if (result == 0) {
    NSDictionary *invalid = [NSDictionary dictionaryWithObject:text forKey:[NSNumber numberWithInt:1]];
    NSError *error = nil;
    NSData *data = [serialization dataWithPropertyList:invalid
                                format:NSPropertyListBinaryFormat_v1_0 options:0 error:&error];
    if (data || ![[error domain] isEqualToString:@"NSCocoaErrorDomain"] ||
        [serialization propertyList:invalid isValidForFormat:NSPropertyListBinaryFormat_v1_0]) {
      result = -4;
    }
    Class mutable_array = objc_getClass("NSMutableArray");
    id cycle = [mutable_array array];
    [cycle performSelector:@selector(addObject:) withObject:cycle];
    if ([serialization propertyList:cycle isValidForFormat:NSPropertyListXMLFormat_v1_0]) {
      result = -5;
    }
    [cycle removeAllObjects];
    if (![serialization propertyList:text isValidForFormat:NSPropertyListOpenStepFormat] ||
        [serialization dataWithPropertyList:text
                    format:NSPropertyListOpenStepFormat options:0 error:NULL]) {
      result = -6;
    }
  }
  [pool drain];
  return result;
}

@interface NSNumber (AnimationBlockTest)
- (BOOL)boolValue;
@end

@interface UIView (AnimationBlockTest)
+ (void)beginAnimations:(NSString *)animationID context:(void *)context;
+ (void)commitAnimations;
+ (void)setAnimationDelegate:(id)delegate;
+ (void)setAnimationDuration:(double)duration;
+ (void)setAnimationDelay:(double)delay;
+ (void)setAnimationDidStopSelector:(SEL)selector;
@end

@interface TestUIViewAnimationDelegate : NSObject {
@public
  int startCalls;
  int stopCalls;
  int outerStopCalls;
  int innerStopCalls;
  BOOL sawFadeId;
  BOOL sawFinishedNumber;
  BOOL sawExpectedContext;
}
@end

@implementation TestUIViewAnimationDelegate
- (void)animationWillStart:(NSString *)animationID context:(void *)context {
  if ([animationID isEqualToString:@"fade"] && context == (void *)0x1234) {
    startCalls++;
  }
}
- (void)animationDidStop:(NSString *)animationID
                finished:(NSNumber *)finished
                 context:(void *)context {
  stopCalls++;
  if ([animationID isEqualToString:@"fade"]) {
    sawFadeId = YES;
  }
  if (finished != nil && [finished isKindOfClass:[NSNumber class]] &&
      [finished boolValue]) {
    sawFinishedNumber = YES;
  }
  if (context == (void *)0x1234) {
    sawExpectedContext = YES;
  }
  if ([animationID isEqualToString:@"outer"] && context == (void *)0x1111) {
    outerStopCalls++;
  }
  if ([animationID isEqualToString:@"inner"] && context == (void *)0x2222) {
    innerStopCalls++;
  }
}
@end

int test_UIView_animation_default_delegate_selectors(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  TestUIViewAnimationDelegate *delegate =
      [[TestUIViewAnimationDelegate alloc] init];

  // Test default animationWillStart:context: and
  // animationDidStop:finished:context: when delegate is set without calling
  // setAnimationWillStartSelector: / setAnimationDidStopSelector:.
  [UIView beginAnimations:@"fade" context:(void *)0x1234];
  [UIView setAnimationDelegate:delegate];
  [UIView setAnimationDuration:0.0];
  [UIView setAnimationDelay:0.01];
  [UIView commitAnimations];

  if (delegate->startCalls != 1) {
    [delegate release];
    [pool drain];
    return -1;
  }

  // Explicitly passing NULL must suppress the default did-stop selector.
  [UIView beginAnimations:@"suppressed" context:(void *)0x5678];
  [UIView setAnimationDelegate:delegate];
  [UIView setAnimationDuration:0.0];
  [UIView setAnimationDidStopSelector:NULL];
  [UIView commitAnimations];

  // Nested animation blocks must preserve both outer and inner callbacks.
  [UIView beginAnimations:@"outer" context:(void *)0x1111];
  [UIView setAnimationDelegate:delegate];
  [UIView setAnimationDuration:0.0];
  [UIView beginAnimations:@"inner" context:(void *)0x2222];
  [UIView setAnimationDelegate:delegate];
  [UIView setAnimationDuration:0.0];
  [UIView commitAnimations];
  [UIView commitAnimations];

  for (int i = 0; i < 40 && delegate->stopCalls < 3; i++) {
    [[NSRunLoop mainRunLoop] runMode:NSDefaultRunLoopMode
                          beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.05]];
  }

  int result = 0;
  if (delegate->stopCalls != 3 || !delegate->sawFadeId ||
      !delegate->sawFinishedNumber || !delegate->sawExpectedContext ||
      delegate->outerStopCalls != 1 || delegate->innerStopCalls != 1) {
    result = -2;
  }

  [delegate release];
  [pool drain];
  return result;
}

@interface UIApplication (HeadlessTest)
- (NSInteger)statusBarOrientation;
- (void)setStatusBarOrientation:(NSInteger)orientation;
- (BOOL)isIdleTimerDisabled;
- (void)setIdleTimerDisabled:(BOOL)disabled;
@end

@interface UIDevice : NSObject
+ (instancetype)currentDevice;
- (NSInteger)orientation;
- (void)setOrientation:(NSInteger)orientation;
- (void)beginGeneratingDeviceOrientationNotifications;
- (void)endGeneratingDeviceOrientationNotifications;
- (BOOL)isGeneratingDeviceOrientationNotifications;
@end

extern NSString *const UIDeviceOrientationDidChangeNotification;

int test_UIApplication_headless_orientation_and_idle_timer(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  UIApplication *application = [UIApplication sharedApplication];
  BOOL owns_app = NO;
  if (application == nil) {
    application = [[UIApplication alloc] init];
    owns_app = YES;
  }
  if (application == nil) {
    [pool drain];
    return -1;
  }
  [application setStatusBarOrientation:4];
  if ([application statusBarOrientation] != 4) {
    if (owns_app) {
      [application release];
    }
    [pool drain];
    return -2;
  }
  [application setIdleTimerDisabled:YES];
  if (![application isIdleTimerDisabled]) {
    if (owns_app) {
      [application release];
    }
    [pool drain];
    return -3;
  }
  if (owns_app) {
    [application release];
  }
  [pool drain];
  return 0;
}

// https://web.archive.org/web/20130521091733/http://developer.apple.com/library/ios/documentation/uikit/reference/UIDevice_Class/Reference/UIDevice.html
int test_UIDevice_orientation_notifications(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UIDevice *device = [UIDevice currentDevice];
  UIApplication *app = [UIApplication sharedApplication];
  NSInteger previousStatus = [app statusBarOrientation];
  NotificationObserver *observer = [NotificationObserver new];
  NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
  [center addObserver:observer selector:@selector(handleNotification:)
                name:UIDeviceOrientationDidChangeNotification object:device];
  int result = [device orientation] == 0 ? 0 : -1;
  [device beginGeneratingDeviceOrientationNotifications];
  [device beginGeneratingDeviceOrientationNotifications];
  NSInteger previousPose = [device orientation];
  NSInteger target = previousPose == 3 ? 4 : 3;
  [device endGeneratingDeviceOrientationNotifications];
  [device setOrientation:target];
  [device setOrientation:target];
  if (![device isGeneratingDeviceOrientationNotifications] ||
      [device orientation] != target || observer->receivedCount != 1 ||
      [app statusBarOrientation] != previousStatus)
    result = -2;
  [app setStatusBarOrientation:2];
  if ([device orientation] != target || observer->receivedCount != 1)
    result = -3;
  [device endGeneratingDeviceOrientationNotifications];
  [device setOrientation:previousPose];
  if ([device isGeneratingDeviceOrientationNotifications] ||
      [device orientation] != 0 || observer->receivedCount != 1)
    result = -4;
  [app setStatusBarOrientation:previousStatus];
  [center removeObserver:observer];
  [observer release];
  [pool drain];
  return result;
}

// https://developer.apple.com/documentation/mediaplayer/mpvolumesettingsalertisvisible()
int test_MPVolumeSettingsAlert(void) {
  void (*show)(void) = dlsym(RTLD_DEFAULT, "MPVolumeSettingsAlertShow");
  void (*hide)(void) = dlsym(RTLD_DEFAULT, "MPVolumeSettingsAlertHide");
  BOOL (*visible)(void) = dlsym(RTLD_DEFAULT, "MPVolumeSettingsAlertIsVisible");
  if (!show || !hide || !visible)
    return -1;
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UIWindow *original = [[[UIApplication sharedApplication] keyWindow] retain];
  UIWindow *window = [[UIWindow alloc] initWithFrame:CGRectMake(0, 0, 320, 480)];
  [window makeKeyAndVisible];
  show();
  show();
  int result = visible() ? 0 : -2;
  hide();
  if (visible())
    result = -3;
  hide();
  [window release];
  [original makeKeyAndVisible];
  [original release];
  [pool drain];
  return result;
}

// A controller whose -loadView creates the window and makes itself the root
// view controller of it, like some games do.
@interface LazyRootController : UIViewController {
 @public
  UIWindow *window;
  int loads;
}
@end
@implementation LazyRootController
- (void)loadView {
  loads++;
  if (loads > 1)
    return;
  window = [[UIWindow alloc] initWithFrame:CGRectMake(0, 0, 320, 480)];
  [window setRootViewController:self];
  UIView *view = [[UIView alloc] initWithFrame:CGRectMake(0, 0, 320, 480)];
  [self setView:view];
  [view release];
}
@end

// The window of a root view controller doesn't need its view until it becomes
// visible, and views that were added in the meantime stay above it.
// https://developer.apple.com/documentation/uikit/uiviewcontroller/view
int test_UIWindow_lazy_root_view(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UIWindow *originalWindow =
      [[[UIApplication sharedApplication] keyWindow] retain];
  int result = 0;

  LazyRootController *controller =
      [[LazyRootController alloc] initWithNibName:nil bundle:nil];
  UIView *view = [controller view];
  if (controller->loads != 1 || [view superview] != nil)
    result = -1;
  [controller->window makeKeyAndVisible];
  if (result == 0 && [view superview] != controller->window)
    result = -2;
  [controller->window release];

  UIWindow *window = [[UIWindow alloc] initWithFrame:CGRectMake(0, 0, 320, 480)];
  UIViewController *plain = [[UIViewController alloc] initWithNibName:nil
                                                               bundle:nil];
  UIView *overlay = [[UIView alloc] initWithFrame:CGRectMake(0, 0, 10, 10)];
  [window setRootViewController:plain];
  if (result == 0 && [plain isViewLoaded])
    result = -3;
  [window addSubview:overlay];
  [window setHidden:NO];
  NSArray *subviews = [window subviews];
  if (result == 0 && ([subviews count] != 2 ||
                      [subviews objectAtIndex:0] != [plain view] ||
                      [subviews objectAtIndex:1] != overlay))
    result = -4;
  [overlay release];
  [plain release];
  [window release];
  [controller release];

  // A window from a nib loads the view at once, but doesn't show it yet.
  NSObject *owner = [NSObject new];
  UIWindow *hidden = [[[NSBundle mainBundle] loadNibNamed:@"LaunchWindows"
                                                    owner:owner
                                                  options:nil] objectAtIndex:1];
  plain = [[UIViewController alloc] initWithNibName:nil bundle:nil];
  [hidden setRootViewController:plain];
  if (result == 0 && (![plain isViewLoaded] || [[plain view] superview] != nil))
    result = -5;
  [hidden setHidden:NO];
  if (result == 0 && [[plain view] superview] != hidden)
    result = -6;
  [hidden setHidden:YES];
  [hidden setRootViewController:nil];
  [plain release];
  [owner release];
  [originalWindow makeKeyAndVisible];
  [originalWindow release];
  [pool drain];
  return result;
}

@interface ArchivedViewCoder : NSObject {
 @public
  UIView *view;
}
@end
@implementation ArchivedViewCoder
- (id)decodeObjectForKey:(NSString *)key {
  return [key isEqualToString:@"UIView"] ? view : nil;
}
@end

@interface ArchivedViewController : UIViewController {
 @public
  int loads;
}
@end
@implementation ArchivedViewController
- (void)viewDidLoad {
  loads++;
}
@end

// A nib can contain a view inside its controller. -viewDidLoad is called for
// it like for any other view, once the view is needed.
// https://developer.apple.com/documentation/uikit/uiviewcontroller/viewdidload()
int test_UIViewController_archived_view(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  ArchivedViewCoder *coder = [ArchivedViewCoder new];
  coder->view = [[UIView alloc] initWithFrame:CGRectMake(0, 0, 320, 480)];
  ArchivedViewController *controller =
      [[ArchivedViewController alloc] initWithCoder:(id)coder];
  int result = 0;
  if (controller->loads != 0 || [controller isViewLoaded])
    result = -1;
  else if ([controller view] != coder->view || controller->loads != 1)
    result = -2;
  else if ([controller view] != coder->view || controller->loads != 1)
    result = -3;
  [controller release];
  if (result == 0 && [coder->view retainCount] != 1)
    result = -4;
  [coder->view release];
  [coder release];
  [pool drain];
  return result;
}

// Like cocos2d games with their own rotation: refuse every orientation, but
// turn the scene and the status bar to the one that UIKit asks about.
@interface SelfRotatingController : UIViewController {
 @public
  NSInteger asked;
}
@end
@implementation SelfRotatingController
- (BOOL)shouldAutorotateToInterfaceOrientation:(int)orientation {
  asked = orientation;
  [[UIApplication sharedApplication] setStatusBarOrientation:orientation];
  return NO;
}
@end

int test_status_bar_orientation_during_autorotation(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UIApplication *app = [UIApplication sharedApplication];
  NSInteger originalStatus = [app statusBarOrientation];
  UIWindow *originalWindow = [[app keyWindow] retain];
  UIWindow *window = [[UIWindow alloc] initWithFrame:CGRectMake(0, 0, 320, 480)];
  SelfRotatingController *controller =
      [[SelfRotatingController alloc] initWithNibName:nil bundle:nil];
  // Start from an orientation that is not the one of the device.
  [app setStatusBarOrientation:originalStatus == 3 ? 4 : 3];
  [window addSubview:[controller view]];
  [window makeKeyAndVisible];
  int result = 0;
  if (controller->asked == 0)
    result = -1;
  else if ([app statusBarOrientation] != controller->asked)
    result = -2;
  [window release];
  [controller release];
  [originalWindow makeKeyAndVisible];
  [originalWindow release];
  [app setStatusBarOrientation:originalStatus];
  [pool drain];
  return result;
}

// void (^)(const void *bytes, NSRange range, BOOL *stop)
struct ByteRangeBlock {
  void *isa;
  int flags, reserved;
  void (*invoke)(struct ByteRangeBlock *, const void *, NSRange, BOOL *);
  const void *descriptor;
  char copy[8];
  int calls;
};
static void byte_range_invoke(struct ByteRangeBlock *block, const void *bytes,
                              NSRange range, BOOL *stop) {
  block->calls++;
  if (!*stop && range.location + range.length <= sizeof(block->copy))
    memcpy(block->copy + range.location, bytes, range.length);
}

// https://developer.apple.com/documentation/foundation/nsdata/enumeratebytes(_:)
int test_NSData_enumerateByteRanges(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  struct ByteRangeBlock block = {0};
  block.invoke = byte_range_invoke;
  NSData *data = [NSData dataWithBytes:"unity!!" length:8];
  [data enumerateByteRangesUsingBlock:(id)&block];
  int result = 0;
  if (block.calls < 1 || strcmp(block.copy, "unity!!") != 0)
    result = -1;
  block.calls = 0;
  [[NSData data] enumerateByteRangesUsingBlock:(id)&block];
  if (result == 0 && block.calls != 0)
    result = -2;
  [pool drain];
  return result;
}

static unsigned blendResult(CGBlendMode mode, float red, float alpha) {
  unsigned char pixel[4] = {0, 0, 0, 0};
  CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
  CGContextRef context = CGBitmapContextCreate(
      pixel, 1, 1, 8, 4, space, kCGImageAlphaPremultipliedLast);
  CGRect rect = {{0, 0}, {1, 1}};
  CGContextSetRGBFillColor(context, 0, 1, 0, 1);
  CGContextFillRect(context, rect);
  CGContextSetBlendMode(context, mode);
  CGContextSetRGBFillColor(context, red, 0, 0, alpha);
  CGContextFillRect(context, rect);
  CGContextRelease(context);
  CGColorSpaceRelease(space);
  return pixel[0] << 24 | pixel[1] << 16 | pixel[2] << 8 | pixel[3];
}

// https://developer.apple.com/documentation/coregraphics/cgblendmode
int test_CGContextSetBlendMode_fill(void) {
  if (blendResult(kCGBlendModeNormal, 1, 1) != 0xff0000ff)
    return -1;
  // Used to erase a bitmap: neither the color nor its alpha matter.
  if (blendResult(kCGBlendModeClear, 1, 1) != 0)
    return -2;
  if (blendResult(kCGBlendModeCopy, 0, 0) != 0)
    return -3;
  if (blendResult(kCGBlendModeSourceIn, 1, 1) != 0xff0000ff)
    return -4;
  if (blendResult(kCGBlendModeMultiply, 1, 1) != 0x000000ff)
    return -5;
  if (blendResult(kCGBlendModeScreen, 1, 1) != 0xffff00ff)
    return -6;
  return 0;
}

int test_CFDate(void) {
  CFDateRef early = CFDateCreate(NULL, 1000.5);
  CFDateRef late = CFDateCreate(NULL, 3000.75);
  int result = 0;
  if (CFDateGetAbsoluteTime(early) != 1000.5)
    result = -1;
  else if (CFDateGetTimeIntervalSinceDate(late, early) != 2000.25)
    result = -2;
  else if (CFDateCompare(early, late, NULL) != kCFCompareLessThan ||
           CFDateCompare(late, early, NULL) != kCFCompareGreaterThan)
    result = -3;
  CFRelease(early);
  CFRelease(late);
  return result;
}

// The class method searches the directory that it is given.
int test_NSBundle_class_paths_for_resources(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSBundle *bundle = [NSBundle mainBundle];
  NSArray *paths = [NSBundle pathsForResourcesOfType:@"ttf"
                                         inDirectory:[bundle bundlePath]];
  NSString *font = [bundle pathForResource:@"LiberationMono-Regular"
                                    ofType:@"ttf"];
  int result = font != nil && [paths containsObject:font] ? 0 : -1;
  [pool drain];
  return result;
}

int test_UIWindow_manual_orientation_lock(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  UIApplication *app = [UIApplication sharedApplication];
  UIDevice *device = [UIDevice currentDevice];
  [device beginGeneratingDeviceOrientationNotifications];
  NSInteger originalPose = [device orientation];
  NSInteger originalStatus = [app statusBarOrientation];
  UIWindow *originalWindow = [[app keyWindow] retain];
  UIWindow *window = [[UIWindow alloc] initWithFrame:CGRectMake(0, 0, 320, 480)];
  UIViewController *controller = [[UIViewController alloc] initWithNibName:nil bundle:nil];
  [window addSubview:[controller view]];
  [window makeKeyAndVisible];
  [device setOrientation:3];
  [app setStatusBarOrientation:3];
  [device setOrientation:1];
  int result = [device orientation] == 1 && [app statusBarOrientation] == 3 ? 0 : -1;
  [window release];
  [controller release];
  [device endGeneratingDeviceOrientationNotifications];
  [device setOrientation:originalPose];
  [app setStatusBarOrientation:originalStatus];
  [originalWindow makeKeyAndVisible];
  [originalWindow release];
  [pool drain];
  return result;
}

typedef void *TestAudioFileStreamID;
typedef void (*TestAFSPropertyListenerProc)(void *inClientData,
                                            TestAudioFileStreamID inStream,
                                            uint32_t inPropertyID,
                                            uint32_t *ioFlags);
typedef void (*TestAFSPacketsProc)(void *inClientData,
                                   uint32_t inNumberBytes,
                                   uint32_t inNumberPackets,
                                   const void *inInputData,
                                   void *inPacketDescriptions);

extern int32_t AudioFileStreamOpen(void *inClientData,
                                   TestAFSPropertyListenerProc inPropProc,
                                   TestAFSPacketsProc inPacketsProc,
                                   uint32_t inFileTypeHint,
                                   TestAudioFileStreamID *outStream);
extern int32_t AudioFileStreamParseBytes(TestAudioFileStreamID inStream,
                                         uint32_t inDataByteSize,
                                         const void *inData,
                                         uint32_t inFlags);
extern int32_t AudioFileStreamGetProperty(TestAudioFileStreamID inStream,
                                          uint32_t inPropertyID,
                                          uint32_t *ioPropertyDataSize,
                                          void *outPropertyData);
extern int32_t AudioFileStreamClose(TestAudioFileStreamID inStream);
#ifndef DEFINE_ME_WHEN_BUILDING_ON_MACOS
typedef void (*TestALBufferDataStaticProc)(int32_t bid, int32_t format,
                                           const void *data, int32_t size,
                                           int32_t freq);
extern signed char alIsExtensionPresent(const char *extname);
extern void *alcOpenDevice(const char *devicename);
extern signed char alcCloseDevice(void *device);
extern void *alcCreateContext(void *device, const int32_t *attrlist);
extern signed char alcMakeContextCurrent(void *context);
extern void alcDestroyContext(void *context);
extern void *alcGetProcAddress(void *device, const char *funcname);
extern void alGenBuffers(int32_t n, uint32_t *buffers);
extern void alDeleteBuffers(int32_t n, const uint32_t *buffers);
extern void alGetBufferi(uint32_t bid, int32_t param, int32_t *value);
extern void alcGetIntegerv(void *, int32_t, int32_t, int32_t *);
extern int32_t alcGetError(void *);
extern void alGenSources(int32_t, uint32_t *);
extern void alDeleteSources(int32_t, const uint32_t *);
extern void alBufferData(uint32_t, int32_t, const void *, int32_t, int32_t);
extern void alSourceQueueBuffers(uint32_t, int32_t, const uint32_t *);
extern void alGetSourcei(uint32_t, int32_t, int32_t *);
extern void alSourcePlay(uint32_t);
extern void alSourcePause(uint32_t);
extern void alSourceStop(uint32_t);
extern int32_t alGetError(void);

// Apple's alGenSources limits each request separately. Priming a stream
// must preserve the source state until the caller explicitly starts it.
// https://github.com/apple-oss-distributions/OpenAL/blob/main/Source/OpenAL/oalImp.cpp#L2045-L2060
// https://developer.apple.com/library/archive/technotes/tn2199/_index.html
// https://www.openal.org/documentation/openal-1.1-specification.pdf
int test_OpenAL_source_bank_and_stream(void) {
  enum {
    ALC_ATTRIBUTES_SIZE = 0x1002, ALC_ALL_ATTRIBUTES = 0x1003,
    ALC_MONO_SOURCES = 0x1010, AL_FORMAT_MONO16 = 0x1101,
    AL_SOURCE_STATE = 0x1010, AL_INITIAL = 0x1011, AL_PAUSED = 0x1013,
    AL_STOPPED = 0x1014, AL_BUFFERS_QUEUED = 0x1015,
    AL_INVALID_NAME = 0xa001, AL_INVALID_VALUE = 0xa003
  };
  void *device = alcOpenDevice(NULL);
  if (!device)
    return -1;
  (void)alcGetError(device);
  if (alGetError() || alcGetError(device)) {
    alcCloseDevice(device);
    return -9;
  }
  void *context = alcCreateContext(device, NULL);
  if (!context || !alcMakeContextCurrent(context)) {
    if (context)
      alcDestroyContext(context);
    alcCloseDevice(device);
    return -2;
  }

  int result = 0;
  int32_t attrs[256] = {0, -1}, mono = 0;
  alcGetIntegerv(device, ALC_ATTRIBUTES_SIZE, 2, attrs);
  int32_t count = attrs[0];
  if (count < 3 || count > 64 || count % 2 != 1 || attrs[1] != -1) {
    result = -3;
    goto cleanup;
  }
  memset(attrs, 0xff, sizeof(attrs));
  alcGetIntegerv(device, ALC_ALL_ATTRIBUTES, count + 1, attrs);
  for (int i = 0; i < count - 1; i += 2)
    if (attrs[i] == ALC_MONO_SOURCES)
      mono = attrs[i + 1];
  if (mono < 257 || attrs[count - 1] != 0 || attrs[count] != -1) {
    result = -4;
    goto cleanup;
  }

  // The next context on this device must inherit a larger capacity.
  int32_t request[] = {ALC_MONO_SOURCES, 2048, 0};
  void *large = alcCreateContext(device, request);
  void *shared = alcCreateContext(device, NULL);
  alcGetIntegerv(device, ALC_MONO_SOURCES, 1, &mono);
  if (!large || !shared || mono < 2048)
    result = -10;
  if (shared)
    alcDestroyContext(shared);
  if (large)
    alcDestroyContext(large);
  if (result)
    goto cleanup;

  uint32_t bank[1025] = {0}, stream = 0, buffer = 0;
  alGenSources(0, NULL);
  alGenBuffers(0, NULL);
  if (alGetError()) {
    result = -11;
    goto cleanup;
  }
  alGenSources(257, bank);
  if (alGetError() != AL_INVALID_VALUE || bank[0] || bank[256]) {
    result = -12;
    goto cleanup;
  }
  alGenBuffers(1025, bank);
  if (alGetError() != AL_INVALID_VALUE || bank[0] || bank[1024]) {
    result = -13;
    goto cleanup;
  }
  // Host and emulated errors share the first-error-until-read rule.
  int32_t state = 0, queued = 0;
  alGenSources(-1, bank);
  alGetSourcei(0, AL_SOURCE_STATE, &state);
  if (alGetError() != AL_INVALID_VALUE || alGetError()) {
    result = -14;
    goto cleanup;
  }
  alGetSourcei(0, AL_SOURCE_STATE, &state);
  alGenBuffers(1, NULL);
  if (alGetError() != AL_INVALID_NAME || alGetError()) {
    result = -15;
    goto cleanup;
  }
  alGenSources(1, NULL);
  if (alGetError() != AL_INVALID_VALUE) {
    result = -16;
    goto cleanup;
  }

  alGenSources(256, bank);
  alGenSources(1, &stream);
  if (alGetError() || !stream) {
    result = -5;
    goto cleanup;
  }
  static const int16_t pcm[16000] = {0};
  alGenBuffers(1, &buffer);
  alBufferData(buffer, AL_FORMAT_MONO16, pcm, sizeof(pcm), 8000);
  alSourceQueueBuffers(stream, 1, &buffer);
  alGetSourcei(stream, AL_SOURCE_STATE, &state);
  alGetSourcei(stream, AL_BUFFERS_QUEUED, &queued);
  if (alGetError() || state != AL_INITIAL || queued != 1)
    result = -6;
  alSourcePlay(stream);
  alSourcePause(stream);
  alSourceQueueBuffers(stream, 1, &buffer);
  alGetSourcei(stream, AL_SOURCE_STATE, &state);
  if (alGetError() || state != AL_PAUSED)
    result = -7;
  alSourceStop(stream);
  alSourceQueueBuffers(stream, 1, &buffer);
  alGetSourcei(stream, AL_SOURCE_STATE, &state);
  if (alGetError() || state != AL_STOPPED)
    result = -8;
  alDeleteSources(1, &stream);
  alDeleteSources(256, bank);
  alDeleteBuffers(1, &buffer);
cleanup:
  alcMakeContextCurrent(NULL);
  alcDestroyContext(context);
  alcCloseDevice(device);
  return result;
}
#endif

struct TestAudioStreamBasicDescription {
  double mSampleRate;
  uint32_t mFormatID;
  uint32_t mFormatFlags;
  uint32_t mBytesPerPacket;
  uint32_t mFramesPerPacket;
  uint32_t mBytesPerFrame;
  uint32_t mChannelsPerFrame;
  uint32_t mBitsPerChannel;
  uint32_t mReserved;
};

struct TestAQBuffer {
  uint32_t capacity;
  uint8_t *bytes;
  uint32_t size;
  void *user;
  uint32_t packetCapacity;
  void *packets;
  uint32_t packetCount;
};

static void test_aq_callback(void *user, void *queue, struct TestAQBuffer *b) {}

extern int32_t AudioQueueNewOutput(
    const struct TestAudioStreamBasicDescription *,
    void (*)(void *, void *, struct TestAQBuffer *), void *, void *, void *,
    uint32_t, void **);
extern int32_t AudioQueueAllocateBuffer(void *, uint32_t, struct TestAQBuffer **);
extern int32_t AudioQueueAllocateBufferWithPacketDescriptions(
    void *, uint32_t, uint32_t, struct TestAQBuffer **);
extern int32_t AudioQueueFreeBuffer(void *, struct TestAQBuffer *);
extern int32_t AudioQueueDispose(void *, bool);

int test_AudioQueue_buffer_capacities(void) {
  struct TestAudioStreamBasicDescription fmt = {
      44100, 0x6c70636d, 12, 4, 1, 4, 2, 16, 0};
  void *queue = NULL;
  if (AudioQueueNewOutput(&fmt, test_aq_callback, NULL, NULL, NULL, 0, &queue))
    return -1;
  const uint32_t size = 17 * 1024 * 1024;
  struct TestAQBuffer *buffer = NULL;
  int result = 0;
  if (AudioQueueAllocateBuffer(queue, size, &buffer) || !buffer ||
      buffer->capacity != size || !buffer->bytes || buffer->size ||
      buffer->packetCapacity || buffer->packets || buffer->packetCount) {
    result = -2;
  } else {
    buffer->bytes[size - 1] = 0x7f;
    if (AudioQueueFreeBuffer(queue, buffer))
      result = -3;
  }
  if (!AudioQueueAllocateBufferWithPacketDescriptions(queue, 8, UINT32_MAX,
                                                      &buffer) || buffer)
    result = -4;
  if (AudioQueueAllocateBufferWithPacketDescriptions(queue, 64, 3, &buffer) ||
      !buffer || !buffer->packets || buffer->packetCapacity != 3 ||
      buffer->packetCount || buffer->size)
    result = -5;
  AudioQueueDispose(queue, true);
  return result;
}

struct TestAFSProbe {
  struct TestAudioStreamBasicDescription format;
  uint32_t byteCount32;
  uint32_t ready;
  int propCalls;
  int nullFlagsSeen;
  const uint8_t *lastInputPtr;
  uint32_t totalBytes;
  uint32_t totalPackets;
  int nonNullDescsSeen;
  uint8_t copied[32];
};

static void test_afs_prop_listener(void *inClientData,
                                   TestAudioFileStreamID inStream,
                                   uint32_t inPropertyID,
                                   uint32_t *ioFlags) {
  struct TestAFSProbe *p = (struct TestAFSProbe *)inClientData;
  p->propCalls++;
  if (ioFlags == NULL) {
    p->nullFlagsSeen = 1;
    return;
  }
  // Dereference ioFlags to ensure host passes a valid guest pointer.
  volatile uint32_t flagsVal = *ioFlags;
  (void)flagsVal;

  uint32_t sz = 0;
  if (inPropertyID == 0x64666d74u) { // 'dfmt'
    sz = sizeof(p->format);
    AudioFileStreamGetProperty(inStream, inPropertyID, &sz, &p->format);
  } else if (inPropertyID == 0x62636e74u) { // 'bcnt' into 4-byte UInt32
    sz = sizeof(p->byteCount32);
    AudioFileStreamGetProperty(inStream, inPropertyID, &sz, &p->byteCount32);
  } else if (inPropertyID == 0x72656479u) { // 'redy'
    sz = sizeof(p->ready);
    AudioFileStreamGetProperty(inStream, inPropertyID, &sz, &p->ready);
  }
}

static void test_afs_packets_listener(void *inClientData,
                                      uint32_t inNumberBytes,
                                      uint32_t inNumberPackets,
                                      const void *inInputData,
                                      void *inPacketDescriptions) {
  struct TestAFSProbe *p = (struct TestAFSProbe *)inClientData;
  p->lastInputPtr = (const uint8_t *)inInputData;
  if (inPacketDescriptions != NULL) {
    p->nonNullDescsSeen = 1;
  }
  if (p->totalBytes + inNumberBytes <= sizeof(p->copied)) {
    memcpy(p->copied + p->totalBytes, inInputData, inNumberBytes);
  }
  p->totalBytes += inNumberBytes;
  p->totalPackets += inNumberPackets;
}

static void build_test_wav(uint8_t *out, uint16_t bitsPerSample,
                           uint32_t sampleRate, const uint8_t *pcm,
                           uint32_t pcmLen) {
  uint16_t channels = 1;
  uint16_t blockAlign = (uint16_t)(channels * (bitsPerSample / 8));
  uint32_t byteRate = sampleRate * blockAlign;
  uint32_t riffLen = 36 + pcmLen;
  uint32_t fmtLen = 16;
  uint16_t pcmTag = 1;
  memcpy(out + 0, "RIFF", 4);
  memcpy(out + 4, &riffLen, 4);
  memcpy(out + 8, "WAVEfmt ", 8);
  memcpy(out + 16, &fmtLen, 4);
  memcpy(out + 20, &pcmTag, 2);
  memcpy(out + 22, &channels, 2);
  memcpy(out + 24, &sampleRate, 4);
  memcpy(out + 28, &byteRate, 4);
  memcpy(out + 32, &blockAlign, 2);
  memcpy(out + 34, &bitsPerSample, 2);
  memcpy(out + 36, "data", 4);
  memcpy(out + 40, &pcmLen, 4);
  memcpy(out + 44, pcm, pcmLen);
}

// Some apps read a single UTF-16 character as a four-byte wchar_t string.
int test_cStringUsingEncoding_padding(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  int result = 0;
  void *blocks[32];
  for (int i = 0; i < 32; i++) {
    blocks[i] = malloc(16);
    memset(blocks[i], 0xff, 16);
  }
  for (int i = 0; i < 32; i++)
    free(blocks[i]);
  for (int i = 0; i < 32; i++) {
    // NSUnicodeStringEncoding
    const char *string = (const char *)[@"N" cStringUsingEncoding:10];
    uint32_t wide[2];
    memcpy(wide, string, sizeof(wide));
    if (wide[0] != 'N' || wide[1] != 0)
      result = -1;
  }
  [pool drain];
  return result;
}

extern int32_t ExtAudioFileOpenURL(void *url, void **file);
extern int32_t ExtAudioFileGetProperty(void *file, uint32_t property,
                                        uint32_t *size, void *data);
extern int32_t ExtAudioFileDispose(void *file);
extern int32_t AudioFileGetProperty(void *file, uint32_t property, uint32_t *size,
                                     void *data);

// Apple's MyGetOpenALAudioData() gets the duration like this.
// https://developer.apple.com/documentation/audiotoolbox/kextaudiofileproperty_audiofile
int test_ExtAudioFile_audio_file(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  static uint8_t pcm[4000], wav[sizeof(pcm) + 44];
  build_test_wav(wav, 16, 8000, pcm, sizeof(pcm));
  NSString *path = [NSTemporaryDirectory()
      stringByAppendingPathComponent:@"ext_audio_file.wav"];
  FILE *file = fopen([path UTF8String], "wb");
  if (!file)
    return -1;
  fwrite(wav, 1, sizeof(wav), file);
  fclose(file);

  int result = 0;
  void *ext = NULL, *audio_file = NULL, *again = NULL;
  double duration = 0;
  uint32_t size = sizeof(audio_file), again_size = sizeof(again);
  uint32_t duration_size = sizeof(duration);
  if (ExtAudioFileOpenURL((void *)[NSURL fileURLWithPath:path], &ext))
    result = -2;
  else if (ExtAudioFileGetProperty(ext, 'afil', &size, &audio_file) ||
           ExtAudioFileGetProperty(ext, 'afil', &again_size, &again) ||
           !audio_file || audio_file != again)
    result = -3;
  else if (AudioFileGetProperty(audio_file, 'edur', &duration_size, &duration) ||
           duration != 0.25)
    result = -4;
  if (ext && ExtAudioFileDispose(ext) && !result)
    result = -5;
  unlink([path UTF8String]);
  [pool drain];
  return result;
}

extern const char *object_getClassName(id object);
extern const char *class_getName(Class cls);

// The name is a C string which isn't copied for the caller.
// https://developer.apple.com/documentation/objectivec/object_getclassname(_:)
int test_object_getClassName(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSObject *object = [[NSObject new] autorelease];
  NSObject *other = [[NSObject new] autorelease];
  const char *name = object_getClassName(object);
  int result = 0;
  if (!name || strcmp(name, "NSObject"))
    result = -1;
  else if (object_getClassName(other) != name ||
           class_getName(objc_getClass("NSObject")) != name)
    result = -2;
  else if (strcmp(object_getClassName(nil), "nil"))
    result = -3;
  [pool drain];
  return result;
}

typedef struct {
  void *first;
  long count;
} TestQueueHead;
extern void OSAtomicEnqueue(TestQueueHead *list, void *new_element,
                            size_t offset);
extern void *OSAtomicDequeue(TestQueueHead *list, size_t offset);

// "Atomically maintains a LIFO linked list", with the link within the elements
// https://github.com/phracker/MacOSX-SDKs/blob/master/MacOSX10.6.sdk/usr/include/libkern/OSAtomic.h
int test_OSAtomicQueue(void) {
  struct {
    int value;
    void *link;
  } a = {1, NULL}, b = {2, NULL};
  size_t offset = (char *)&a.link - (char *)&a;
  TestQueueHead queue = {NULL, 0};
  if (OSAtomicDequeue(&queue, offset))
    return -1;
  OSAtomicEnqueue(&queue, &a, offset);
  OSAtomicEnqueue(&queue, &b, offset);
  if (OSAtomicDequeue(&queue, offset) != &b)
    return -2;
  if (OSAtomicDequeue(&queue, offset) != &a)
    return -3;
  if (OSAtomicDequeue(&queue, offset))
    return -4;
  if (a.value != 1 || b.value != 2)
    return -5;
  return 0;
}

@interface NSNumber (AsNumberTest)
+ (NSNumber *)numberWithDouble:(double)value;
- (id)initWithUnsignedInteger:(NSUInteger)value;
- (const char *)objCType;
- (void)getValue:(void *)value;
- (int)intValue;
- (float)floatValue;
- (double)doubleValue;
- (unsigned long)unsignedLongValue;
- (unsigned char)unsignedCharValue;
- (NSInteger)compare:(NSNumber *)other;
@end

// NSDecimalNumber is an NSNumber: everything works that works with one, also
// the initializers and mixed comparisons.
// https://developer.apple.com/documentation/foundation/nsdecimalnumber
int test_NSDecimalNumber_as_number(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  // The headers of the test app don't have the class.
  Class decimal_class = objc_getClass("NSDecimalNumber");
  int result = 0;
  NSNumber *decimal = [decimal_class decimalNumberWithString:@"65.5"];
  NSNumber *number = [NSNumber numberWithDouble:65.5];
  double value = 0;
  [decimal getValue:&value];
  if (strcmp([decimal objCType], "d") || value != 65.5)
    result = -1;
  else if ([decimal unsignedLongValue] != 65 ||
           [decimal unsignedCharValue] != 65 || [decimal floatValue] != 65.5f)
    result = -2;
  else if (![decimal isEqual:number] || ![number isEqual:decimal] ||
           [decimal hash] != [number hash])
    result = -3;
  else if ([decimal compare:[NSNumber numberWithInt:66]] !=
               -1 ||
           [[NSNumber numberWithInt:66] compare:decimal] != 1)
    result = -4;
  else if ([[NSNumber numberWithInt:3] hash] !=
           [[NSNumber numberWithDouble:3] hash])
    result = -5;

  decimal = [[[decimal_class alloc] initWithUnsignedInteger:10] autorelease];
  if (!result && ([decimal intValue] != 10 ||
                  ![[decimal description] isEqualToString:@"10"]))
    result = -6;
  decimal = [decimal_class numberWithFloat:2.5f];
  if (!result && [decimal doubleValue] != 2.5)
    result = -7;

  // The value must survive in a property list.
  NSArray *plist = [NSArray
      arrayWithObject:[decimal_class decimalNumberWithString:@"0.25"]];
  NSString *path = [NSTemporaryDirectory()
      stringByAppendingPathComponent:@"decimal_number.plist"];
  if (!result && ![plist writeToFile:path atomically:YES])
    result = -8;
  plist = [NSArray arrayWithContentsOfFile:path];
  if (!result && [(NSNumber *)[plist objectAtIndex:0] doubleValue] != 0.25)
    result = -9;
  unlink([path UTF8String]);
  [pool drain];
  return result;
}

struct TestConverterFormat {
  double sampleRate;
  uint32_t formatID, formatFlags, bytesPerPacket, framesPerPacket;
  uint32_t bytesPerFrame, channelsPerFrame, bitsPerChannel, reserved;
};
extern int32_t AudioConverterNew(const struct TestConverterFormat *source,
                                 const struct TestConverterFormat *destination,
                                 void **converter);
extern int32_t AudioConverterDispose(void *converter);
extern int32_t AudioConverterGetPropertyInfo(void *converter, uint32_t property,
                                             uint32_t *size,
                                             unsigned char *writable);
extern int32_t AudioConverterGetProperty(void *converter, uint32_t property,
                                         uint32_t *size, void *data);

// Apple's sample code for converting files asks a converter for the formats,
// the size of a packet and whether it has a magic cookie. Apps contain copies
// of it. The values are those of the header.
// https://github.com/phracker/MacOSX-SDKs/blob/master/MacOSX10.8.sdk/System/Library/Frameworks/AudioToolbox.framework/Versions/A/Headers/AudioConverter.h
// https://github.com/fruitsamples/iPhoneACFileConvertTest/blob/master/AudioConverterFileConvert.cpp
int test_AudioConverter_properties(void) {
  struct TestConverterFormat stereo = {44100, 'lpcm', 0xc, 4, 1, 4, 2, 16, 0};
  struct TestConverterFormat mono = {22050, 'lpcm', 0xc, 2, 1, 2, 1, 16, 0};
  struct TestConverterFormat format;
  void *converter = NULL;
  if (AudioConverterNew(&stereo, &mono, &converter) || !converter)
    return -1;

  int result = 0;
  uint32_t size = 0, value = 0;
  unsigned char writable[4] = {0xaa, 0xaa, 0xaa, 0xaa};
  if (AudioConverterGetPropertyInfo(converter, 'acid', &size, writable) ||
      size != sizeof(format) || writable[0] != 0 || writable[1] != 0xaa)
    result = -2;
  else if (AudioConverterGetProperty(converter, 'acid', &size, &format) ||
           memcmp(&format, &stereo, sizeof(format)))
    result = -3;
  else if (AudioConverterGetProperty(converter, 'acod', &size, &format) ||
           memcmp(&format, &mono, sizeof(format)))
    result = -4;
  size = sizeof(value);
  if (!result && (AudioConverterGetProperty(converter, 'xops', &size, &value) ||
                  value != 2))
    result = -5;
  // Output for 400 bytes of input, and the other way around
  value = 400;
  if (!result && (AudioConverterGetProperty(converter, 'cobs', &size, &value) ||
                  value != 100))
    result = -6;
  if (!result && (AudioConverterGetProperty(converter, 'cibs', &size, &value) ||
                  value != 400))
    result = -7;
  // Linear PCM has no magic cookie.
  if (!result && AudioConverterGetPropertyInfo(converter, 'cmgc', &size,
                                               NULL) != 'prop')
    result = -8;
  size = 2;
  if (!result &&
      AudioConverterGetProperty(converter, 'xops', &size, &value) != '!siz')
    result = -9;
  AudioConverterDispose(converter);
  return result;
}

struct TestConverterBufferList {
  uint32_t count, channels, size;
  void *data;
};
struct TestConverterPacket {
  int64_t offset;
  uint32_t frames, size;
};
extern int32_t AudioFileOpenURL(void *url, signed char permissions,
                                uint32_t type, void **file);
extern int32_t AudioFileClose(void *file);
extern int32_t AudioFileReadPackets(void *file, unsigned char cache,
                                    uint32_t *bytes,
                                    struct TestConverterPacket *descriptions,
                                    int64_t start, uint32_t *packets,
                                    void *buffer);
extern int32_t AudioConverterFillComplexBuffer(
    void *converter,
    int32_t (*proc)(void *, uint32_t *, struct TestConverterBufferList *,
                    struct TestConverterPacket **, void *),
    void *user_data, uint32_t *packets, struct TestConverterBufferList *output,
    struct TestConverterPacket *descriptions);

static struct {
  void *file;
  int64_t position;
  char buffer[256];
  struct TestConverterPacket descriptions[4];
} test_converter_input;

// Passes on any error, also one at the end of the file, like ConvertFile, the
// sample code from the Core Audio SDK.
static int32_t test_converter_input_proc(void *converter, uint32_t *packets,
                                         struct TestConverterBufferList *data,
                                         struct TestConverterPacket **out,
                                         void *user_data) {
  if (*packets > 4)
    *packets = 4;
  uint32_t bytes = 0;
  int32_t error = AudioFileReadPackets(
      test_converter_input.file, 0, &bytes, test_converter_input.descriptions,
      test_converter_input.position, packets, test_converter_input.buffer);
  if (error)
    return error;
  test_converter_input.position += *packets;
  data->data = test_converter_input.buffer;
  data->size = bytes;
  data->channels = 1;
  if (out)
    *out = test_converter_input.descriptions;
  return 0;
}

// The end of a file with variable packet sizes isn't an error.
// https://github.com/phracker/MacOSX-SDKs/blob/master/MacOSX10.6.sdk/System/Library/Frameworks/AudioToolbox.framework/Versions/A/Headers/AudioFile.h
int test_AudioConverter_aac_file(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  // A silent frame, 16 kHz, mono, with an ADTS header
  static const unsigned char frame[] = {0xff, 0xf1, 0x60, 0x40, 0x01,
                                        0xbf, 0xfc, 0x00, 0xc8, 0x00,
                                        0x80, 0x23, 0x80};
  NSString *path = [NSTemporaryDirectory()
      stringByAppendingPathComponent:@"audio_converter.aac"];
  FILE *file = fopen([path UTF8String], "wb");
  if (!file)
    return -1;
  int i;
  for (i = 0; i < 10; i++)
    fwrite(frame, 1, sizeof(frame), file);
  fclose(file);

  int result = 0;
  void *audio_file = NULL, *converter = NULL;
  struct TestConverterFormat aac;
  struct TestConverterFormat pcm = {16000, 'lpcm', 0xc, 2, 1, 2, 1, 16, 0};
  uint32_t size = sizeof(aac);
  memset(&test_converter_input, 0, sizeof(test_converter_input));
  if (AudioFileOpenURL((void *)[NSURL fileURLWithPath:path], 1, 0,
                       &audio_file) ||
      AudioFileGetProperty(audio_file, 'dfmt', &size, &aac) ||
      aac.formatID != 'aac ' || AudioConverterNew(&aac, &pcm, &converter))
    result = -2;
  test_converter_input.file = audio_file;
  uint32_t total = 0;
  while (!result) {
    static int16_t samples[3000];
    struct TestConverterBufferList output = {1, 1, sizeof(samples), samples};
    uint32_t packets = 3000;
    if (AudioConverterFillComplexBuffer(converter, test_converter_input_proc,
                                        NULL, &packets, &output, NULL))
      result = -3;
    else if (output.size != packets * 2)
      result = -4;
    if (!packets)
      break;
    total += packets;
  }
  if (!result && (total != 10 * 1024 || test_converter_input.position != 10))
    result = -5;
  if (converter)
    AudioConverterDispose(converter);
  if (audio_file)
    AudioFileClose(audio_file);
  unlink([path UTF8String]);
  [pool drain];
  return result;
}

// Exercises AudioFileStream RIFF WAVE LPCM parsing (one-shot zero-copy and
// multi-chunk streaming), 40-byte Float64 ASBD layout, ioFlags pointer ABI,
// and OpenAL's AL_EXT_STATIC_BUFFER extension query.
// https://developer.apple.com/documentation/audiotoolbox/audio_file_stream_services
int test_AudioFileStream_wave_pcm_and_openal_static_buffer(void) {
  if (sizeof(struct TestAudioStreamBasicDescription) != 40)
    return -1;

  // 1. One-shot 16-bit 22050 Hz mono WAVE (Gameloft SoundDataParser pattern).
  const uint8_t pcm16[8] = {0xa8, 0xfe, 0x1b, 0xf2, 0xf6, 0xf5, 0x29, 0xfd};
  uint8_t wav16[44 + 8];
  build_test_wav(wav16, 16, 22050, pcm16, sizeof(pcm16));

  struct TestAFSProbe probe1;
  memset(&probe1, 0, sizeof(probe1));
  TestAudioFileStreamID stream1 = NULL;
  if (AudioFileStreamOpen(&probe1, test_afs_prop_listener,
                          test_afs_packets_listener, 0, &stream1) != 0 ||
      stream1 == NULL)
    return -2;
  if (AudioFileStreamParseBytes(stream1, sizeof(wav16), wav16, 0) != 0)
    return -3;
  if (probe1.nullFlagsSeen || probe1.nonNullDescsSeen || probe1.ready != 1)
    return -4;
  // kAudioFormatLinearPCM = 'lpcm' (0x6c70636d), SignedInteger|Packed = 0xc.
  if (probe1.format.mSampleRate != 22050.0 ||
      probe1.format.mFormatID != 0x6c70636du ||
      probe1.format.mFormatFlags != 0x0cu ||
      probe1.format.mBytesPerPacket != 2 ||
      probe1.format.mFramesPerPacket != 1 ||
      probe1.format.mBytesPerFrame != 2 ||
      probe1.format.mChannelsPerFrame != 1 ||
      probe1.format.mBitsPerChannel != 16)
    return -5;
  if (probe1.byteCount32 != 8 || probe1.totalBytes != 8 ||
      probe1.totalPackets != 4 || memcmp(probe1.copied, pcm16, 8) != 0)
    return -6;
  // Zero-copy contract: inInputData remains valid even after Close because it
  // points into the caller's wav16 buffer (or survives until Close).
  if (probe1.lastInputPtr == NULL ||
      memcmp(probe1.lastInputPtr, pcm16, 8) != 0)
    return -7;
  AudioFileStreamClose(stream1);
  if (probe1.lastInputPtr == wav16 + 44 &&
      memcmp(probe1.lastInputPtr, pcm16, 8) != 0)
    return -8;

  // 2. Multi-chunk 8-bit 16000 Hz mono WAVE (unsigned Packed = 0x8).
  const uint8_t pcm8[6] = {0x90, 0x70, 0xa0, 0x60, 0xb0, 0x50};
  uint8_t wav8[44 + 6];
  build_test_wav(wav8, 8, 16000, pcm8, sizeof(pcm8));

  struct TestAFSProbe probe2;
  memset(&probe2, 0, sizeof(probe2));
  TestAudioFileStreamID stream2 = NULL;
  if (AudioFileStreamOpen(&probe2, test_afs_prop_listener,
                          test_afs_packets_listener, 0, &stream2) != 0)
    return -9;
  if (AudioFileStreamParseBytes(stream2, 20, wav8, 0) != 0)
    return -10;
  if (probe2.totalBytes != 0)
    return -11;
  if (AudioFileStreamParseBytes(stream2, 27, wav8 + 20, 0) != 0)
    return -12;
  if (probe2.format.mSampleRate != 16000.0 ||
      probe2.format.mFormatFlags != 0x08u || probe2.totalBytes != 3)
    return -13;
  // Chunked guest buffer must remain valid and non-zero until Close.
  if (probe2.lastInputPtr == NULL ||
      memcmp(probe2.lastInputPtr, pcm8, 3) != 0)
    return -14;
  if (AudioFileStreamParseBytes(stream2, 3, wav8 + 47, 0) != 0)
    return -15;
  if (probe2.totalBytes != 6 || probe2.totalPackets != 6 ||
      memcmp(probe2.copied, pcm8, 6) != 0)
    return -16;
  AudioFileStreamClose(stream2);

#ifndef DEFINE_ME_WHEN_BUILDING_ON_MACOS
  if (alIsExtensionPresent("AL_EXT_STATIC_BUFFER") != 1)
    return -17;
  if (alIsExtensionPresent("AL_EXT_DOES_NOT_EXIST") != 0)
    return -18;
  TestALBufferDataStaticProc bufDataStatic =
      (TestALBufferDataStaticProc)alcGetProcAddress(NULL, "alBufferDataStatic");
  if (bufDataStatic == NULL)
    return -19;
  void *alDev = alcOpenDevice(NULL);
  if (alDev != NULL) {
    void *alCtx = alcCreateContext(alDev, NULL);
    if (alCtx == NULL || alcMakeContextCurrent(alCtx) == 0)
      return -20;
    if (alIsExtensionPresent("AL_EXT_STATIC_BUFFER") != 1)
      return -21;
    uint32_t alBuf = 0;
    alGenBuffers(1, &alBuf);
    // AL_FORMAT_MONO16 = 0x1101, AL_FREQUENCY = 0x2001, AL_SIZE = 0x2004
    bufDataStatic((int32_t)alBuf, 0x1101, pcm16, sizeof(pcm16), 22050);
    int32_t bufSize = 0;
    int32_t bufFreq = 0;
    alGetBufferi(alBuf, 0x2004, &bufSize);
    alGetBufferi(alBuf, 0x2001, &bufFreq);
    alDeleteBuffers(1, &alBuf);
    alcMakeContextCurrent(NULL);
    alcDestroyContext(alCtx);
    alcCloseDevice(alDev);
    if (bufSize != (int32_t)sizeof(pcm16) || bufFreq != 22050)
      return -22;
  }
#endif

  return 0;
}
// clang-format on

int TestApp_cli_tests_main(void) {
#ifdef DEFINE_ME_WHEN_BUILDING_ON_MACOS
  setbuf(stdout, NULL);
#endif

  int tests_run = 0;
  int tests_passed = 0;
  int tests_expected_failures = 0;

  int n = sizeof(test_func_array) / sizeof(test_func_array[0]);
  int i;
  for (i = 0; i < n; i++) {
    printf("%s: ", test_func_array[i].name);
    tests_run++;
    int latest_test_result = test_func_array[i].func();
    if (latest_test_result == 0) {
      printf("OK\n");
      tests_passed++;
    } else if (test_func_array[i].known_fail) {
      printf("XFAIL (%d)\n", latest_test_result);
      tests_expected_failures++;
    } else {
      printf("FAIL (%d)\n", latest_test_result);
    }
  }

  printf("Passed %d out of %d tests", tests_passed, tests_run);
  if (tests_expected_failures != 0)
    printf(" (%d expected failures)", tests_expected_failures);
  printf("\n");
  return tests_run - tests_expected_failures == tests_passed ? 0 : 1;
}
