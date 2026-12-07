/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Minimal MetricKit compatibility. HyperHLE does not collect device metrics,
//! but the manager's singleton and subscription methods are safe no-ops.

use crate::dyld::HostDylib;
use crate::objc::{id, msg, msg_class, objc_classes, ClassExports, NSZonePtr};

pub const CLASSES: ClassExports = objc_classes! {
(env, this, _cmd);

@implementation MXMetricManager: NSObject
+ (id)allocWithZone:(NSZonePtr)_zone {
    env.objc.alloc_object(this, Box::new(crate::objc::TrivialHostObject), &mut env.mem)
}
+ (id)sharedManager {
    let manager: id = msg_class![env; MXMetricManager alloc];
    msg![env; manager init]
}
- (())addSubscriber:(id)_subscriber {}
- (())removeSubscriber:(id)_subscriber {}
@end
};

pub const DYLIB: HostDylib = HostDylib {
    path: "/System/Library/Frameworks/MetricKit.framework/MetricKit",
    aliases: &[],
    class_exports: &[CLASSES],
    constant_exports: &[],
    function_exports: &[],
};
