/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#include "system_headers.h"
#include <stdio.h>

@interface NSDictionary (DictionaryConvenienceAudit)
- (id)keyEnumerator;
- (id)objectEnumerator;
- (NSArray *)allValues;
- (NSArray *)allKeysForObject:(id)object;
- (id)objectForKeyedSubscript:(id)key;
@end

@interface NSMutableDictionary : NSDictionary
+ (instancetype)dictionaryWithCapacity:(NSUInteger)capacity;
- (void)setObject:(id)object forKey:(id)key;
- (void)removeObjectForKey:(id)key;
- (void)setObject:(id)object forKeyedSubscript:(id)key;
- (void)setValue:(id)object forKey:(id)key;
- (void)addEntriesFromDictionary:(NSDictionary *)other;
- (void)setDictionary:(NSDictionary *)other;
- (void)removeAllObjects;
@end

@interface NSObject (DictionaryAuditEnumerator)
- (id)nextObject;
- (BOOL)isEqual:(id)other;
@end

// A concrete backing dictionary is intentionally not the receiver's
// private host-side storage. Both subclasses override Apple's primitives.
// https://developer.apple.com/documentation/foundation/nsdictionary
// https://developer.apple.com/documentation/foundation/nsmutabledictionary
@interface AuditImmutableDictionary : NSDictionary {
  NSDictionary *backing;
}
@end
@implementation AuditImmutableDictionary
- (id)initWithObjects:(const id [])objects
              forKeys:(const id [])keys
                count:(NSUInteger)count {
  self = [super init];
  if (self)
    backing = [[NSDictionary dictionaryWithObjects:objects
                                           forKeys:keys
                                             count:count] retain];
  return self;
}
- (NSUInteger)count { return [backing count]; }
- (id)objectForKey:(id)key { return [backing objectForKey:key]; }
- (id)keyEnumerator { return [backing keyEnumerator]; }
- (void)dealloc {
  [backing release];
  [super dealloc];
}
@end

@interface AuditMutableDictionary : NSMutableDictionary {
  NSMutableDictionary *backing;
}
@end
@implementation AuditMutableDictionary
- (id)initWithObjects:(const id [])objects
              forKeys:(const id [])keys
                count:(NSUInteger)count {
  self = [super init];
  if (self)
    backing = [[NSMutableDictionary dictionaryWithObjects:objects
                                                  forKeys:keys
                                                    count:count] retain];
  return self;
}
- (NSUInteger)count { return [backing count]; }
- (id)objectForKey:(id)key { return [backing objectForKey:key]; }
- (id)keyEnumerator { return [backing keyEnumerator]; }
- (void)setObject:(id)object forKey:(id)key {
  [backing setObject:object forKey:key];
}
- (void)removeObjectForKey:(id)key { [backing removeObjectForKey:key]; }
- (void)dealloc {
  [backing release];
  [super dealloc];
}
@end

static NSMutableDictionary *new_audit_mutable(void) {
  id keys[] = {@"key"};
  id values[] = {@"value"};
  return [AuditMutableDictionary dictionaryWithObjects:values
                                              forKeys:keys
                                                count:1];
}

// Call the selectors even if absent, distinguishing silent fallback from an
// exception and from a selector which is present but writes the wrong store.
#define AUDIT(bit, label, receiver, sel_name, ...)                            \
  do {                                                                         \
    BOOL available = [(receiver) respondsToSelector:@selector(sel_name)];       \
    BOOL ok = NO;                                                              \
    BOOL raised = NO;                                                          \
    @try {                                                                     \
      __VA_ARGS__                                                              \
    } @catch (id error) {                                                       \
      (void)error;                                                              \
      raised = YES;                                                            \
    }                                                                          \
    printf("DICT_AUDIT %s responds=%d raised=%d ok=%d\n", label,                 \
           (int)available, (int)raised, (int)ok);                               \
    if (!ok)                                                                   \
      failures |= (bit);                                                       \
  } while (0)

int test_dictionary_public_subclass_conveniences(void) {
  NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
  id keys[] = {@"key"};
  id values[] = {@"value"};
  NSDictionary *reader = [AuditImmutableDictionary dictionaryWithObjects:values
                                                                  forKeys:keys
                                                                    count:1];
  NSMutableDictionary *dict = new_audit_mutable();
  if ([reader count] != 1 || ![[reader objectForKey:@"key"] isEqual:@"value"] ||
      [dict count] != 1 || ![[dict objectForKey:@"key"] isEqual:@"value"]) {
    printf("DICT_AUDIT fixture-invalid\n");
    [pool drain];
    return -1024;
  }

  unsigned failures = 0;
  AUDIT(1, "allValues", reader, allValues,
        NSArray *array = [reader allValues];
        ok = [array count] == 1 && [[array objectAtIndex:0] isEqual:@"value"];);
  AUDIT(2, "objectEnumerator", reader, objectEnumerator,
        ok = [[[reader objectEnumerator] nextObject] isEqual:@"value"];);
  AUDIT(4, "allKeysForObject", reader, allKeysForObject:,
        NSArray *array = [reader allKeysForObject:@"value"];
        ok = [array count] == 1 && [[array objectAtIndex:0] isEqual:@"key"];);
  AUDIT(8, "keyedGet", reader, objectForKeyedSubscript:,
        ok = [[reader objectForKeyedSubscript:@"key"] isEqual:@"value"];);
  AUDIT(16, "keyedSet", dict, setObject:forKeyedSubscript:,
        [dict setObject:@"second" forKeyedSubscript:@"extra"];
        BOOL added = [[dict objectForKey:@"extra"] isEqual:@"second"];
        [dict setObject:nil forKeyedSubscript:@"extra"];
        ok = added && [dict objectForKey:@"extra"] == nil;);

  NSDictionary *source = @{@"extra": @"second"};
  dict = new_audit_mutable();
  AUDIT(32, "addEntries", dict, addEntriesFromDictionary:,
        [dict addEntriesFromDictionary:source];
        ok = [dict count] == 2 && [[dict objectForKey:@"extra"] isEqual:@"second"];);
  dict = new_audit_mutable();
  AUDIT(64, "removeAll", dict, removeAllObjects,
        [dict removeAllObjects]; ok = [dict count] == 0;);
  dict = new_audit_mutable();
  AUDIT(128, "setDictionary", dict, setDictionary:,
        [dict setDictionary:source];
        ok = [dict count] == 1 && [dict objectForKey:@"key"] == nil &&
             [[dict objectForKey:@"extra"] isEqual:@"second"];);
  dict = new_audit_mutable();
  AUDIT(256, "kvcSet", dict, setValue:forKey:,
        [dict setValue:@"second" forKey:@"extra"];
        BOOL added = [[dict objectForKey:@"extra"] isEqual:@"second"];
        [dict setValue:nil forKey:@"extra"];
        ok = added && [dict objectForKey:@"extra"] == nil;);
  AUDIT(512, "capacity", [AuditMutableDictionary class], dictionaryWithCapacity:,
        NSMutableDictionary *empty = [AuditMutableDictionary dictionaryWithCapacity:2];
        [empty setObject:@"second" forKey:@"extra"];
        ok = [empty count] == 1 && [[empty objectForKey:@"extra"] isEqual:@"second"];);
  printf("DICT_AUDIT failures=%u\n", failures);
  [pool drain];
  return -(int)failures;
}
