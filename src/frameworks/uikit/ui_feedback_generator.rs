/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! UIKit feedback-generator classes. HyperHLE has no haptic device, but these
//! generators are routinely created by UI code; make them safe no-op objects.

use crate::objc::{id, objc_classes, ClassExports, NSZonePtr};

pub const CLASSES: ClassExports = objc_classes! {
(env, this, _cmd);

@implementation UIFeedbackGenerator: NSObject
+ (id)allocWithZone:(NSZonePtr)_zone {
    env.objc.alloc_object(this, Box::new(crate::objc::TrivialHostObject), &mut env.mem)
}
- (())prepare {}
@end

@implementation UISelectionFeedbackGenerator: UIFeedbackGenerator
- (())selectionChanged {}
@end
};
