/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UISplitViewController`.

use crate::objc::{
    id, impl_HostObject_with_superclass, msg_super, nil, objc_classes, release, retain, ClassExports,
    NSZonePtr,
};

// Структура для хранения состояния нашего контроллера
#[derive(Default)]
struct UISplitViewControllerHostObject {
    superclass: super::ui_view_controller::UIViewControllerHostObject,
    view_controllers: id,
    delegate: id,
}
impl_HostObject_with_superclass!(UISplitViewControllerHostObject);

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

// Наследуемся от UIViewController
@implementation UISplitViewController: UIViewController

// Переопределяем аллокацию, чтобы привязать наш HostObject с состоянием
+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<UISplitViewControllerHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

// MARK: - Properties

- (id)viewControllers {
    env.objc.borrow::<UISplitViewControllerHostObject>(this).view_controllers
}

- (())setViewControllers:(id)view_controllers {
    retain(env, view_controllers);
    let host_object = env.objc.borrow_mut::<UISplitViewControllerHostObject>(this);
    let old = std::mem::replace(&mut host_object.view_controllers, view_controllers);
    release(env, old);
}

- (())dealloc {
    let view_controllers =
        env.objc.borrow::<UISplitViewControllerHostObject>(this).view_controllers;
    release(env, view_controllers);
    msg_super![env; this dealloc]
}

- (id)delegate {
    env.objc.borrow::<UISplitViewControllerHostObject>(this).delegate
}

- (())setDelegate:(id)delegate {
    env.objc.borrow_mut::<UISplitViewControllerHostObject>(this).delegate = delegate;
}

@end

};
