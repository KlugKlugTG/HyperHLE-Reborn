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
    BOOL is_first =
        [[achievement identifier] isEqualToString:@"org.touchhle.testapp.first"];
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
  sdk_ok = result == 59.25 && [leaderboard isEqualToString:@"3001"] &&
           lowest_first;
}
@end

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
