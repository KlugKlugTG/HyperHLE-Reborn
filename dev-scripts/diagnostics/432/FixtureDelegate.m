/*
 * Standalone CI-only replacement for the GUI TestApp's delegate. No game
 * content is required, and the guest deliberately does not call synchronize.
 */
#include "GUITestsAppDelegate.h"
#include <stdio.h>
#include <unistd.h>

@interface NSMutableDictionary : NSDictionary
- (void)setObject:(id)value forKey:(id)key;
- (id)objectForKey:(id)key;
@end

static BOOL stalls(NSString *name) {
  return [[[NSBundle mainBundle] bundleIdentifier] isEqualToString:name];
}

static void stall(void) {
  puts("HH432: CONTROLLED STALL");
  fflush(stdout);
  for (;;) { sleep(1); }
}

static UIWindow *testWindow;

@implementation GUITestsAppDelegate
- (void)setMainView:(UIView *)view {
  [testWindow addSubview:view];
}

- (void)applicationDidFinishLaunching:(id)unused {
  NSUserDefaults *defaults = [NSUserDefaults standardUserDefaults];
  NSString *early = [defaults objectForKey:@"HH432Early"];
  NSString *late = [defaults objectForKey:@"HH432Late"];
  BOOL restored = [early isEqualToString:@"first"] &&
                  [late isEqualToString:@"on-terminate"];
  BOOL fresh = early == nil && late == nil;
  testWindow = [[UIWindow alloc] initWithFrame:[[UIScreen mainScreen] applicationFrame]];
  UIView *view = [[UIView alloc] initWithFrame:[testWindow bounds]];
  [view setBackgroundColor:restored ? [UIColor greenColor] : [UIColor redColor]];
  [testWindow addSubview:view];
  [view release];
  [testWindow makeKeyAndVisible];
  if (fresh) {
    [defaults setObject:@"first" forKey:@"HH432Early"];
    NSMutableDictionary *dict = [NSMutableDictionary new];
    [dict setObject:@"first" forKey:@"value"];
    [defaults setObject:dict forKey:@"HH432Nested"];
    [dict release];
    puts("HH432: READY");
  } else if (restored) {
    puts("HH432: RESTORED");
  } else {
    puts([early isEqualToString:@"first"] && late == nil
        ? "HH432: EARLY ONLY" : "HH432: INVALID defaults");
  }
  fflush(stdout);
}

- (void)applicationWillResignActive:(id)unused {
  if (stalls(@"com.hyperhle.lifecycle.fixture.stall-resign")) { stall(); }
}

- (void)applicationWillTerminate:(id)unused {
  if (stalls(@"com.hyperhle.lifecycle.fixture.stall")) { stall(); }
  NSUserDefaults *defaults = [NSUserDefaults standardUserDefaults];
  [defaults setObject:@"on-terminate" forKey:@"HH432Late"];
  // Defaults retains nested values. Mutate without calling its setter.
  NSMutableDictionary *dict = [defaults objectForKey:@"HH432Nested"];
  if ([(NSString *)[dict objectForKey:@"value"] isEqualToString:@"first"]) {
    [dict setObject:@"on-terminate" forKey:@"value"];
  }
  puts("HH432: TERMINATION WRITE");
  fflush(stdout);
}
@end
