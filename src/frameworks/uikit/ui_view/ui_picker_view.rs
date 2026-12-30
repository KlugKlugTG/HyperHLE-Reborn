/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UIPickerView`.
//!
//! Resources:
//! - Apple's [UIPickerView](https://developer.apple.com/documentation/uikit/uipickerview)
//!   and [UIPickerViewDelegate](https://developer.apple.com/documentation/uikit/uipickerviewdelegate)
//! - The comments in `UIPickerView.h`, for example in
//!   <https://github.com/phracker/MacOSX-SDKs/blob/master/MacOSX11.3.sdk/System/iOSSupport/System/Library/Frameworks/UIKit.framework/Versions/A/Headers/UIPickerView.h>

use crate::frameworks::core_graphics::{CGFloat, CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::ns_url_session::responds_to;
use crate::frameworks::foundation::NSInteger;
use crate::frameworks::uikit::legacy::{self, Surface};
use crate::frameworks::uikit::ui_font::UITextAlignmentCenter;
use crate::frameworks::uikit::ui_view::UIViewHostObject;
use crate::objc::{
    autorelease, id, impl_HostObject_with_superclass, msg, msg_class, msg_super, nil, objc_classes,
    release, retain, ClassExports, NSZonePtr,
};
use crate::Environment;

/// Size of a picker that the app gave no size of its own.
const DEFAULT_SIZE: CGSize = CGSize {
    width: 320.0,
    height: 216.0,
};
/// Space between the edge of the picker and its wheels.
const MARGIN: CGFloat = 10.0;
/// Space between a row's title and the sides of its wheel.
const TITLE_INSET: CGFloat = 9.0;
/// A finger that moves less than this, in points, taps instead of dragging.
const TAP_DISTANCE: CGFloat = 4.0;
const FRAME_TIME: f64 = 1.0 / 60.0;

/// One wheel.
struct Component {
    rows: NSInteger,
    selected: NSInteger,
    /// How far the wheel is turned, in points. Row 0 is in the middle at 0.
    offset: CGFloat,
    row_size: CGSize,
    /// The view that clips the rows. The picker owns it as its subview.
    view: id,
    /// The rows that currently have a view, which `view` owns.
    row_views: Vec<(NSInteger, id)>,
    /// Where the wheel is turning to on its own, if it is, and whether the
    /// delegate must be told about the row it ends at.
    target: Option<(CGFloat, bool)>,
}

/// The finger that is turning a wheel.
#[derive(Clone, Copy)]
struct Drag {
    component: usize,
    start_y: CGFloat,
    start_offset: CGFloat,
    is_tap: bool,
    last_y: CGFloat,
    last_time: f64,
    /// In points per second.
    velocity: CGFloat,
}

#[derive(Default)]
struct UIPickerViewHostObject {
    superclass: UIViewHostObject,
    /// Weak references.
    delegate: id,
    data_source: id,
    shows_selection_indicator: bool,
    /// Whether `components` matches what the data source said.
    loaded: bool,
    /// The picker's width when it loaded, which it divided among the wheels.
    loaded_width: CGFloat,
    components: Vec<Component>,
    /// Marks the middle row. The picker owns it as its subview.
    indicator: id,
    drag: Option<Drag>,
    /// `NSTimer*` that turns the wheels which have a target, or nil. Weak: the
    /// run loop owns it.
    timer: id,
}
impl_HostObject_with_superclass!(UIPickerViewHostObject);

/// The row in the middle of a wheel that is turned by `offset`.
fn row_at(offset: CGFloat, row_height: CGFloat, rows: NSInteger) -> NSInteger {
    ((offset / row_height).round() as NSInteger).clamp(0, (rows - 1).max(0))
}

/// The rows that a wheel of a certain height shows, first and last.
fn visible_rows(
    offset: CGFloat,
    row_height: CGFloat,
    rows: NSInteger,
    height: CGFloat,
) -> std::ops::RangeInclusive<NSInteger> {
    let reach = height / 2.0;
    let first = ((offset - reach) / row_height).round() as NSInteger;
    let last = ((offset + reach) / row_height).round() as NSInteger;
    first.max(0)..=last.min(rows - 1)
}

fn picker(env: &mut Environment, this: id) -> &mut UIPickerViewHostObject {
    env.objc.borrow_mut::<UIPickerViewHostObject>(this)
}

fn component(env: &mut Environment, this: id, index: NSInteger) -> Option<&mut Component> {
    let index = usize::try_from(index).ok()?;
    picker(env, this).components.get_mut(index)
}

fn stop_timer(env: &mut Environment, this: id) {
    let timer = std::mem::replace(&mut picker(env, this).timer, nil);
    if timer != nil {
        () = msg![env; timer invalidate];
    }
}

/// The object that knows how many components and rows there are. That is the
/// delegate if the app set no data source. UIKit checks for this, see the
/// `delegateRespondsToNumberOfComponentsInPickerView` flag in
/// <https://github.com/MP0w/iOS-Headers/blob/master/iOS6.1/Frameworks/UIKit/UIPickerView.h>.
fn counting_object(env: &mut Environment, this: id) -> id {
    let host = picker(env, this);
    let (data_source, delegate) = (host.data_source, host.delegate);
    if data_source != nil {
        data_source
    } else if responds_to(env, delegate, "numberOfComponentsInPickerView:") {
        delegate
    } else {
        nil
    }
}

/// Forget what the data source said. It is asked again when the answer is
/// needed: apps set the data source before they have the data.
fn unload(env: &mut Environment, this: id) {
    log!("DIAG620 unload"); // DIAG620
    picker(env, this).loaded = false;
    () = msg![env; this setNeedsLayout];
}

fn load_if_needed(env: &mut Environment, this: id) {
    let bounds: CGRect = msg![env; this bounds];
    let data_source = counting_object(env, this);
    let host = picker(env, this);
    let width = bounds.size.width;
    if data_source == nil || (host.loaded && host.loaded_width == width) {
        return;
    }
    host.loaded = true;
    host.loaded_width = width;
    let count: NSInteger = msg![env; data_source numberOfComponentsInPickerView:this];
    let count = count.max(0) as usize;

    let removed = {
        let host = picker(env, this);
        let kept = count.min(host.components.len());
        host.drag = None;
        host.components.split_off(kept)
    };
    for component in removed {
        let view = component.view;
        () = msg![env; view removeFromSuperview];
    }
    for index in 0..count {
        if index == picker(env, this).components.len() {
            let view: id = msg_class![env; UIView new];
            () = msg![env; view setClipsToBounds:true];
            () = msg![env; this addSubview:view];
            release(env, view);
            picker(env, this).components.push(Component {
                rows: 0,
                selected: 0,
                offset: 0.0,
                row_size: CGSize::default(),
                view,
                row_views: Vec::new(),
                target: None,
            });
        }
        load_component(env, this, index as NSInteger);
    }
    () = msg![env; this setNeedsLayout];
}

/// Ask for the rows of one component, and forget their views.
fn load_component(env: &mut Environment, this: id, index: NSInteger) {
    let data_source = counting_object(env, this);
    let delegate = picker(env, this).delegate;
    let rows: NSInteger = if data_source == nil {
        0
    } else {
        msg![env; data_source pickerView:this numberOfRowsInComponent:index]
    };
    let count = picker(env, this).components.len();
    let bounds: CGRect = msg![env; this bounds];
    let classic = legacy::enabled(env);

    let width: CGFloat = if responds_to(env, delegate, "pickerView:widthForComponent:") {
        msg![env; delegate pickerView:this widthForComponent:index]
    } else {
        (bounds.size.width - 2.0 * MARGIN) / count.max(1) as CGFloat
    };
    let height: CGFloat = if responds_to(env, delegate, "pickerView:rowHeightForComponent:") {
        msg![env; delegate pickerView:this rowHeightForComponent:index]
    } else if classic {
        44.0
    } else {
        32.0
    };

    let Some(component) = component(env, this, index) else {
        return;
    };
    component.rows = rows.max(0);
    component.row_size = CGSize {
        width: width.max(1.0),
        height: height.max(1.0),
    };
    component.selected = component.selected.clamp(0, (component.rows - 1).max(0));
    component.offset = component.selected as CGFloat * component.row_size.height;
    component.target = None;
    for (_, view) in std::mem::take(&mut component.row_views) {
        () = msg![env; view removeFromSuperview];
    }
}

/// Create the view of a row. The result is autoreleased, or belongs to the
/// delegate.
fn view_for_row(env: &mut Environment, this: id, row: NSInteger, index: NSInteger) -> id {
    let delegate = picker(env, this).delegate;
    if responds_to(
        env,
        delegate,
        "pickerView:viewForRow:forComponent:reusingView:",
    ) {
        return msg![env; delegate pickerView:this
                                  viewForRow:row
                                forComponent:index
                                 reusingView:nil];
    }
    let label: id = msg_class![env; UILabel new];
    autorelease(env, label);
    let clear: id = msg_class![env; UIColor clearColor];
    () = msg![env; label setBackgroundColor:clear];
    let font: id = if legacy::enabled(env) {
        msg_class![env; UIFont boldSystemFontOfSize:(20.0 as CGFloat)]
    } else {
        msg_class![env; UIFont systemFontOfSize:(21.0 as CGFloat)]
    };
    () = msg![env; label setFont:font];
    if !legacy::enabled(env) {
        () = msg![env; label setTextAlignment:UITextAlignmentCenter];
    }
    if responds_to(
        env,
        delegate,
        "pickerView:attributedTitleForRow:forComponent:",
    ) {
        let title: id = msg![env; delegate pickerView:this
                                attributedTitleForRow:row
                                         forComponent:index];
        if title != nil {
            // TODO: UILabel can't draw attributes yet.
            let title: id = msg![env; title string];
            () = msg![env; label setText:title];
            return label;
        }
    }
    if responds_to(env, delegate, "pickerView:titleForRow:forComponent:") {
        let title: id = msg![env; delegate pickerView:this
                                          titleForRow:row
                                         forComponent:index];
        () = msg![env; label setText:title];
    }
    label
}

/// Put the rows of a component where its offset says, making and removing
/// views as rows turn into and out of sight.
fn place_rows(env: &mut Environment, this: id, index: NSInteger) {
    let Some(&mut Component { view, .. }) = component(env, this, index) else {
        return;
    };
    let bounds: CGRect = msg![env; view bounds];
    let middle = bounds.size.height / 2.0;
    let Some(component_ref) = component(env, this, index) else {
        return;
    };
    let (offset, row_size) = (component_ref.offset, component_ref.row_size);
    let visible = visible_rows(
        offset,
        row_size.height,
        component_ref.rows,
        bounds.size.height,
    );
    let (kept, hidden): (Vec<_>, Vec<_>) = std::mem::take(&mut component_ref.row_views)
        .into_iter()
        .partition(|(row, _)| visible.contains(row));
    component_ref.row_views = kept;
    for (_, row_view) in hidden {
        () = msg![env; row_view removeFromSuperview];
    }

    for row in visible {
        let Some(component_ref) = component(env, this, index) else {
            return;
        };
        let existing = component_ref.row_views.iter().find(|&&(r, _)| r == row);
        let row_view = match existing {
            Some(&(_, row_view)) => row_view,
            None => {
                let row_view = view_for_row(env, this, row, index);
                if row_view == nil {
                    continue;
                }
                () = msg![env; view addSubview:row_view];
                let size: CGSize = {
                    let frame: CGRect = msg![env; row_view frame];
                    frame.size
                };
                // A view without a size of its own fills the row.
                if size.width <= 0.0 || size.height <= 0.0 {
                    let frame = CGRect {
                        origin: CGPoint { x: 0.0, y: 0.0 },
                        size: CGSize {
                            width: (row_size.width - 2.0 * TITLE_INSET).max(1.0),
                            height: row_size.height,
                        },
                    };
                    () = msg![env; row_view setFrame:frame];
                }
                // The delegate may have reloaded the picker meanwhile.
                let Some(component_ref) = component(env, this, index) else {
                    return;
                };
                component_ref.row_views.push((row, row_view));
                row_view
            }
        };
        let center = CGPoint {
            x: bounds.size.width / 2.0,
            y: middle + row as CGFloat * row_size.height - offset,
        };
        () = msg![env; row_view setCenter:center];
    }
}

/// Let a component turn to an offset by itself.
fn turn_to(env: &mut Environment, this: id, index: NSInteger, target: CGFloat, notify: bool) {
    let Some(component) = component(env, this, index) else {
        return;
    };
    component.target = Some((target, notify));
    if picker(env, this).timer == nil {
        let selector = env
            .objc
            .register_host_selector("_touchHLE_turn:".to_string(), &mut env.mem);
        let timer: id = msg_class![env;
            NSTimer scheduledTimerWithTimeInterval:FRAME_TIME
                                            target:this
                                          selector:selector
                                          userInfo:nil
                                           repeats:true];
        picker(env, this).timer = timer;
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UIPickerView: UIView

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<UIPickerViewHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithFrame:(CGRect)frame {
    let mut frame = frame;
    if frame.size.width <= 0.0 || frame.size.height <= 0.0 {
        frame.size = DEFAULT_SIZE;
    }
    msg_super![env; this initWithFrame:frame]
}

// MARK: - Delegate and data source

// Both are weak references. Retaining them would create a retain cycle with
// the view controller that owns the picker.

- (id)delegate {
    picker(env, this).delegate
}
- (())setDelegate:(id)delegate {
    picker(env, this).delegate = delegate;
    unload(env, this);
}

- (id)dataSource {
    picker(env, this).data_source
}
- (())setDataSource:(id)data_source {
    picker(env, this).data_source = data_source;
    unload(env, this);
}

// MARK: - Selection indicator

- (bool)showsSelectionIndicator {
    picker(env, this).shows_selection_indicator
}

- (())setShowsSelectionIndicator:(bool)shows {
    picker(env, this).shows_selection_indicator = shows;
    () = msg![env; this setNeedsLayout];
}

// MARK: - Components and rows

- (NSInteger)numberOfComponents {
    load_if_needed(env, this);
    picker(env, this).components.len() as NSInteger
}

- (NSInteger)numberOfRowsInComponent:(NSInteger)index {
    load_if_needed(env, this);
    component(env, this, index).map_or(0, |component| component.rows)
}

- (CGSize)rowSizeForComponent:(NSInteger)index {
    load_if_needed(env, this);
    component(env, this, index).map_or(CGSize::default(), |component| component.row_size)
}

// "returns the view provided by the delegate via
// pickerView:viewForRow:forComponent:reusingView: or nil if the row/component
// is not visible or the delegate does not implement [it]"
- (id)viewForRow:(NSInteger)row
    forComponent:(NSInteger)index {
    let delegate = picker(env, this).delegate;
    if !responds_to(env, delegate, "pickerView:viewForRow:forComponent:reusingView:") {
        return nil;
    }
    component(env, this, index)
        .and_then(|component| component.row_views.iter().find(|&&(r, _)| r == row))
        .map_or(nil, |&(_, view)| view)
}

- (())reloadAllComponents {
    log!("DIAG620 reloadAll"); // DIAG620
    picker(env, this).loaded = false;
    load_if_needed(env, this);
    () = msg![env; this setNeedsLayout];
}

- (())reloadComponent:(NSInteger)index {
    log!("DIAG620 reload"); // DIAG620
    if !picker(env, this).loaded {
        load_if_needed(env, this);
    } else {
        load_component(env, this, index);
    }
    () = msg![env; this setNeedsLayout];
}

// MARK: - Selection

// "returns selected row. -1 if nothing selected"
- (NSInteger)selectedRowInComponent:(NSInteger)index {
    load_if_needed(env, this);
    match component(env, this, index) {
        Some(component) if component.rows > 0 => component.selected,
        _ => -1,
    }
}

// This does not send `pickerView:didSelectRow:inComponent:`, which is for
// selections by the user.
- (())selectRow:(NSInteger)row
    inComponent:(NSInteger)index
       animated:(bool)animated {
    log!("DIAG620 selectRow {} animated={}", row, animated); // DIAG620
    load_if_needed(env, this);
    let Some(component) = component(env, this, index) else { return; };
    let row = row.clamp(0, (component.rows - 1).max(0));
    component.selected = row;
    let offset = row as CGFloat * component.row_size.height;
    let window: id = msg![env; this window];
    if animated && window != nil {
        turn_to(env, this, index, offset, false);
        return;
    }
    if let Some(component) = self::component(env, this, index) {
        component.target = None;
        component.offset = offset;
    }
    () = msg![env; this setNeedsLayout];
}

// MARK: - Layout

- (())layoutSubviews {
    () = msg_super![env; this layoutSubviews];
    load_if_needed(env, this);

    let bounds: CGRect = msg![env; this bounds];
    let classic = legacy::enabled(env);
    if classic {
        legacy::paint(env, this, Surface::PickerFrame);
    }
    let sizes: Vec<(id, CGSize)> = picker(env, this)
        .components
        .iter()
        .map(|component| (component.view, component.row_size))
        .collect();
    let margin = if classic { MARGIN } else { 0.0 };
    let total_width: CGFloat = sizes.iter().map(|(_, size)| size.width).sum();
    let mut x = (bounds.size.width - total_width) / 2.0;
    for (index, &(view, size)) in sizes.iter().enumerate() {
        let frame = CGRect {
            origin: CGPoint { x, y: margin },
            size: CGSize {
                width: size.width,
                height: (bounds.size.height - 2.0 * margin).max(0.0),
            },
        };
        () = msg![env; view setFrame:frame];
        if classic {
            legacy::paint(env, view, Surface::PickerWheel);
        }
        place_rows(env, this, index as NSInteger);
        x += size.width;
    }

    // iOS 7 always marks the selected row.
    // https://developer.apple.com/documentation/uikit/uipickerview/showsselectionindicator
    let shows = !sizes.is_empty()
        && (!classic || picker(env, this).shows_selection_indicator);
    let mut indicator = picker(env, this).indicator;
    if indicator == nil && shows {
        indicator = msg_class![env; UIView new];
        () = msg![env; this addSubview:indicator];
        release(env, indicator);
        picker(env, this).indicator = indicator;
    }
    if indicator != nil {
        () = msg![env; indicator setHidden:(!shows)];
        () = msg![env; this bringSubviewToFront:indicator];
        let height = sizes.iter().map(|(_, size)| size.height).fold(0.0, CGFloat::max);
        let frame = CGRect {
            origin: CGPoint { x: margin, y: (bounds.size.height - height) / 2.0 },
            size: CGSize { width: bounds.size.width - 2.0 * margin, height },
        };
        () = msg![env; indicator setFrame:frame];
        legacy::paint(env, indicator, Surface::PickerSelection { classic });
    }
}

// MARK: - Touches

// The wheels are turned by the picker, not by the views in their rows.
- (id)hitTest:(CGPoint)point withEvent:(id)event {
    let inside: bool = msg![env; this pointInside:point withEvent:event];
    if inside { this } else { nil }
}

- (())touchesBegan:(id)touches withEvent:(id)_event {
    let touch: id = msg![env; touches anyObject];
    let point: CGPoint = msg![env; touch locationInView:this];
    let time: f64 = msg![env; touch timestamp];
    let views: Vec<id> =
        picker(env, this).components.iter().map(|component| component.view).collect();
    for (index, view) in views.into_iter().enumerate() {
        let frame: CGRect = msg![env; view frame];
        if point.x < frame.origin.x || point.x >= frame.origin.x + frame.size.width {
            continue;
        }
        let host = picker(env, this);
        let component = &mut host.components[index];
        // A finger on a turning wheel holds it.
        let was_turning = component.target.take().is_some();
        host.drag = Some(Drag {
            component: index,
            start_y: point.y,
            start_offset: component.offset,
            is_tap: !was_turning,
            last_y: point.y,
            last_time: time,
            velocity: 0.0,
        });
        return;
    }
}

- (())touchesMoved:(id)touches withEvent:(id)_event {
    let Some(mut drag) = picker(env, this).drag else { return; };
    let touch: id = msg![env; touches anyObject];
    let point: CGPoint = msg![env; touch locationInView:this];
    let time: f64 = msg![env; touch timestamp];
    if (point.y - drag.start_y).abs() >= TAP_DISTANCE {
        drag.is_tap = false;
    }
    if time > drag.last_time {
        drag.velocity = (drag.last_y - point.y) / (time - drag.last_time) as CGFloat;
        drag.last_time = time;
    }
    drag.last_y = point.y;

    let host = picker(env, this);
    host.drag = Some(drag);
    if drag.is_tap { return; }
    let Some(component) = host.components.get_mut(drag.component) else { return; };
    let height = component.row_size.height;
    let last = (component.rows - 1).max(0) as CGFloat * height;
    // The wheel gives way a little beyond its ends.
    component.offset =
        (drag.start_offset + drag.start_y - point.y).clamp(-height, last + height);
    place_rows(env, this, drag.component as NSInteger);
}

- (())touchesEnded:(id)touches withEvent:(id)_event {
    let Some(drag) = picker(env, this).drag.take() else { return; };
    let touch: id = msg![env; touches anyObject];
    let time: f64 = msg![env; touch timestamp];
    let bounds: CGRect = msg![env; this bounds];
    let Some(component) = component(env, this, drag.component as NSInteger) else { return; };
    if component.rows == 0 { return; }
    let end = if drag.is_tap {
        // Touching a row turns it to the middle.
        component.offset + drag.start_y - bounds.size.height / 2.0
    } else if time - drag.last_time < 0.1 {
        // The wheel keeps turning after a flick.
        component.offset + drag.velocity * 0.25
    } else {
        component.offset
    };
    let height = component.row_size.height;
    let target = row_at(end, height, component.rows) as CGFloat * height;
    log!("DIAG620 ended {} {} {} {} {}", component.offset, end, target, component.rows, drag.start_y); // DIAG620
    turn_to(env, this, drag.component as NSInteger, target, true);
}

- (())touchesCancelled:(id)_touches withEvent:(id)_event {
    let Some(drag) = picker(env, this).drag.take() else { return; };
    let Some(component) = component(env, this, drag.component as NSInteger) else { return; };
    let target = component.selected as CGFloat * component.row_size.height;
    turn_to(env, this, drag.component as NSInteger, target, false);
}

- (())_touchHLE_turn:(id)_timer { // NSTimer *
    // A picker that left the screen has nobody to turn for, and its delegate
    // may be gone.
    let window: id = msg![env; this window];
    let mut selections = Vec::new();
    let mut turning = false;
    for index in 0..picker(env, this).components.len() {
        let component = &mut picker(env, this).components[index];
        let Some((target, notify)) = component.target else { continue; };
        component.offset += (target - component.offset) * 0.3;
        if window == nil || (target - component.offset).abs() < 0.5 {
            component.offset = target;
            component.target = None;
            component.selected = row_at(target, component.row_size.height, component.rows);
            if notify && window != nil {
                selections.push((index as NSInteger, component.selected));
            }
        } else {
            turning = true;
        }
        place_rows(env, this, index as NSInteger);
    }
    retain(env, this);
    if !turning {
        stop_timer(env, this);
    }
    for (index, row) in selections {
        log!("DIAG620 didSelect {}", row); // DIAG620
        let delegate = picker(env, this).delegate;
        if responds_to(env, delegate, "pickerView:didSelectRow:inComponent:") {
            () = msg![env; delegate pickerView:this didSelectRow:row inComponent:index];
        }
    }
    release(env, this);
}

@end

};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_row_in_the_middle_is_the_nearest_one() {
        assert_eq!(row_at(0.0, 44.0, 5), 0);
        assert_eq!(row_at(21.0, 44.0, 5), 0);
        assert_eq!(row_at(23.0, 44.0, 5), 1);
        // The wheel can be pulled past its ends, but no row is there.
        assert_eq!(row_at(-40.0, 44.0, 5), 0);
        assert_eq!(row_at(900.0, 44.0, 5), 4);
        assert_eq!(row_at(0.0, 44.0, 0), 0);
    }

    #[test]
    fn only_rows_in_sight_get_a_view() {
        assert_eq!(visible_rows(0.0, 44.0, 100, 196.0), 0..=2);
        assert_eq!(visible_rows(44.0 * 50.0, 44.0, 100, 196.0), 48..=52);
        assert_eq!(visible_rows(44.0 * 99.0, 44.0, 100, 196.0), 97..=99);
        assert!(visible_rows(0.0, 44.0, 0, 196.0).is_empty());
    }

    /// "returns selected row. -1 if nothing selected", says `UIPickerView.h`.
    #[test]
    fn a_picker_without_data_has_no_selection() {
        let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
        let options = crate::options::Options {
            headless: true,
            popup_errors: false,
            ..Default::default()
        };
        let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
        let env = &mut Environment::new_without_app(options, icon).unwrap();
        let pool: id = msg_class![env; NSAutoreleasePool new];
        let picker: id = msg_class![env; UIPickerView new];

        let frame: CGRect = msg![env; picker frame];
        assert_eq!(frame.size, DEFAULT_SIZE);
        let count: NSInteger = msg![env; picker numberOfComponents];
        assert_eq!(count, 0);
        () = msg![env; picker selectRow:(3 as NSInteger)
                            inComponent:(0 as NSInteger)
                               animated:false];
        let selected: NSInteger = msg![env; picker selectedRowInComponent:(0 as NSInteger)];
        assert_eq!(selected, -1);

        release(env, picker);
        release(env, pool);
    }
}
