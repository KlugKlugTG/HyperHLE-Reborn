/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

#ifndef TOUCHHLE_SYSTEM_HEADERS_H
#define TOUCHHLE_SYSTEM_HEADERS_H

// This file contains definitions of types etc we don't have in our SDK, which
// is built from open-source headers.

#include <CoreFoundation/CFBundle.h>
#include <CoreFoundation/CFData.h>
#include <CoreFoundation/CFDate.h>
#include <CoreFoundation/CFURL.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// Objective-C runtime

typedef signed char BOOL;
#define YES 1
#define NO 0

typedef unsigned long NSUInteger;
typedef signed long NSInteger;

typedef struct _NSRange {
  NSUInteger location;
  NSUInteger length;
} NSRange;

static inline NSRange NSMakeRange(NSUInteger loc, NSUInteger len) {
  NSRange r;
  r.location = loc;
  r.length = len;
  return r;
}

#define nil ((id)0)

typedef void *Ivar;
typedef id (*IMP)(id, SEL, ...);
#ifdef __cplusplus
extern "C" {
#endif
Class objc_getClass(const char *name);
Class object_getClass(id object);
Class class_getSuperclass(Class cls);
size_t class_getInstanceSize(Class cls);
BOOL class_isMetaClass(Class cls);
Class objc_allocateClassPair(Class superclass, const char *name, size_t extraBytes);
void objc_registerClassPair(Class cls);
void objc_disposeClassPair(Class cls);
BOOL class_addIvar(Class cls, const char *name, size_t size, uint8_t alignment,
                   const char *types);
BOOL class_addMethod(Class cls, SEL name, IMP imp, const char *types);
Ivar class_getInstanceVariable(Class cls, const char *name);
ptrdiff_t ivar_getOffset(Ivar ivar);
id object_getIvar(id object, Ivar ivar);
void object_setIvar(id object, Ivar ivar, id value);
Ivar object_getInstanceVariable(id object, const char *name, void **value);
Ivar object_setInstanceVariable(id object, const char *name, void *value);
void *object_getIndexedIvars(id object);
SEL sel_registerName(const char *name);
#ifdef __cplusplus
}
#endif

// id objc_msgSend(id, SEL, ...);

// Foundation

@interface NSObject {
  Class isa;
}
+ (Class)class;
+ (instancetype)alloc;
+ (instancetype)new;
+ (BOOL)respondsToSelector:(SEL)selector;
- (instancetype)init;
- (instancetype)retain;
- (void)release;
- (instancetype)autorelease;
- (void)dealloc;
- (NSUInteger)retainCount;
- (id)performSelector:(SEL)selector;
- (id)performSelector:(SEL)selector withObject:(id)object;
- (BOOL)respondsToSelector:(SEL)selector;
@end


@interface NSBundle : NSObject
+ (NSBundle *)mainBundle;
// `NSString` is declared further down this header, so these use `id`.
+ (instancetype)bundleWithPath:(id)path;
+ (instancetype)bundleWithIdentifier:(id)identifier;
- (id)bundleIdentifier;
- (id)bundlePath;
+ (id)pathForResource:(id)name ofType:(id)extension inDirectory:(id)directory;
+ (id)pathsForResourcesOfType:(id)extension inDirectory:(id)path;
- (id)pathForResource:(id)name ofType:(id)extension;
- (id)loadNibNamed:(id)name owner:(id)owner options:(id)options;
@end

@interface NSUserDefaults : NSObject
+ (NSUserDefaults *)standardUserDefaults;
- (id)objectForKey:(id)key;
- (void)setObject:(id)value forKey:(id)key;
- (void)removeObjectForKey:(id)key;
- (void)registerDefaults:(id)defaults;
- (id)persistentDomainForName:(id)domain;
@end

@interface NSAutoreleasePool : NSObject
+ (void)addObject:(id)anObject;
- (void)addObject:(id)anObject;
- (void)drain;
@end

@interface NSArray<ObjectType> : NSObject
+ (instancetype)array;
+ (instancetype)arrayWithObjects:(ObjectType)firstObj, ...;
- (NSUInteger)count;
- (ObjectType)objectAtIndex:(NSUInteger)index;
- (BOOL)isEqualToArray:(NSArray *)otherArray;
@end

@interface NSMutableArray<ObjectType> : NSArray<ObjectType>
- (void)addObject:(ObjectType)object;
@end

@interface NSDictionary<KeyType, ObjectType> : NSObject
+ (instancetype)dictionaryWithObjects:(NSArray<ObjectType> *)objects
                              forKeys:(NSArray<KeyType> *)keys;
// Required by the `@{key: value}` literal syntax: Clang looks up this
// selector to type-check a dictionary literal.
+ (instancetype)dictionaryWithObjects:(const id [])objects
                              forKeys:(const id [])keys
                                count:(NSUInteger)count;
- (NSUInteger)count;
- (ObjectType)objectForKey:(KeyType)aKey;
- (BOOL)isEqualToDictionary:(NSDictionary *)otherDictionary;
@end

@interface NSSet<ObjectType> : NSObject
- (ObjectType)anyObject;
@end

typedef enum {
  NSCaseInsensitiveSearch = 1,
} NSStringCompareOptions;

@interface NSString : NSObject
+ (instancetype)stringWithFormat:(NSString *)format, ...;
+ (instancetype)stringWithUTF8String:(const char *)string;
+ (NSString *)pathWithComponents:(NSArray *)components;
- (NSString *)stringByReplacingOccurrencesOfString:(NSString *)target
                                        withString:(NSString *)replacement;
- (NSString *)stringByReplacingOccurrencesOfString:(NSString *)target
                                        withString:(NSString *)replacement
                                           options:
                                               (NSStringCompareOptions)options
                                             range:(NSRange)range;
- (BOOL)isEqualToString:(NSString *)other;
@end
@interface NSMutableString : NSString
- (void)deleteCharactersInRange:(NSRange)range;
@end

@interface NSValue : NSObject
@end

@interface NSNumber : NSValue
+ (NSNumber *)numberWithInt:(int)value;
+ (NSNumber *)numberWithUnsignedInt:(unsigned)value;
+ (NSNumber *)numberWithFloat:(float)value;
+ (NSNumber *)numberWithBool:(bool)value;
@end

NSString *NSStringFromClass(Class);

typedef double NSTimeInterval;

@interface NSProcessInfo : NSObject
+ (instancetype)processInfo;
- (NSTimeInterval)systemUptime;
@end

@interface NSTimer : NSObject
+ (instancetype)timerWithTimeInterval:(NSTimeInterval)interval
                               target:(id)target
                             selector:(SEL)selector
                             userInfo:(id)user_info
                              repeats:(BOOL)repeats;
+ (instancetype)scheduledTimerWithTimeInterval:(NSTimeInterval)interval
                                        target:(id)target
                                      selector:(SEL)selector
                                      userInfo:(id)user_info
                                       repeats:(BOOL)repeats;
- (void)invalidate;
@end

@interface NSURL : NSObject
+ (instancetype)URLWithString:(NSString *)string;
@end

@interface NSData : NSObject
+ (id)dataWithContentsOfURL:(NSURL *)url;
+ (id)data;
+ (id)dataWithBytes:(const void *)bytes length:(NSUInteger)length;
- (NSUInteger)length;
- (void)enumerateByteRangesUsingBlock:(id)block;
@end

@interface NSCoder : NSObject
- (void)encodeBytes:(const uint8_t *)bytes
             length:(NSUInteger)length
             forKey:(NSString *)key;
- (const uint8_t *)decodeBytesForKey:(NSString *)key
                      returnedLength:(NSUInteger *)lengthp;
- (void)encodeInt:(int)value forKey:(NSString *)key;
- (int)decodeIntForKey:(NSString *)key;
@end

@interface NSKeyedArchiver : NSCoder
+ (NSData *)archivedDataWithRootObject:(id)rootObject;
@end

@interface NSKeyedUnarchiver : NSCoder
+ (id)unarchiveObjectWithData:(NSData *)data;
@end

SEL NSSelectorFromString(NSString *);

@interface NSMethodSignature : NSObject
+ (instancetype)signatureWithObjCTypes:(const char *)types;
- (NSUInteger)numberOfArguments;
- (const char *)getArgumentTypeAtIndex:(NSUInteger)idx;
- (const char *)methodReturnType;
@end

@interface NSInvocation : NSObject
+ (instancetype)invocationWithMethodSignature:(NSMethodSignature *)sig;
- (void)setTarget:(id)target;
- (void)setSelector:(SEL)sel;
- (void)setArgument:(void *)arg atIndex:(NSInteger)idx;
- (void)retainArguments;
- (void)invoke;
- (void)invokeWithTarget:(id)target;
@end

@interface NSNotification : NSObject
- (NSString *)name;
- (id)object;
- (NSDictionary *)userInfo;
@end

@interface NSNotificationCenter : NSObject
+ (NSNotificationCenter *)defaultCenter;
- (void)addObserver:(id)observer
           selector:(SEL)selector
               name:(NSString *)name
             object:(id)object;
- (void)removeObserver:(id)observer;
- (void)removeObserver:(id)observer name:(NSString *)name object:(id)object;
- (void)postNotificationName:(NSString *)name object:(id)object;
- (void)postNotificationName:(NSString *)name
                      object:(id)object
                    userInfo:(NSDictionary *)userInfo;
@end

// Core Graphics

// (See CGAffineTransform.c for where this define comes from.)
#ifdef DEFINE_ME_WHEN_BUILDING_ON_MACOS
typedef double CGFloat; // 64-bit definition (not supported by touchHLE)
#else
typedef float CGFloat;
#endif

typedef struct {
  CGFloat x, y;
} CGPoint;
bool CGPointEqualToPoint(CGPoint, CGPoint);
static inline CGPoint CGPointMake(CGFloat x, CGFloat y) {
  return (CGPoint){x, y};
}
typedef struct {
  CGFloat width, height;
} CGSize;
bool CGSizeEqualToSize(CGSize, CGSize);
static inline CGSize CGSizeMake(CGFloat width, CGFloat height) {
  return (CGSize){width, height};
}
typedef struct {
  CGPoint origin;
  CGSize size;
} CGRect;
bool CGRectEqualToRect(CGRect, CGRect);
static inline CGRect CGRectMake(CGFloat x, CGFloat y, CGFloat width,
                                CGFloat height) {
  return (CGRect){CGPointMake(x, y), CGSizeMake(width, height)};
}

typedef struct {
  CGFloat a, b, c, d, tx, ty;
} CGAffineTransform;
extern const CGAffineTransform CGAffineTransformIdentity;
bool CGAffineTransformIsIdentity(CGAffineTransform);
bool CGAffineTransformEqualToTransform(CGAffineTransform, CGAffineTransform);
CGAffineTransform CGAffineTransformMake(CGFloat, CGFloat, CGFloat, CGFloat,
                                        CGFloat, CGFloat);
CGAffineTransform CGAffineTransformMakeRotation(CGFloat);
CGAffineTransform CGAffineTransformMakeScale(CGFloat, CGFloat);
CGAffineTransform CGAffineTransformMakeTranslation(CGFloat, CGFloat);
CGAffineTransform CGAffineTransformConcat(CGAffineTransform, CGAffineTransform);
CGAffineTransform CGAffineTransformRotate(CGAffineTransform, CGFloat);
CGAffineTransform CGAffineTransformScale(CGAffineTransform, CGFloat, CGFloat);
CGAffineTransform CGAffineTransformTranslate(CGAffineTransform, CGFloat,
                                             CGFloat);
CGAffineTransform CGAffineTransformInvert(CGAffineTransform);
CGPoint CGPointApplyAffineTransform(CGPoint, CGAffineTransform);
CGSize CGSizeApplyAffineTransform(CGSize, CGAffineTransform);
CGRect CGRectApplyAffineTransform(CGRect, CGAffineTransform);

@interface NSValue (CGGeometryNSValueAdditions)
+ (instancetype)valueWithCGPoint:(CGPoint)point;
+ (instancetype)valueWithCGRect:(CGRect)rect;
@end

// `CGDataProvider.h`

typedef struct _CGDataProvider *CGDataProviderRef;

CGDataProviderRef CGDataProviderCreateWithCFData(CFDataRef);
CFDataRef CGDataProviderCopyData(CGDataProviderRef);

// `CGGeometry.h`

CGFloat CGRectGetMinX(CGRect);
CGFloat CGRectGetMaxX(CGRect);
CGFloat CGRectGetMinY(CGRect);
CGFloat CGRectGetMaxY(CGRect);
CGFloat CGRectGetHeight(CGRect);
CGFloat CGRectGetWidth(CGRect);

// `CGImage.h`

typedef struct _CGImage *CGImageRef;

CGImageRef CGImageCreateWithJPEGDataProvider(CGDataProviderRef, const CGFloat *,
                                             bool, int);
CGImageRef CGImageCreateWithPNGDataProvider(CGDataProviderRef, const CGFloat *,
                                            bool, int);
CGImageRef CGImageCreateWithImageInRect(CGImageRef, CGRect);
size_t CGImageGetWidth(CGImageRef);
size_t CGImageGetHeight(CGImageRef);
size_t CGImageGetBitsPerPixel(CGImageRef);
size_t CGImageGetBytesPerRow(CGImageRef);
unsigned int CGImageGetAlphaInfo(CGImageRef);
CGDataProviderRef CGImageGetDataProvider(CGImageRef);
void CGImageRelease(CGImageRef image);

// `CGColor.h`

typedef struct _CGColor *CGColorRef;

CGColorRef CGColorCreateGenericRGB(CGFloat red, CGFloat green, CGFloat blue,
                                   CGFloat alpha);

// `CGColorSpace.h`

typedef struct _CGColorSpace *CGColorSpaceRef;

CGColorSpaceRef CGColorSpaceCreateDeviceRGB(void);
CGColorSpaceRef CGImageGetColorSpace(CGImageRef);
size_t CGColorSpaceGetNumberOfComponents(CGColorSpaceRef);
void CGColorSpaceRelease(CGColorSpaceRef cs);

// `CGContext.h`

typedef struct _CGContext *CGContextRef;

#define kCGImageAlphaNone 0
#define kCGImageAlphaPremultipliedLast 1
#define kCGImageAlphaNoneSkipLast 5

CGContextRef CGBitmapContextCreate(void *data, size_t width, size_t height,
                                   size_t bitsPerComponent, size_t bytesPerRow,
                                   CGColorSpaceRef space,
                                   unsigned int bitmapInfo);
CGImageRef CGBitmapContextCreateImage(CGContextRef c);
void CGContextRelease(CGContextRef c);
void CGContextSetRGBFillColor(CGContextRef c, CGFloat r, CGFloat g, CGFloat b,
                              CGFloat a);
void CGContextFillRect(CGContextRef c, CGRect rect);
void CGContextDrawImage(CGContextRef c, CGRect rect, CGImageRef image);

typedef enum {
  kCGBlendModeNormal,
  kCGBlendModeMultiply,
  kCGBlendModeScreen,
  kCGBlendModeOverlay,
  kCGBlendModeDarken,
  kCGBlendModeLighten,
  kCGBlendModeColorDodge,
  kCGBlendModeColorBurn,
  kCGBlendModeSoftLight,
  kCGBlendModeHardLight,
  kCGBlendModeDifference,
  kCGBlendModeExclusion,
  kCGBlendModeHue,
  kCGBlendModeSaturation,
  kCGBlendModeColor,
  kCGBlendModeLuminosity,
  kCGBlendModeClear,
  kCGBlendModeCopy,
  kCGBlendModeSourceIn,
} CGBlendMode;
void CGContextSetBlendMode(CGContextRef c, CGBlendMode mode);

// `CGFont.h` and `CGContext.h` text functions.

typedef struct _CGFont *CGFontRef;
typedef unsigned short CGGlyph;

CGFontRef CGFontCreateWithDataProvider(CGDataProviderRef name);
void CGFontRelease(CGFontRef font);
int CGFontGetUnitsPerEm(CGFontRef font);
int CGFontGetAscent(CGFontRef font);
CGRect CGFontGetFontBBox(CGFontRef font);

void CGContextSetFont(CGContextRef c, CGFontRef font);
void CGContextSetFontSize(CGContextRef c, CGFloat size);
void CGContextShowGlyphsAtPoint(CGContextRef c, CGFloat x, CGFloat y,
                                const CGGlyph *glyphs, size_t count);

// Core Animation
typedef NSString *CAMediaTimingFunctionName;

CFTimeInterval CACurrentMediaTime();

@interface CAMediaTimingFunction : NSObject
+ (instancetype)functionWithName:(CAMediaTimingFunctionName)name;
@end
@interface CAAnimation : NSObject
- (void)setTimingFunction:(CAMediaTimingFunction *)timingFunction;
- (CFTimeInterval)duration;
- (void)setDuration:(CFTimeInterval)duration;
- (void)setBeginTime:(CFTimeInterval)beginTime;
- (CFTimeInterval)beginTime;
- (void)setRepeatCount:(float)repeatCount;
- (float)repeatCount;
- (void)setAutoreverses:(bool)autoreverses;
@end
@interface CAPropertyAnimation : CAAnimation
+ (instancetype)animationWithKeyPath:(NSString *)path;
@end
@interface CABasicAnimation : CAPropertyAnimation
- (void)setFromValue:(id)value;
- (void)setToValue:(id)value;
@end
@interface CAKeyframeAnimation : CAPropertyAnimation
- (NSArray *)values;
- (void)setValues:(NSArray *)values;
@end
@interface CALayer : NSObject
- (CGFloat)contentsScale;
- (void)setContentsScale:(CGFloat)scale;
- (void)setContents:(id)contents;
- (void)addSublayer:(CALayer *)layer;
- (void)display;
- (void)displayIfNeeded;
- (BOOL)needsDisplay;
- (void)setNeedsDisplay;
- (void)renderInContext:(CGContextRef)context;
- (void)setAffineTransform:(CGAffineTransform)transform;
- (void)setAnchorPoint:(CGPoint)point;
- (void)setCornerRadius:(CGFloat)radius;
- (CGPoint)position;
- (void)setPosition:(CGPoint)position;
- (CGRect)bounds;
- (void)setBounds:(CGRect)bounds;
- (CGRect)frame;
- (void)setFrame:(CGRect)frame;
- (CGColorRef)backgroundColor;
- (void)setBackgroundColor:(CGColorRef)newColorRef;
- (CGPoint)convertPoint:(CGPoint)point fromLayer:(CALayer *)layer;
- (CGPoint)convertPoint:(CGPoint)point toLayer:(CALayer *)layer;
- (CGRect)convertRect:(CGRect)point fromLayer:(CALayer *)layer;
- (CGRect)convertRect:(CGRect)point toLayer:(CALayer *)layer;
- (void)addAnimation:(CAAnimation *)anim forKey:(NSString *)key;
- (void)removeAnimationForKey:(NSString *)key;
@end

@interface CATransaction : NSObject
+ (void)setValue:(id)value forKey:(NSString *)key;
+ (id)valueForKey:(NSString *)key;
+ (void)begin;
+ (void)commit;
+ (bool)disableActions;
+ (void)setDisableActions:(bool)flag;
+ (CFTimeInterval)animationDuration;
+ (void)setAnimationDuration:(CFTimeInterval)duration;
+ (id)animationTimingFunction;
+ (void)setAnimationTimingFunction:
    (CAMediaTimingFunction *)animation_timing_function;
@end

// UIKit

typedef enum {
  UITextAlignmentLeft = 0,
  UITextAlignmentCenter = 1,
  UITextAlignmentRight = 2,
} UITextAlignment;

typedef enum {
  UIButtonTypeCustom = 0,
  UIButtonTypeRoundedRect = 1,
} UIButtonType;

typedef enum {
  UIControlStateNormal = 0,
} UIControlState;

typedef enum {
  UIControlEventTouchUpInside = 1 << 6,
} UIControlEvents;

@interface UIApplication : NSObject
+ (instancetype)sharedApplication;
- (id)delegate;
- (BOOL)canOpenURL:(NSURL *)url;
@end
@interface UIScreen : NSObject
+ (instancetype)mainScreen;
- (CGRect)applicationFrame;
@end
@interface UIColor : NSObject
+ (instancetype)colorWithRed:(CGFloat)r
                       green:(CGFloat)g
                        blue:(CGFloat)b
                       alpha:(CGFloat)a;
+ (instancetype)colorWithWhite:(CGFloat)w alpha:(CGFloat)a;
+ (instancetype)clearColor;
+ (instancetype)blackColor;
+ (instancetype)whiteColor;
+ (instancetype)darkGrayColor;
+ (instancetype)grayColor;
+ (instancetype)lightGrayColor;
+ (instancetype)blueColor;
+ (instancetype)brownColor;
+ (instancetype)cyanColor;
+ (instancetype)greenColor;
+ (instancetype)magentaColor;
+ (instancetype)orangeColor;
+ (instancetype)purpleColor;
+ (instancetype)redColor;
+ (instancetype)yellowColor;
@end
@interface UIEvent : NSObject
@end
@class UIView;
@interface UITouch : NSObject
- (CGPoint)locationInView:(UIView *)view;
@end
@interface UIResponder : NSObject
@end
@class UIWindow;
@interface UIView : UIResponder
+ (Class)layerClass;
- (CGFloat)contentScaleFactor;
- (void)setContentScaleFactor:(CGFloat)scale;
- (instancetype)initWithFrame:(CGRect)frame;
- (CALayer *)layer;
- (CGRect)bounds;
- (CGRect)frame;
- (void)setBounds:(CGRect)bounds;
- (void)setFrame:(CGRect)frame;
- (void)setTransform:(CGAffineTransform)transform;
- (CGPoint)convertPoint:(CGPoint)point fromView:(UIView *)view;
- (CGPoint)convertPoint:(CGPoint)point toView:(UIView *)view;
- (CGRect)convertRect:(CGRect)point fromView:(UIView *)view;
- (CGRect)convertRect:(CGRect)point toView:(UIView *)view;
- (UIView *)hitTest:(CGPoint)point withEvent:(UIEvent *)event;
- (UIWindow *)window;
- (UIView *)superview;
- (void)addSubview:(UIView *)view;
- (void)removeFromSuperview;
- (NSArray<UIView *> *)subviews;
- (void)layoutSubviews;
- (void)drawRect:(CGRect)rect;
- (void)setNeedsDisplay;
- (void)setNeedsDisplayInRect:(CGRect)rect;
- (void)setBackgroundColor:(UIColor *)color;
- (CGFloat)alpha;
- (void)setAlpha:(CGFloat)alpha;
- (BOOL)isHidden;
- (void)setHidden:(BOOL)hidden;
@end
@interface UIWindow : UIView
- (void)makeKeyAndVisible;
- (CGPoint)convertPoint:(CGPoint)point fromWindow:(UIWindow *)window;
- (CGPoint)convertPoint:(CGPoint)point toWindow:(UIWindow *)window;
- (CGRect)convertRect:(CGRect)point fromWindow:(UIWindow *)window;
- (CGRect)convertRect:(CGRect)point toWindow:(UIWindow *)window;
@end
@interface UILabel : UIView
- (void)setText:(NSString *)text;
- (void)setTextAlignment:(UITextAlignment)alignment;
- (void)setTextColor:(UIColor *)color;
- (void)setNumberOfLines:(NSInteger)lines;
@end
@interface UIImage : NSObject
+ (instancetype)imageWithCGImage:(CGImageRef)cgImage;
+ (instancetype)imageNamed:(NSString *)name;
- (CGImageRef)CGImage;
- (CGSize)size;
- (void)drawInRect:(CGRect)rect;
@end
void UIGraphicsBeginImageContextWithOptions(CGSize size, BOOL opaque, CGFloat scale);
CGContextRef UIGraphicsGetCurrentContext(void);
UIImage *UIGraphicsGetImageFromCurrentImageContext(void);
void UIGraphicsEndImageContext(void);
@interface UIImageView : UIView
- (void)setImage:(UIImage *)image;
@end
@interface UIControl : UIView
- (void)addTarget:(id)target
              action:(SEL)action
    forControlEvents:(UIControlEvents)events;
@end
@interface UIButton : UIControl
+ (instancetype)buttonWithType:(UIButtonType)type;
- (void)setTitle:(NSString *)title forState:(UIControlState)state;
@end


// Core Data. Attribute accessors on a managed object are generated from the
// entity, so the guest-side test uses them without declaring them.
@interface NSManagedObject : NSObject
- (id)valueForKey:(NSString *)key;
- (void)setValue:(id)value forKey:(NSString *)key;
@end
@interface NSEntityDescription : NSObject
+ (id)insertNewObjectForEntityForName:(NSString *)name
             inManagedObjectContext:(id)context;
@end
@interface NSManagedObjectContext : NSObject
- (unsigned long)countForFetchRequest:(id)request error:(id *)error;
@end
@interface NSFetchRequest : NSObject
+ (id)fetchRequestWithEntityName:(NSString *)name;
@end
@interface NSPersistentStoreCoordinator : NSObject
- (id)addPersistentStoreWithType:(NSString *)type
                   configuration:(NSString *)configuration
                             URL:(id)url
                         options:(id)options
                           error:(id *)error;
- (id)managedObjectModel;
- (id)initWithManagedObjectModel:(id)model;
@end
@interface NSManagedObjectModel : NSObject
+ (id)mergedModelFromBundles:(id)bundles;
@end

int UIApplicationMain(int, char **, NSString *, NSString *);

NSString *NSStringFromCGPoint(CGPoint);
NSString *NSStringFromCGSize(CGSize);
NSString *NSStringFromCGRect(CGRect);

void NSLog(NSString *, ...);

#endif // TOUCHHLE_SYSTEM_HEADERS_H
