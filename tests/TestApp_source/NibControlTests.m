/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

#import "system_headers.h"

@interface UITableViewCell : UIView
- (UIView *)contentView;
@end

@interface UIControl (NibControlTests)
- (BOOL)isEnabled;
- (void)touchesBegan:(NSSet *)touches withEvent:(UIEvent *)event;
- (void)touchesMoved:(NSSet *)touches withEvent:(UIEvent *)event;
- (void)touchesEnded:(NSSet *)touches withEvent:(UIEvent *)event;
@end

@interface UISwitch : UIControl
- (BOOL)isOn;
@end

@interface UISlider : UIControl
- (float)value;
- (float)minimumValue;
- (float)maximumValue;
@end

@interface UITextField : UIControl
- (NSString *)text;
- (void)setText:(NSString *)text;
- (void)insertText:(NSString *)text;
- (void)deleteBackward;
@end

@interface NSSet (NibControlTests)
+ (instancetype)setWithObject:(id)object;
@end

@interface NibControlTouch : NSObject {
@public
  UIView *cell;
  CGPoint point;
}
- (CGPoint)locationInView:(UIView *)view;
@end

@implementation NibControlTouch
- (CGPoint)locationInView:(UIView *)view {
  return [cell convertPoint:point toView:view];
}
@end

@interface NibControlTarget : NSObject {
@public
  int changes;
  id sender;
}
- (void)changed:(id)control;
@end

@implementation NibControlTarget
- (void)changed:(id)control {
  changes++;
  sender = control;
}
@end

// A custom nib cell's contentView is the superview of its archived controls.
// Replacing it with an empty overlay renders the controls but blocks touches.
// https://developer.apple.com/documentation/uikit/uitableviewcell/contentview
// https://developer.apple.com/documentation/uikit/uicontrol/isenabled
// https://developer.apple.com/documentation/uikit/uislider/maximumvalue
// https://developer.apple.com/documentation/uikit/uicontrol/event/editingchanged
// https://developer.apple.com/documentation/uikit/uikeyinput
int test_UITableViewCell_nib_controls(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSObject *owner = [NSObject new];
  NSArray *objects = [[NSBundle mainBundle] loadNibNamed:@"CellControls"
                                                   owner:owner
                                                 options:nil];
  NibControlTouch *touch = [NibControlTouch new];
  NibControlTarget *target = [NibControlTarget new];
  int result = 0;
  if ([objects count] != 1) {
    result = -1;
    goto cleanup;
  }
  UITableViewCell *cell = [objects objectAtIndex:0];
  UIView *content = [cell contentView];
  if ([[cell subviews] count] != 1 ||
      [[cell subviews] objectAtIndex:0] != content ||
      [[content subviews] count] != 3) {
    result = -2;
    goto cleanup;
  }
  UISwitch *toggle = (UISwitch *)[[content subviews] objectAtIndex:0];
  UISlider *slider = (UISlider *)[[content subviews] objectAtIndex:1];
  UITextField *field = (UITextField *)[[content subviews] objectAtIndex:2];
  if ([cell hitTest:CGPointMake(240, 18) withEvent:nil] != toggle ||
      [cell hitTest:CGPointMake(160, 60) withEvent:nil] != slider ||
      [cell hitTest:CGPointMake(160, 100) withEvent:nil] != field) {
    result = -3;
    goto cleanup;
  }
  if (![toggle isEnabled] || [toggle isOn] || [slider minimumValue] != 0.0f ||
      [slider maximumValue] != 1.0f || [slider value] != 0.5f) {
    result = -4;
    goto cleanup;
  }
  touch->cell = cell;
  touch->point = CGPointMake(240, 18);
  NSSet *touches = [NSSet setWithObject:touch];
  [toggle addTarget:target action:@selector(changed:) forControlEvents:1 << 12];
  [toggle touchesBegan:touches withEvent:nil];
  [toggle touchesEnded:touches withEvent:nil];
  if (![toggle isOn] || target->changes != 1 || target->sender != toggle) {
    result = -5;
    goto cleanup;
  }
  [slider addTarget:target action:@selector(changed:) forControlEvents:1 << 12];
  touch->point = CGPointMake(160, 60);
  [slider touchesBegan:touches withEvent:nil];
  touch->point = CGPointMake(299, 60);
  [slider touchesMoved:touches withEvent:nil];
  [slider touchesEnded:touches withEvent:nil];
  if ([slider value] < 0.99f || target->changes < 3 ||
      target->sender != slider) {
    result = -6;
    goto cleanup;
  }
  if (![[field text] isEqualToString:@"Guest"]) {
    result = -7;
    goto cleanup;
  }
  UIView *textLabel = [[field subviews] objectAtIndex:0];
  if ([textLabel frame].size.width != 280 ||
      [textLabel frame].size.height != 25) {
    result = -8;
    goto cleanup;
  }
  [field setFrame:CGRectMake(20, 90, 260, 25)];
  if ([textLabel frame].size.width != 260) {
    result = -9;
    goto cleanup;
  }
  target->changes = 0;
  [field addTarget:target action:@selector(changed:) forControlEvents:1 << 17];
  [field setText:@"Player"];
  if (target->changes != 0) {
    result = -10;
    goto cleanup;
  }
  [field insertText:@"X"];
  if (![[field text] isEqualToString:@"PlayerX"] || target->changes != 1 ||
      target->sender != field) {
    result = -11;
    goto cleanup;
  }
  [field deleteBackward];
  if (![[field text] isEqualToString:@"Player"] || target->changes != 2) {
    result = -12;
    goto cleanup;
  }
cleanup:
  [target release];
  [touch release];
  [owner release];
  [pool drain];
  return result;
}

@interface UIView (TableTouchProbe)
- (void)touchesBegan:(NSSet *)touches withEvent:(UIEvent *)event;
- (void)touchesEnded:(NSSet *)touches withEvent:(UIEvent *)event;
- (void)setDataSource:(id)source;
- (void)setDelegate:(id)delegate;
- (void)reloadData;
- (id)indexPathForRowAtPoint:(CGPoint)point;
- (id)indexPathForSelectedRow;
- (void)selectRowAtIndexPath:(id)path animated:(BOOL)animated scrollPosition:(int)position;
- (void)setAllowsSelection:(BOOL)allows;
- (void)setProgress:(float)value;
- (float)progress;
- (UIView *)scrollView;
@end

@interface TableTouchProbe : NSObject {
@public
  int selections;
}
@end

@implementation TableTouchProbe
- (int)tableView:(id)table numberOfRowsInSection:(int)section {
  return 2;
}
- (id)tableView:(id)table cellForRowAtIndexPath:(id)path {
  return [[[UITableViewCell alloc] initWithFrame:CGRectMake(0, 0, 100, 44)] autorelease];
}
- (void)tableView:(id)table didSelectRowAtIndexPath:(id)path {
  if ([table indexPathForSelectedRow] == path)
    selections++;
  [table reloadData];
}
@end

// https://developer.apple.com/documentation/uikit/uitableviewdelegate/tableview(_:didselectrowat:)
int test_table_touch_and_progress(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  TableTouchProbe *probe = [TableTouchProbe new];
  CGRect frame = CGRectMake(0, 0, 200, 120);
  UIView *table = [[objc_getClass("UITableView") alloc] initWithFrame:frame];
  [table setDelegate:probe];
  [table setDataSource:probe];
  NibControlTouch *touch = [NibControlTouch new];
  touch->cell = table;
  touch->point = CGPointMake(20, 50);
  NSSet *set = [NSSet setWithObject:touch];
  id path = [table indexPathForRowAtPoint:touch->point];
  [table selectRowAtIndexPath:path animated:NO scrollPosition:0];
  int result = 0;
  if (!path || [table indexPathForSelectedRow] != path || probe->selections)
    result = -1;
  [table setAllowsSelection:NO];
  [table touchesBegan:set withEvent:nil];
  [table touchesEnded:set withEvent:nil];
  if (probe->selections)
    result = -2;
  [table setAllowsSelection:YES];
  [table touchesBegan:set withEvent:nil];
  [table touchesEnded:set withEvent:nil];
  if (probe->selections != 1 || [table indexPathForSelectedRow])
    result = -3;
  UIView *bar = [[objc_getClass("UIProgressView") alloc] initWithFrame:frame];
  [bar setProgress:1.5f];
  if ([bar progress] != 1.0f)
    result = -4;
  [bar setProgress:0.25f];
  if ([bar progress] != 0.25f || [[bar subviews] count] != 2 ||
      [[[bar subviews] objectAtIndex:1] frame].size.width != 50)
    result = -5;
  UIView *web = [[objc_getClass("UIWebView") alloc] initWithFrame:frame];
  if ([web bounds].size.width != 200 || [web scrollView] == web ||
      ![web scrollView] || [web scrollView] != [web scrollView])
    result = -6;
  [web release];
  [bar release];
  [touch release];
  [table release];
  [probe release];
  [pool drain];
  return result;
}

@interface UIView (WebViewTests)
- (void)loadRequest:(id)request;
- (void)loadHTMLString:(NSString *)html baseURL:(NSURL *)url;
- (void)stopLoading;
- (id)request;
- (NSString *)stringByEvaluatingJavaScriptFromString:(NSString *)script;
@end

@interface NSObject (WebViewTests)
+ (id)requestWithURL:(NSURL *)url;
- (NSURL *)URL;
@end

@interface WebViewProbe : NSObject {
@public
  BOOL allows;
  int type;
  int starts;
  int finishes;
  int failures;
  NSString *address;
}
@end

@implementation WebViewProbe
- (BOOL)webView:(id)web
    shouldStartLoadWithRequest:(id)request
                navigationType:(int)navigationType {
  [address release];
  address = [[[request URL] absoluteString] retain];
  type = navigationType;
  return allows;
}
- (void)webViewDidStartLoad:(id)web {
  starts++;
}
- (void)webViewDidFinishLoad:(id)web {
  finishes++;
}
- (void)webView:(id)web didFailLoadWithError:(id)error {
  failures++;
}
- (void)dealloc {
  [address release];
  [super dealloc];
}
@end

// The delegate decides about every load, which is how logins see that they are
// done, and is told about nothing else if it refuses one.
// https://developer.apple.com/documentation/uikit/uiwebviewdelegate/webview(_:shouldstartloadwith:navigationtype:)
int test_web_view_delegate_decides(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  int result = 0;
  WebViewProbe *probe = [WebViewProbe new];
  UIView *web = [[objc_getClass("UIWebView") alloc]
      initWithFrame:CGRectMake(0, 0, 200, 120)];
  [web setDelegate:probe];
  NSString *address = @"fbconnect://success#access_token=1&expires_in=0";
  id request = [objc_getClass("NSURLRequest")
      requestWithURL:[NSURL URLWithString:address]];
  [web loadRequest:request];
  if (![probe->address isEqualToString:address] || probe->type != 5)
    result = -1;
  if (probe->starts || probe->finishes || probe->failures || [web request])
    result = -2;
  [web stopLoading];
  if (probe->failures)
    result = -3;
  probe->allows = YES;
  [web loadHTMLString:@"" baseURL:nil];
  if (![probe->address isEqualToString:@"about:blank"] || probe->type != 5)
    result = -4;
  NSString *agent =
      [web stringByEvaluatingJavaScriptFromString:@"navigator.userAgent"];
  if (![agent hasPrefix:@"Mozilla/5.0 (iP"])
    result = -5;
  [web setDelegate:nil];
  [web release];
  [probe release];
  [pool drain];
  return result;
}

@interface UIView (ArchivedProperties)
- (BOOL)adjustsFontSizeToFitWidth;
- (float)minimumFontSize;
- (float)minimumScaleFactor;
- (int)baselineAdjustment;
- (CGSize)shadowOffset;
- (BOOL)isEnabled;
- (BOOL)isHighlighted;
- (BOOL)isSelected;
- (BOOL)showsTouchWhenHighlighted;
- (CGSize)contentSize;
- (BOOL)isPagingEnabled;
- (BOOL)isScrollEnabled;
- (BOOL)bounces;
- (float)maximumZoomScale;
- (NSString *)placeholder;
- (BOOL)isSecureTextEntry;
- (int)returnKeyType;
- (NSString *)titleForSegmentAtIndex:(unsigned)index;
- (int)selectedSegmentIndex;
- (int)numberOfPages;
- (int)currentPage;
@end

// The settings made in Interface Builder. The segments of S-Mind have titles,
// and its labels shrink their text.
// https://developer.apple.com/documentation/uikit/uilabel/adjustsfontsizetofitwidth
int test_archived_view_properties(void) {
  NSAutoreleasePool *pool = [NSAutoreleasePool new];
  NSArray *views = [[NSBundle mainBundle] loadNibNamed:@"ArchivedProperties"
                                                 owner:nil
                                               options:nil];
  if ([views count] != 6)
    return -1;
  UIView *label = [views objectAtIndex:0];
  if (![label adjustsFontSizeToFitWidth] || [label minimumFontSize] != 10 ||
      [label minimumScaleFactor] != 0.5 || [label baselineAdjustment] != 1)
    return -2;
  CGSize offset = [label shadowOffset];
  if (offset.width != 2 || offset.height != 3 || ![label isHighlighted] ||
      [label isEnabled])
    return -3;
  UIView *scrollView = [views objectAtIndex:1];
  CGSize size = [scrollView contentSize];
  if (size.width != 300 || size.height != 400 ||
      ![scrollView isPagingEnabled] || [scrollView isScrollEnabled] ||
      ![scrollView bounces] || [scrollView maximumZoomScale] != 4)
    return -4;
  UIView *button = [views objectAtIndex:2];
  if ([button isEnabled] || ![button isSelected] ||
      ![button showsTouchWhenHighlighted])
    return -5;
  UIView *field = [views objectAtIndex:3];
  if (![field isEnabled] || ![[field placeholder] isEqualToString:@"Name"] ||
      ![field isSecureTextEntry] || [field returnKeyType] != 9)
    return -6;
  UIView *segments = [views objectAtIndex:4];
  if (![[segments titleForSegmentAtIndex:0] isEqualToString:@"Easy"] ||
      ![[segments titleForSegmentAtIndex:1] isEqualToString:@"Hard"] ||
      [segments selectedSegmentIndex] != 1)
    return -7;
  UIView *pages = [views objectAtIndex:5];
  if ([pages numberOfPages] != 5 || [pages currentPage] != 2)
    return -8;
  [pool drain];
  return 0;
}
