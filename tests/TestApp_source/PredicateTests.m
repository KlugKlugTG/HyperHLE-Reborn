/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

// Predicates, key paths and related functions of collections.

#include "system_headers.h"
#include <CoreFoundation/CFDictionary.h>
#include <CoreFoundation/CFSet.h>
#include <math.h>

extern NSString *const NSInvalidArgumentException;
enum {
  NSAnyPredicateModifier = 2,
  NSDirectPredicateModifier = 0,
  NSEqualToPredicateOperatorType = 4,
  NSBeginsWithPredicateOperatorType = 8,
  NSAndPredicateType = 1,
};

@interface NSObject (KeyValueCodingTest)
- (id)valueForKey:(NSString *)key;
- (id)valueForKeyPath:(NSString *)path;
- (void)setValue:(id)value forKeyPath:(NSString *)path;
@end
@interface NSNull : NSObject
+ (NSNull *)null;
@end
@interface NSException : NSObject
- (NSString *)name;
@end
@interface NSError : NSObject
- (NSInteger)code;
@end
@interface NSArray (PredicateTest)
- (NSArray *)filteredArrayUsingPredicate:(id)predicate;
@end
@interface NSDictionary (PredicateTest)
+ (instancetype)dictionaryWithObject:(id)object forKey:(id)key;
+ (instancetype)dictionaryWithObjectsAndKeys:(id)object, ...;
@end
@interface NSMutableDictionary : NSDictionary
- (void)setObject:(id)object forKey:(id)key;
@end
@interface NSSet (PredicateTest)
+ (instancetype)setWithObjects:(id)object, ...;
- (NSUInteger)count;
- (BOOL)containsObject:(id)object;
- (NSSet *)setByAddingObject:(id)object;
@end
@interface NSMutableSet : NSSet
- (void)filterUsingPredicate:(id)predicate;
@end
@interface NSNumber (PredicateTest)
- (int)intValue;
- (float)floatValue;
- (CGSize)CGSizeValue;
@end
@interface NSDate : NSObject
+ (instancetype)dateWithTimeIntervalSinceNow:(NSTimeInterval)seconds;
@end
@interface NSRunLoop : NSObject
+ (instancetype)currentRunLoop;
- (void)runUntilDate:(NSDate *)date;
@end
@interface CALayer (KeyPathTest)
+ (instancetype)layer;
- (CGAffineTransform)affineTransform;
@end
Class NSClassFromString(NSString *);

@interface NSPredicate : NSObject
+ (NSPredicate *)predicateWithFormat:(NSString *)format, ...;
+ (NSPredicate *)predicateWithFormat:(NSString *)format
                       argumentArray:(NSArray *)arguments;
+ (NSPredicate *)predicateWithValue:(BOOL)value;
- (NSPredicate *)predicateWithSubstitutionVariables:(NSDictionary *)variables;
- (NSString *)predicateFormat;
- (BOOL)evaluateWithObject:(id)object;
- (BOOL)evaluateWithObject:(id)object substitutionVariables:(id)bindings;
@end
@interface NSCompoundPredicate : NSPredicate
+ (NSPredicate *)andPredicateWithSubpredicates:(NSArray *)predicates;
+ (NSPredicate *)orPredicateWithSubpredicates:(NSArray *)predicates;
+ (NSPredicate *)notPredicateWithSubpredicate:(NSPredicate *)predicate;
- (NSUInteger)compoundPredicateType;
- (NSArray *)subpredicates;
@end
@interface NSExpression : NSObject
+ (NSExpression *)expressionForConstantValue:(id)value;
+ (NSExpression *)expressionForEvaluatedObject;
+ (NSExpression *)expressionForKeyPath:(NSString *)path;
+ (NSExpression *)expressionForFunction:(NSString *)name
                              arguments:(NSArray *)arguments;
- (id)expressionValueWithObject:(id)object context:(id)context;
- (NSString *)keyPath;
- (id)constantValue;
@end
@interface NSComparisonPredicate : NSPredicate
+ (NSPredicate *)predicateWithLeftExpression:(NSExpression *)left
                             rightExpression:(NSExpression *)right
                                    modifier:(NSUInteger)modifier
                                        type:(NSUInteger)type
                                     options:(NSUInteger)options;
+ (NSPredicate *)predicateWithLeftExpression:(NSExpression *)left
                             rightExpression:(NSExpression *)right
                              customSelector:(SEL)selector;
- (NSUInteger)predicateOperatorType;
- (NSUInteger)comparisonPredicateModifier;
- (NSUInteger)options;
- (NSExpression *)leftExpression;
- (NSExpression *)rightExpression;
@end

// https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/Predicates/Articles/pSyntax.html
int test_NSPredicate_format(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  id number = [NSNumber numberWithInt:7];
  id tags = [NSArray arrayWithObjects:@"red", @"Blue", nil];
  id scores = [NSArray arrayWithObjects:[NSNumber numberWithInt:3],
                                        [NSNumber numberWithInt:9], nil];
  id inner = [NSDictionary dictionaryWithObject:number forKey:@"level"];
  id item = [NSDictionary
      dictionaryWithObjectsAndKeys:@"Caf\u00e9 Zed", @"name", number, @"age",
                                   tags, @"tags", scores, @"scores", inner,
                                   @"info", @"x", @"in", nil];
  NSString *yes[] = {
      @"age == 7",
      @"age = 7.0 AND name != 'Bob'",
      @"age > 6 && age >= 7 && age < 8 && age <= 7 && age => 7 && age =< 7",
      @"age <> 8",
      @"age BETWEEN {5, 7}",
      @"age IN {1, 7}",
      @"NOT age IN {1, 2}",
      @"!(age == 1) AND (age == 7 OR age == 1)",
      @"age == 1 OR age == 7 AND name BEGINSWITH 'Caf'",
      @"(age + 3) * 2 == 20",
      @"age - 3 - 2 == 2 and 2 ** 3 == 8",
      @"-age == -7",
      @"name BEGINSWITH[c] \"caf\"",
      @"name endswith 'Zed'",
      @"name CONTAINS[cd] 'CAFE'",
      @"name LIKE '*Z?d'",
      @"name ==[cd] 'cafe zed'",
      @"name MATCHES '.*Z[a-f]d'",
      @"NOT name MATCHES 'Z[a-f]d'",
      @"tags CONTAINS 'red'",
      @"'red' IN tags",
      @"ANY tags ==[c] 'BLUE'",
      @"NONE tags == 'green'",
      @"ALL scores >= 3",
      @"SOME scores > 8",
      @"scores.@count == 2",
      @"scores.@sum.intValue == 12",
      @"scores[0] == 3 AND scores[LAST] == 9 AND scores[SIZE] == 2",
      @"info.level == 7",
      @"SELF.age == 7",
      @"#in == 'x'",
      @"missing == nil AND missing == NULL AND age != nil",
      @"NOT missing < 1 AND NOT missing > 1",
      @"max(scores) == 9 and sum({1, 2.5}) == 3.5",
      @"TRUEPREDICATE",
      @"NOT FALSEPREDICATE",
      @"age == 0x7",
  };
  for (int i = 0; i < sizeof(yes) / sizeof(yes[0]); i++) {
    NSPredicate *predicate = [NSPredicate predicateWithFormat:yes[i]];
    if (![predicate evaluateWithObject:item])
      return -100 - i;
    // The description is also a valid format.
    predicate = [NSPredicate
        predicateWithFormat:[[predicate predicateFormat] description]];
    if (![predicate evaluateWithObject:item])
      return -200 - i;
  }

  // The check of the key in the Localytics SDK
  NSPredicate *key =
      [NSPredicate predicateWithFormat:@"SELF MATCHES %@", @"[A-Fa-f0-9-]+"];
  if (![key evaluateWithObject:@"12ab-FF"] ||
      [key evaluateWithObject:@"12ab-FG"])
    return -1;
  if (![[NSPredicate predicateWithFormat:@"%K == %@ AND age < %d AND age > %f",
                                         @"name", @"Caf\u00e9 Zed", 8, 6.5]
          evaluateWithObject:item])
    return -2;
  id arguments = [NSArray arrayWithObjects:@"info.level", number, nil];
  if (![[NSPredicate predicateWithFormat:@"%K == %@"
                           argumentArray:arguments] evaluateWithObject:item])
    return -3;
  // A conversion in quotes is text.
  if (![[NSPredicate predicateWithFormat:@"SELF == '%@'"]
          evaluateWithObject:@"%@"])
    return -4;

  // Variables
  NSPredicate *template = [NSPredicate predicateWithFormat:@"age > $LIMIT"];
  id limit = [NSDictionary dictionaryWithObject:[NSNumber numberWithInt:6]
                                         forKey:@"LIMIT"];
  if (![[template predicateWithSubstitutionVariables:limit]
          evaluateWithObject:item])
    return -5;
  if (![template evaluateWithObject:item substitutionVariables:limit])
    return -6;

  // More than two parts
  NSPredicate *no = [NSPredicate predicateWithValue:NO];
  NSPredicate *ok = [NSPredicate predicateWithValue:YES];
  NSArray *parts = [NSArray arrayWithObjects:ok, ok, no, nil];
  NSCompoundPredicate *all = (NSCompoundPredicate *)[NSCompoundPredicate
      andPredicateWithSubpredicates:parts];
  if ([all evaluateWithObject:nil] ||
      [all compoundPredicateType] != NSAndPredicateType ||
      [[all subpredicates] count] != 3)
    return -7;
  parts = [NSArray arrayWithObjects:no, no, ok, nil];
  if (![[NSCompoundPredicate orPredicateWithSubpredicates:parts]
          evaluateWithObject:nil])
    return -8;
  if (![[NSCompoundPredicate notPredicateWithSubpredicate:no]
          evaluateWithObject:nil])
    return -9;

  id people = [NSArray arrayWithObjects:item, inner, nil];
  if ([[people filteredArrayUsingPredicate:[NSPredicate
                                               predicateWithFormat:@"age == 7"]]
          count] != 1)
    return -10;
  NSMutableSet *set = [NSMutableSet setWithObjects:@"a", @"ab", @"b", nil];
  [set filterUsingPredicate:[NSPredicate
                                predicateWithFormat:@"SELF CONTAINS 'a'"]];
  if ([set count] != 2 || [set containsObject:@"b"])
    return -11;

  int caught = 0;
  @try {
    [NSPredicate predicateWithFormat:@"age === ("];
  } @catch (NSException *exception) {
    caught = [[exception name] isEqualToString:NSInvalidArgumentException];
  }
  if (!caught)
    return -12;
  [pool drain];
  return 0;
}

// https://developer.apple.com/documentation/foundation/nsexpression
int test_NSExpression(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSExpression *path = [NSExpression expressionForKeyPath:@"length"];
  NSExpression *three =
      [NSExpression expressionForConstantValue:[NSNumber numberWithInt:3]];
  NSPredicate *predicate = [NSComparisonPredicate
      predicateWithLeftExpression:path
                  rightExpression:three
                         modifier:NSDirectPredicateModifier
                             type:NSEqualToPredicateOperatorType
                          options:0];
  if (![predicate evaluateWithObject:@"abc"] ||
      [predicate evaluateWithObject:@"ab"])
    return -1;
  NSComparisonPredicate *parsed = (NSComparisonPredicate *)[NSPredicate
      predicateWithFormat:@"ANY a.b BEGINSWITH[cd] 'x'"];
  if ([parsed predicateOperatorType] != NSBeginsWithPredicateOperatorType ||
      [parsed comparisonPredicateModifier] != NSAnyPredicateModifier ||
      [parsed options] != 3 ||
      ![[[parsed leftExpression] keyPath] isEqualToString:@"a.b"] ||
      ![[[parsed rightExpression] constantValue] isEqualToString:@"x"])
    return -2;
  NSExpression *sum = [NSExpression
      expressionForFunction:@"add:to:"
                  arguments:[NSArray arrayWithObjects:path, three, nil]];
  if ([[sum expressionValueWithObject:@"abcd" context:nil] intValue] != 7)
    return -3;
  predicate = [NSComparisonPredicate
      predicateWithLeftExpression:[NSExpression expressionForEvaluatedObject]
                  rightExpression:[NSExpression
                                      expressionForConstantValue:@"ab"]
                   customSelector:@selector(hasPrefix:)];
  if (![predicate evaluateWithObject:@"abc"] ||
      [predicate evaluateWithObject:@"bc"])
    return -4;
  [pool drain];
  return 0;
}

// https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/KeyValueCoding/CollectionOperators.html
int test_key_paths(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSMutableDictionary *leaf =
      [NSMutableDictionary dictionaryWithObject:[NSNumber numberWithInt:4]
                                         forKey:@"cost"];
  NSMutableDictionary *root =
      [NSMutableDictionary dictionaryWithObject:leaf forKey:@"leaf"];
  [root setValue:[NSNumber numberWithInt:5] forKeyPath:@"leaf.cost"];
  if ([[leaf objectForKey:@"cost"] intValue] != 5 || [root count] != 1)
    return -1;
  // The path can leave the dictionaries.
  [leaf setObject:@"abc" forKey:@"text"];
  if ([[root valueForKeyPath:@"leaf.text.length"] intValue] != 3)
    return -2;
  if ([[root valueForKeyPath:@"leaf.@count"] intValue] != 2)
    return -3;
  if ([root valueForKeyPath:@"none.cost"] != nil)
    return -4;
  id other = [NSDictionary dictionaryWithObject:[NSNumber numberWithInt:11]
                                         forKey:@"cost"];
  NSArray *items = [NSArray arrayWithObjects:leaf, other, leaf, nil];
  id holder = [NSDictionary dictionaryWithObject:items forKey:@"items"];
  if ([[holder valueForKeyPath:@"items.@sum.cost"] intValue] != 21 ||
      [[holder valueForKeyPath:@"items.@avg.cost"] intValue] != 7 ||
      [[holder valueForKeyPath:@"items.@min.cost"] intValue] != 5 ||
      [[holder valueForKeyPath:@"items.@max.cost"] intValue] != 11)
    return -5;
  if ([[holder valueForKeyPath:@"items.@unionOfObjects.cost"] count] != 3 ||
      [[holder valueForKeyPath:@"items.@distinctUnionOfObjects.cost"] count] !=
          2)
    return -6;
  // The array has an element for each object without a value.
  NSArray *texts = [holder valueForKeyPath:@"items.text"];
  if ([texts count] != 3 || [texts objectAtIndex:1] != (id)[NSNull null])
    return -7;
  NSSet *set = [NSSet setWithObjects:@"a", @"b", @"cc", nil];
  if ([[set valueForKey:@"length"] count] != 2)
    return -8;
  NSSet *larger = [set setByAddingObject:@"d"];
  if ([larger count] != 4 || [set count] != 3 ||
      [[set setByAddingObject:@"a"] count] != 3)
    return -9;
  [pool drain];
  return 0;
}

static void sum_set_value(const void *value, void *context) {
  *(int *)context += [(NSNumber *)value intValue];
}

int test_CFSet_CFDictionary_values(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  id one = [NSNumber numberWithInt:1];
  id two = [NSNumber numberWithInt:2];
  int sum = 0;
  CFSetApplyFunction((CFSetRef)[NSSet setWithObjects:one, two, nil],
                     sum_set_value, &sum);
  if (sum != 3)
    return -1;
  CFDictionaryRef dict = (CFDictionaryRef)[NSDictionary
      dictionaryWithObjectsAndKeys:one, @"a", one, @"b", two, @"c", nil];
  if (CFDictionaryGetCountOfValue(dict, one) != 2 ||
      CFDictionaryGetCountOfValue(dict, @"a") != 0)
    return -2;
  if (CFDictionaryGetCountOfKey(dict, @"a") != 1 ||
      CFDictionaryGetCountOfKey(dict, @"d") != 0)
    return -3;
  [pool drain];
  return 0;
}

struct GeocoderTestBlockDescriptor {
  unsigned long reserved, size;
};
struct GeocoderTestBlock {
  void *isa;
  int flags;
  int reserved;
  void (*invoke)(struct GeocoderTestBlock *, id, id);
  const struct GeocoderTestBlockDescriptor *descriptor;
  int *result;
};
static void geocoder_test_invoke(struct GeocoderTestBlock *block, id placemarks,
                                 id error) {
  *block->result = placemarks == nil ? (int)[(NSError *)error code] : -1;
}
@interface NSObject (GeocoderTest)
- (void)geocodeAddressString:(NSString *)address completionHandler:(id)handler;
@end

// The handler gets the error for a device without a network connection.
// https://developer.apple.com/documentation/corelocation/clgeocoder
int test_CLGeocoder(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  int result = 0;
  const struct GeocoderTestBlockDescriptor descriptor = {
      0, sizeof(struct GeocoderTestBlock)};
  struct GeocoderTestBlock block = {
      NULL, 0, 0, geocoder_test_invoke, &descriptor, &result};
  id geocoder = [[NSClassFromString(@"CLGeocoder") new] autorelease];
  [geocoder geocodeAddressString:@"Cupertino" completionHandler:(id)&block];
  if (result != 0)
    return -1; // too early
  [[NSRunLoop currentRunLoop]
      runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.1]];
  [pool drain];
  return result == 2 ? 0 : -2;
}

// https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/CoreAnimation_guide/Key-ValueCodingExtensions/Key-ValueCodingExtensions.html
int test_CALayer_key_paths(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  CALayer *layer = [CALayer layer];
  [layer setValue:[NSNumber numberWithFloat:M_PI_2]
       forKeyPath:@"transform.rotation.z"];
  [layer setValue:[NSNumber numberWithFloat:3] forKeyPath:@"transform.scale.x"];
  [layer setValue:[NSNumber numberWithFloat:20]
       forKeyPath:@"transform.translation.y"];
  CGAffineTransform transform = [layer affineTransform];
  if (fabsf(transform.a) > 0.001 || fabsf(transform.b - 3) > 0.001 ||
      fabsf(transform.c + 1) > 0.001 || transform.ty != 20)
    return -1;
  if (fabsf([[layer valueForKeyPath:@"transform.rotation"] floatValue] -
            M_PI_2) > 0.001)
    return -2;
  [layer setValue:[NSNumber numberWithFloat:12] forKeyPath:@"position.x"];
  [layer setValue:[NSNumber numberWithFloat:34]
       forKeyPath:@"bounds.size.width"];
  if (layer.position.x != 12 || layer.bounds.size.width != 34)
    return -3;
  if ([[layer valueForKeyPath:@"bounds.size"] CGSizeValue].width != 34)
    return -4;
  [pool drain];
  return 0;
}
