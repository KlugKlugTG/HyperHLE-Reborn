/*
 * Standalone CI-only replacement for the GUI TestApp's delegate. No game
 * content is required, and the guest deliberately does not call synchronize.
 */
#include "GUITestsAppDelegate.h"
#include <stdio.h>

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
    puts("HH432: READY");
  } else if (restored) {
    puts("HH432: RESTORED");
  } else {
    puts("HH432: INVALID partial defaults");
  }
  fflush(stdout);
}

- (void)applicationWillTerminate:(id)unused {
  [[NSUserDefaults standardUserDefaults] setObject:@"on-terminate" forKey:@"HH432Late"];
  puts("HH432: TERMINATION WRITE");
  fflush(stdout);
}
@end
