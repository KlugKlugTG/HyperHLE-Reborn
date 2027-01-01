/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
// Tests for the achievement services. tests/integration.rs checks what is in
// the database afterwards.
//
// GameKit is newer than the SDK, so this declares what it needs of it:
// https://github.com/phracker/MacOSX-SDKs (GameKit.framework)
// The other classes have the signatures of the libraries that are part of
// games, see src/achievements/sdk.rs.

#import "system_headers.h"

void *memset(void *, int, size_t);

@interface NSDate : NSObject
+ (NSDate *)dateWithTimeIntervalSinceNow:(double)seconds;
@end
@interface NSRunLoop : NSObject
+ (NSRunLoop *)mainRunLoop;
- (BOOL)runMode:(NSString *)mode beforeDate:(NSDate *)date;
@end
extern NSString *const NSDefaultRunLoopMode;

@interface GKAchievement : NSObject
+ (void)loadAchievementsWithCompletionHandler:(id)handler;
+ (void)resetAchievementsWithCompletionHandler:(id)handler;
+ (void)reportAchievements:(NSArray *)list withCompletionHandler:(id)handler;
- (id)initWithIdentifier:(NSString *)identifier;
- (NSString *)identifier;
- (double)percentComplete;
- (void)setPercentComplete:(double)percent;
- (BOOL)isCompleted;
- (NSDate *)lastReportedDate;
- (void)reportAchievementWithCompletionHandler:(id)handler;
@end

@interface GKScore : NSObject
- (id)initWithCategory:(NSString *)category;
- (NSString *)category;
- (NSString *)playerID;
- (long long)value;
- (void)setValue:(long long)value;
- (int)rank;
- (NSDate *)date;
- (void)reportScoreWithCompletionHandler:(id)handler;
@end

@interface GKLeaderboard : NSObject
+ (void)loadCategoriesWithCompletionHandler:(id)handler;
- (void)setCategory:(NSString *)category;
- (NSRange)range;
- (int)timeScope;
- (GKScore *)localPlayerScore;
- (void)loadScoresWithCompletionHandler:(id)handler;
@end

@interface GKPlayer : NSObject
+ (void)loadPlayersForIdentifiers:(NSArray *)identifiers
            withCompletionHandler:(id)handler;
- (NSString *)playerID;
@end
@interface GKLocalPlayer : GKPlayer
+ (GKLocalPlayer *)localPlayer;
- (void)loadDefaultLeaderboardIdentifierWithCompletionHandler:(id)handler;
- (void)setDefaultLeaderboardIdentifier:(NSString *)identifier
                      completionHandler:(id)handler;
@end

// A block without captured variables, as clang would make it.
// https://clang.llvm.org/docs/Block-ABI-Apple.html
struct Handler {
  void *isa;
  int flags, reserved;
  void (*invoke)(void *, id, id, id);
  const unsigned long *descriptor;
};
static const unsigned long handler_descriptor[] = {0, sizeof(struct Handler)};

static int handler_calls;
static id handler_arguments[3];

static void handler_invoke(void *block, id a, id b, id c) {
  handler_calls++;
  handler_arguments[0] = [a retain];
  handler_arguments[1] = [b retain];
  handler_arguments[2] = [c retain];
}

static struct Handler handler_storage;
static id new_handler(void) {
  struct Handler handler = {NULL, 0, 0, handler_invoke, handler_descriptor};
  handler_storage = handler;
  handler_calls = 0;
  memset(handler_arguments, 0, sizeof(handler_arguments));
  return (id)&handler_storage;
}

// Whether the handler is called once, after the method has returned.
static BOOL handler_was_called(void) {
  if (handler_calls != 0)
    return NO;
  // The handler must have been copied.
  memset(&handler_storage, 0, sizeof(handler_storage));
  for (int i = 0; i < 9 && !handler_calls; i++) {
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:0.05];
    [[NSRunLoop mainRunLoop] runMode:NSDefaultRunLoopMode beforeDate:deadline];
  }
  return handler_calls == 1;
}

int test_GKAchievement(void) {
  [GKAchievement resetAchievementsWithCompletionHandler:new_handler()];
  if (!handler_was_called() || handler_arguments[0])
    return -1;

  GKAchievement *first =
      [[GKAchievement alloc] initWithIdentifier:@"org.touchhle.testapp.first"];
  if ([first percentComplete] != 0 || ![first lastReportedDate])
    return -2;
  [first setPercentComplete:50];
  [first reportAchievementWithCompletionHandler:new_handler()];
  if (!handler_was_called() || handler_arguments[0])
    return -3;
  // Progress never goes down.
  [first setPercentComplete:20];
  GKAchievement *secret =
      [[GKAchievement alloc] initWithIdentifier:@"org.touchhle.testapp.secret"];
  [secret setPercentComplete:100];
  if (![secret isCompleted] || [first isCompleted])
    return -4;
  NSArray *both = [NSArray arrayWithObjects:first, secret, nil];
  [GKAchievement reportAchievements:both withCompletionHandler:new_handler()];
  if (!handler_was_called() || handler_arguments[0])
    return -5;

  [GKAchievement loadAchievementsWithCompletionHandler:new_handler()];
  if (!handler_was_called() || handler_arguments[1])
    return -6;
  NSArray *loaded = handler_arguments[0];
  if ([loaded count] != 2)
    return -7;
  for (unsigned i = 0; i < 2; i++) {
    GKAchievement *achievement = [loaded objectAtIndex:i];
    BOOL is_first = [[achievement identifier]
        isEqualToString:@"org.touchhle.testapp.first"];
    if ([achievement percentComplete] != (is_first ? 50 : 100))
      return -8;
    if ([achievement isCompleted] == is_first)
      return -9;
  }

  // Games archive what they couldn't report.
  NSData *data = [NSKeyedArchiver archivedDataWithRootObject:secret];
  GKAchievement *copy = [NSKeyedUnarchiver unarchiveObjectWithData:data];
  if (![[copy identifier] isEqualToString:[secret identifier]] ||
      [copy percentComplete] != 100)
    return -10;
  // No handler is fine, too.
  [first reportAchievementWithCompletionHandler:nil];
  [first release];
  [secret release];
  return 0;
}

int test_GKScore_and_GKLeaderboard(void) {
  NSString *category = @"org.touchhle.testapp.score";
  GKScore *score = [[[GKScore alloc] initWithCategory:category] autorelease];
  [score reportScoreWithCompletionHandler:new_handler()];
  if (!handler_was_called() || [handler_arguments[0] code] != 9)
    return -1; // GKErrorScoreNotSet
  // More than a double can represent.
  long long best = (1LL << 53) + 1;
  long long values[] = {7, best, 12};
  for (int i = 0; i < 3; i++) {
    score = [[[GKScore alloc] initWithCategory:category] autorelease];
    [score setValue:values[i]];
    [score reportScoreWithCompletionHandler:new_handler()];
    if (!handler_was_called() || handler_arguments[0])
      return -2;
  }

  GKLeaderboard *board = [[[GKLeaderboard alloc] init] autorelease];
  if (!board || [board timeScope] != 2 || [board range].location != 1 ||
      [board range].length != 25)
    return -3;
  [board setCategory:category];
  [board loadScoresWithCompletionHandler:new_handler()];
  if (!handler_was_called() || handler_arguments[1])
    return -4;
  GKScore *loaded = [handler_arguments[0] lastObject];
  if ([handler_arguments[0] count] != 1 || [loaded value] != best ||
      [loaded rank] != 1 || ![loaded date] ||
      ![[loaded category] isEqualToString:category])
    return -5;
  if ([board localPlayerScore] != loaded)
    return -6;

  [GKLeaderboard loadCategoriesWithCompletionHandler:new_handler()];
  if (!handler_was_called() || handler_arguments[2] ||
      ![handler_arguments[0] containsObject:category] ||
      [handler_arguments[1] count] != [handler_arguments[0] count])
    return -7;

  GKLocalPlayer *player = [GKLocalPlayer localPlayer];
  if (![player isKindOfClass:[GKPlayer class]] ||
      ![[loaded playerID] isEqualToString:[player playerID]])
    return -8;
  NSArray *identifiers =
      [NSArray arrayWithObjects:@"unknown", [player playerID], nil];
  [GKPlayer loadPlayersForIdentifiers:identifiers
                withCompletionHandler:new_handler()];
  if (!handler_was_called() || [handler_arguments[0] count] != 1 ||
      [handler_arguments[0] lastObject] != player)
    return -9;

  [player setDefaultLeaderboardIdentifier:category
                        completionHandler:new_handler()];
  if (!handler_was_called() || handler_arguments[0])
    return -10;
  [player loadDefaultLeaderboardIdentifierWithCompletionHandler:new_handler()];
  if (!handler_was_called() || handler_arguments[1] ||
      ![handler_arguments[0] isEqual:category])
    return -11;
  return 0;
}

// Stand-ins for the libraries in games. Listening to them must not change
// what they get and return.

static int sdk_calls;
static BOOL sdk_ok;

@interface OFAchievementService : NSObject
@end
@implementation OFAchievementService
+ (double)updateAchievement:(NSString *)identifier
         andPercentComplete:(double)percent
        andShowNotification:(BOOL)show
                  onSuccess:(const void *)success
                  onFailure:(const void *)failure {
  sdk_calls++;
  sdk_ok = self == [OFAchievementService class] &&
           [identifier isEqualToString:@"1001"] && percent == 62.5 && show &&
           success == (void *)0x1234 && failure == (void *)0x5678;
  return percent * 2;
}
+ (void)unlockAchievement:(NSString *)identifier {
  sdk_calls++;
}
@end

@interface OFHighScoreService : NSObject
@end
@implementation OFHighScoreService
+ (void)setHighScore:(long long)score
      forLeaderboard:(NSString *)leaderboard
           onSuccess:(const void *)success
           onFailure:(const void *)failure {
  [self setHighScore:score
      withDisplayText:@"a text"
       forLeaderboard:leaderboard
             silently:YES
            onSuccess:success
            onFailure:failure];
}
+ (void)setHighScore:(long long)score
     withDisplayText:(NSString *)text
      forLeaderboard:(NSString *)leaderboard
            silently:(BOOL)silently
           onSuccess:(const void *)success
           onFailure:(const void *)failure {
  sdk_calls++;
  sdk_ok = score == -5000000000LL && [text isEqualToString:@"a text"] &&
           [leaderboard isEqualToString:@"2001"] && silently &&
           success == (void *)0x1234 && failure == (void *)0x5678;
}
@end

@interface CrystalSession : NSObject
@end
@implementation CrystalSession
+ (BOOL)postAchievement:(NSString *)identifier
            wasObtained:(BOOL)obtained
        withDescription:(NSString *)description
            alwaysPopup:(BOOL)popup {
  sdk_calls++;
  return obtained;
}
+ (void)postLeaderboardResult:(double)result
             forLeaderboardId:(NSString *)leaderboard
               lowestValFirst:(BOOL)lowest_first {
  sdk_calls++;
  sdk_ok =
      result == 59.25 && [leaderboard isEqualToString:@"3001"] && lowest_first;
}
@end

// The libraries' own screens are replaced. Nobody can close them in a test, so
// their delegates hear at once that they were.
static int openfeint_calls;
static int crystal_calls;
static BOOL original_was_called;

@interface LibraryDelegate : NSObject
@end
@implementation LibraryDelegate
- (void)dashboardWillAppear {
  openfeint_calls = openfeint_calls * 10 + 1;
}
- (void)dashboardDidAppear {
  openfeint_calls = openfeint_calls * 10 + 2;
}
- (void)dashboardWillDisappear {
  openfeint_calls = openfeint_calls * 10 + 3;
}
- (void)dashboardDidDisappear {
  openfeint_calls = openfeint_calls * 10 + 4;
}
- (void)crystalUiDeactivated {
  crystal_calls++;
}
@end

static LibraryDelegate *library_delegate;

// HyperHLE disables this class, so these methods are never called.
@interface OpenFeint : NSObject
@end
@implementation OpenFeint
+ (void)initializeWithProductKey:(NSString *)key
                       andSecret:(NSString *)secret
                  andDisplayName:(NSString *)name
                     andSettings:(id)settings
                    andDelegates:(id)container {
  original_was_called = YES;
}
+ (void)launchDashboard {
  original_was_called = YES;
}
+ (void)launchDashboardWithDelegate:(id)delegate {
  original_was_called = YES;
}
+ (void)launchDashboardWithHighscorePage:(NSString *)leaderboard {
  original_was_called = YES;
}
@end

@interface OFDelegatesContainer : NSObject
@end
@implementation OFDelegatesContainer
- (id)openFeintDelegate {
  return library_delegate;
}
@end

@interface CrystalSession (Screens)
+ (void)initWithAppID:(NSString *)app
             delegate:(id)delegate
              version:(float)version
                theme:(NSString *)theme
            secretKey:(NSString *)key;
+ (void)activateCrystalUIAtAchievements;
@end
@implementation CrystalSession (Screens)
+ (void)initWithAppID:(NSString *)app
             delegate:(id)delegate
              version:(float)version
                theme:(NSString *)theme
            secretKey:(NSString *)key {
}
+ (void)activateCrystalUIAtAchievements {
  original_was_called = YES;
}
@end

int test_achievement_library_screens(void) {
  [OpenFeint launchDashboard];
  if (openfeint_calls)
    return -1;
  library_delegate = [LibraryDelegate new];
  LibraryDelegate *other = library_delegate;
  id container = [OFDelegatesContainer new];
  [OpenFeint initializeWithProductKey:@"key"
                            andSecret:@"secret"
                       andDisplayName:@"TestApp"
                          andSettings:nil
                         andDelegates:container];
  [container release];
  [OpenFeint launchDashboard];
  if (openfeint_calls != 1234)
    return -2;
  openfeint_calls = 0;
  [OpenFeint launchDashboardWithHighscorePage:@"2001"];
  if (openfeint_calls != 1234)
    return -3;
  openfeint_calls = 0;
  [OpenFeint launchDashboardWithDelegate:other];
  if (openfeint_calls != 1234)
    return -4;
  [CrystalSession initWithAppID:@"1"
                       delegate:other
                        version:1
                          theme:nil
                      secretKey:nil];
  [CrystalSession activateCrystalUIAtAchievements];
  [other release];
  return crystal_calls == 1 && !original_was_called ? 0 : -5;
}

int test_achievement_libraries(void) {
  sdk_calls = 0;
  sdk_ok = NO;
  double result = [OFAchievementService updateAchievement:@"1001"
                                       andPercentComplete:62.5
                                      andShowNotification:YES
                                                onSuccess:(void *)0x1234
                                                onFailure:(void *)0x5678];
  if (sdk_calls != 1 || !sdk_ok || result != 125)
    return -1;
  // Also without knowing the class, and for something that isn't a string.
  id service = NSClassFromString(@"OFAchievementService");
  [service performSelector:@selector(unlockAchievement:) withObject:@"1002"];
  [service performSelector:@selector(unlockAchievement:) withObject:service];
  [service performSelector:@selector(unlockAchievement:) withObject:nil];
  if (sdk_calls != 4)
    return -2;
  NSMethodSignature *signature =
      [service methodSignatureForSelector:@selector(unlockAchievement:)];
  if ([signature numberOfArguments] != 3)
    return -3;
  // One method calls another. It's still one score.
  sdk_ok = NO;
  [OFHighScoreService setHighScore:-5000000000LL
                    forLeaderboard:@"2001"
                         onSuccess:(void *)0x1234
                         onFailure:(void *)0x5678];
  if (sdk_calls != 5 || !sdk_ok)
    return -4;
  if (![CrystalSession postAchievement:@"3002"
                           wasObtained:YES
                       withDescription:@"Smashed!"
                           alwaysPopup:NO] ||
      [CrystalSession postAchievement:@"3003"
                          wasObtained:NO
                      withDescription:@"Not yet"
                          alwaysPopup:NO])
    return -5;
  sdk_ok = NO;
  [CrystalSession postLeaderboardResult:59.25
                       forLeaderboardId:@"3001"
                         lowestValFirst:YES];
  return sdk_ok ? 0 : -6;
}

// The screens of Game Center. Nobody can close them in a test, so they close
// themselves at once, and the delegate must hear of it, once and later.

@interface NSObject (GKViewControllers)
- (void)setLeaderboardDelegate:(id)delegate;
- (void)setAchievementDelegate:(id)delegate;
- (void)setGameCenterDelegate:(id)delegate;
- (id)gameCenterDelegate;
- (void)setLeaderboardIdentifier:(NSString *)identifier;
- (NSString *)leaderboardCategory;
- (int)viewState;
- (id)initWithMatchRequest:(id)request;
- (id)matchRequest;
- (id)domain;
- (int)code;
- (void)setMatchmakerDelegate:(id)delegate;
- (void)setMinPlayers:(NSUInteger)count;
- (NSUInteger)minPlayers;
- (void)setMaxPlayers:(NSUInteger)count;
- (NSUInteger)maxPlayers;
- (void)viewDidAppear:(BOOL)animated;
- (void)viewWillAppear:(BOOL)animated;
- (void)viewWillDisappear:(BOOL)animated;
@end

static id finished_controllers[4];
static int finished_count;

@interface GameCenterDelegate : NSObject
@end
@implementation GameCenterDelegate
- (void)leaderboardViewControllerDidFinish:(id)controller {
  finished_controllers[finished_count++ & 3] = controller;
}
- (void)achievementViewControllerDidFinish:(id)controller {
  finished_controllers[finished_count++ & 3] = controller;
}
- (void)gameCenterViewControllerDidFinish:(id)controller {
  finished_controllers[finished_count++ & 3] = controller;
}
@end

int test_GKViewControllers(void) {
  id delegate = [GameCenterDelegate new];
  id controllers[3] = {
      [NSClassFromString(@"GKLeaderboardViewController") new],
      [NSClassFromString(@"GKAchievementViewController") new],
      [NSClassFromString(@"GKGameCenterViewController") new],
  };
  if (!controllers[0] || !controllers[1] || !controllers[2])
    return -1;
  [controllers[0] setLeaderboardDelegate:delegate];
  [controllers[1] setAchievementDelegate:delegate];
  [controllers[2] setGameCenterDelegate:delegate];
  // GKGameCenterViewControllerStateDefault
  if ([controllers[2] viewState] != -1 ||
      [controllers[2] gameCenterDelegate] != delegate)
    return -2;
  [controllers[2] setLeaderboardIdentifier:@"board"];
  if (![[controllers[2] leaderboardCategory] isEqual:@"board"])
    return -3;
  for (int i = 0; i < 3; i++) {
    finished_count = 0;
    [controllers[i] viewWillAppear:NO];
    if (finished_count)
      return -4;
    for (int j = 0; j < 50 && !finished_count; j++)
      [[NSRunLoop mainRunLoop]
             runMode:NSDefaultRunLoopMode
          beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
    if (finished_count != 1 || finished_controllers[0] != controllers[i])
      return -5 - i;
    [controllers[i] viewWillDisappear:NO];
    [controllers[i] release];
  }
  [delegate release];
  return 0;
}

static id matchmaking_error;

@interface MatchmakerDelegate : NSObject
@end
@implementation MatchmakerDelegate
- (void)matchmakerViewController:(id)controller didFailWithError:(id)error {
  finished_controllers[finished_count++ & 3] = controller;
  matchmaking_error = [error retain];
}
@end

// There are no other players, and games have to hear of it.
int test_GKMatchmakerViewController(void) {
  id request = [NSClassFromString(@"GKMatchRequest") new];
  [request setMinPlayers:2];
  [request setMaxPlayers:4];
  if (!request || [request minPlayers] != 2 || [request maxPlayers] != 4)
    return -1;
  id controller = [[NSClassFromString(@"GKMatchmakerViewController") alloc]
      initWithMatchRequest:request];
  [request release];
  if ([controller matchRequest] != request)
    return -2;
  id delegate = [MatchmakerDelegate new];
  [controller setMatchmakerDelegate:delegate];
  finished_count = 0;
  [controller viewDidAppear:NO];
  if (finished_count)
    return -3;
  for (int i = 0; i < 100 && !finished_count; i++)
    [[NSRunLoop mainRunLoop]
           runMode:NSDefaultRunLoopMode
        beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
  if (finished_count != 1 || finished_controllers[0] != controller)
    return -4;
  // GKErrorCommunicationsFailure
  if (![[matchmaking_error domain] isEqual:@"GKErrorDomain"] ||
      [matchmaking_error code] != 3)
    return -5;
  [matchmaking_error release];
  [controller release];
  [delegate release];
  return 0;
}
