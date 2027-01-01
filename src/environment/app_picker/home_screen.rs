/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Moving apps around on the home screen, and folders.
//!
//! This works as on iOS 4 to iOS 6: hold an icon until all of them jiggle, and
//! drag it to another place, to the edge of the screen for another page, or
//! onto another app for a folder. See [arrangement] for what is saved.

use super::arrangement::{app_key, Arrangement, Item, FOLDER_CAPACITY};
use super::*;

/// What an icon on the home screen stands for. Apps are indices into the list
/// of apps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum GridItem {
    App(usize),
    Folder { name: String, apps: Vec<usize> },
}

/// How far a finger has to move before it drags an icon.
const DRAG_START_DISTANCE: CGFloat = 8.0;
/// How long an icon has to stay in a place before the others make way.
const MAKE_WAY_DELAY: Duration = Duration::from_millis(200);
/// How long an icon has to be held onto another one for a folder.
const FOLDER_DELAY: Duration = Duration::from_millis(400);
/// How long an icon has to be held at the edge for another page.
const PAGE_DELAY: Duration = Duration::from_millis(600);
const PAGE_EDGE_WIDTH: CGFloat = 14.0;
/// How much bigger the icon under the finger is.
const DRAGGED_ICON_SCALE: CGFloat = 1.2;

/// Where a dragged icon would go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// Between the other icons, at this index.
    Place(usize),
    /// Into the folder at this index, or a new one with the app there.
    Folder(usize),
    PreviousPage,
    NextPage,
    /// Out of the open folder.
    Outside,
}

/// An icon that a finger drags around.
pub(super) struct Drag {
    /// Its index on the home screen, or in the open folder.
    index: usize,
    /// `UIImageView*` below the finger.
    view: id,
    /// From the finger to the middle of the icon.
    offset: CGPoint,
    target: Option<(Target, Instant)>,
    /// The view of the folder that the icon came from. It must stay until the
    /// finger is lifted, since it is the one to get the touch events.
    folder_view: id,
}

/// Which icon in a grid of `centers` a point belongs to, and whether it is
/// right on top of it rather than between it and its neighbours.
fn cell_at(centers: &[CGPoint], icon_size: CGFloat, at: CGPoint) -> Option<(usize, bool)> {
    let distance = |center: &CGPoint| (center.x - at.x).hypot(center.y - at.y);
    let (cell, center) = centers
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))?;
    let (dx, dy) = ((center.x - at.x).abs(), (center.y - at.y).abs());
    if dx > icon_size || dy > icon_size {
        return None;
    }
    Some((cell, dx < icon_size * 0.3 && dy < icon_size * 0.3))
}

fn centers(env: &mut Environment, cells: &[(id, id)]) -> Vec<CGPoint> {
    // Unlike the frame, the center doesn't change while the icon jiggles.
    cells
        .iter()
        .map(|&(icon, _)| msg![env; icon center])
        .collect()
}

/// `UITextField*` for the name of a folder
pub(super) const NAME_FIELD_TAG: NSInteger = -7320;

/// `UIImage*` for an app
pub(super) fn app_image(
    env: &mut Environment,
    app: &mut AppInfo,
    placeholder: &mut Option<id>,
) -> id {
    if let Some(icon) = app.icon.take() {
        let image = cg_image::from_image(env, icon);
        let image: id = msg_class![env; UIImage imageWithCGImage:image];
        // An icon that moves into a folder no longer has a button that owns it.
        app.icon_ui_image = Some(retain(env, image));
    }
    app.icon_ui_image.unwrap_or_else(|| {
        *placeholder.get_or_insert_with(|| {
            let image = make_icon_from_text(env, "?", 40.0, 0.0, (0.5, 0.5, 0.5, 1.0));
            retain(env, image)
        })
    })
}

/// The icon of a folder, with small versions of the first nine apps in it.
fn make_folder_image(env: &mut Environment, images: &[id]) -> id {
    make_icon_with_sheen(env, (0.22, 0.24, 0.28, 1.0), false, |env, _context| {
        let scale = env.options.ui_scale.get() as CGFloat;
        const SIZE: CGFloat = 17.0;
        const STEP: CGFloat = 20.0;
        let margin = (ICON_SIZE.width - STEP * 2.0 - SIZE) / 2.0;
        for (i, &image) in images.iter().take(9).enumerate() {
            let (x, y) = ((i % 3) as CGFloat, (i / 3) as CGFloat);
            let frame = rect(
                (margin + x * STEP) * scale,
                (margin + y * STEP) * scale,
                SIZE * scale,
                SIZE * scale,
            );
            () = msg![env; image drawInRect:frame];
        }
    })
}

/// Reset what a run loop iteration has noted about touches.
pub(super) fn forget_touches(env: &mut Environment, delegate: id) {
    let host = env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate);
    host.icon_tapped = nil;
    host.icon_touch_down = nil;
    host.icon_touch_cancelled = false;
    host.swipe_left = false;
    host.swipe_right = false;
}

impl Drag {
    /// Begin to drag `icon` if the finger has moved far enough.
    pub(super) fn start(
        env: &mut Environment,
        main_view: id,
        icon: id,
        index: usize,
        (from, to): (CGPoint, CGPoint),
    ) -> Option<Drag> {
        if (to.x - from.x).hypot(to.y - from.y) < DRAG_START_DISTANCE {
            return None;
        }
        let parent: id = msg![env; icon superview];
        let center: CGPoint = msg![env; icon center];
        let center: CGPoint = msg![env; parent convertPoint:center toView:main_view];
        let bounds: CGRect = msg![env; icon bounds];
        let size = bounds.size.width * DRAGGED_ICON_SCALE;
        let image: id = msg![env; icon currentImage];
        let view: id = msg_class![env; UIImageView alloc];
        let view: id = msg![env; view initWithImage:image];
        () = msg![env; view setFrame:(rect(0.0, 0.0, size, size))];
        () = msg![env; view setAlpha:(0.85 as CGFloat)];
        () = msg![env; view setCenter:center];
        () = msg![env; main_view addSubview:view];
        Some(Drag {
            index,
            view,
            offset: CGPoint {
                x: center.x - from.x,
                y: center.y - from.y,
            },
            target: None,
            folder_view: nil,
        })
    }

    /// Follow the finger. Returns the middle of the icon.
    fn follow(&self, env: &mut Environment, finger: CGPoint) -> CGPoint {
        let center = CGPoint {
            x: finger.x + self.offset.x,
            y: finger.y + self.offset.y,
        };
        () = msg![env; (self.view) setCenter:center];
        center
    }

    /// Returns the target once the icon has been there for long enough.
    fn settle(&mut self, target: Option<Target>) -> Option<Target> {
        let since = match self.target {
            Some((old, since)) if Some(old) == target => since,
            _ => Instant::now(),
        };
        self.target = target.map(|target| (target, since));
        let delay = match target? {
            Target::Place(_) => MAKE_WAY_DELAY,
            Target::Folder(_) | Target::Outside => FOLDER_DELAY,
            Target::PreviousPage | Target::NextPage => PAGE_DELAY,
        };
        if since.elapsed() < delay {
            return None;
        }
        target
    }

    fn finish(self, env: &mut Environment) {
        () = msg![env; (self.view) removeFromSuperview];
        if self.folder_view != nil {
            () = msg![env; (self.folder_view) removeFromSuperview];
        }
    }
}

impl IconGridStuff {
    /// Work out what is where, from the saved arrangement and the apps that
    /// there are. Returns the number of pages.
    pub(super) fn arrange(&mut self, apps: &[AppInfo], apps_dir: &Path) -> usize {
        let keys: Vec<_> = apps
            .iter()
            .map(|app| app_key(apps_dir, &app.path))
            .collect();
        self.arrangement.update(&keys);
        let index = |key: &String| keys.iter().position(|other| other == key).unwrap();
        self.items = self
            .arrangement
            .items
            .iter()
            .map(|item| match item {
                Item::App(key) => GridItem::App(index(key)),
                Item::Folder { name, apps } => GridItem::Folder {
                    name: name.clone(),
                    apps: apps.iter().map(index).collect(),
                },
            })
            .collect();
        self.pages = compute_pages(self.containers[0].cells.len(), self.items.len());
        self.pages.len()
    }

    /// The app that an icon stands for, unless it is a folder.
    pub(super) fn app_for_icon(&self, icon: id) -> Option<usize> {
        match self.items.get(*self.icon_map.get(&icon)?)? {
            &GridItem::App(app) => Some(app),
            GridItem::Folder { .. } => None,
        }
    }

    /// The index of the folder that an icon stands for.
    pub(super) fn folder_for_icon(&self, icon: id) -> Option<usize> {
        let index = *self.icon_map.get(&icon)?;
        matches!(self.items.get(index)?, GridItem::Folder { .. }).then_some(index)
    }

    /// The image and the name of an item
    pub(super) fn item_content(
        &mut self,
        env: &mut Environment,
        apps: &mut [AppInfo],
        index: usize,
        label: id,
    ) -> (id, id) {
        match self.items[index].clone() {
            GridItem::App(app) => {
                let app = &mut apps[app];
                let image = app_image(env, app, &mut self.placeholder_icon);
                (image, app_label_text(env, app, label))
            }
            GridItem::Folder { name, apps: inside } => {
                let images: Vec<id> = inside
                    .iter()
                    .take(9)
                    .map(|&app| app_image(env, &mut apps[app], &mut self.placeholder_icon))
                    .collect();
                let key: Vec<PathBuf> = inside.iter().map(|&app| apps[app].path.clone()).collect();
                let image = match self.folder_images.get(&key) {
                    Some(&image) => image,
                    None => {
                        let image = make_folder_image(env, &images);
                        let image = retain(env, image);
                        self.folder_images.insert(key, image);
                        image
                    }
                };
                (image, label_text(env, &name, label))
            }
        }
    }

    /// Show the current page again after a change.
    fn refresh(
        &mut self,
        env: &mut Environment,
        apps: &mut [AppInfo],
        apps_dir: &Path,
        page: &mut usize,
    ) {
        let page_count = self.arrange(apps, apps_dir);
        *page = (*page).min(page_count - 1);
        update_icon_grid(env, self, apps, *page, self.visible);
        self.jiggle_frame = u64::MAX;
    }

    fn target_at(
        &self,
        env: &mut Environment,
        drag: &Drag,
        page: usize,
        finger: CGPoint,
        center: CGPoint,
    ) -> Option<Target> {
        if finger.x < PAGE_EDGE_WIDTH {
            return (page > 0).then_some(Target::PreviousPage);
        }
        if finger.x > self.screen_width - PAGE_EDGE_WIDTH {
            return (page + 1 < self.pages.len()).then_some(Target::NextPage);
        }
        let cells = &self.containers[self.visible].cells;
        let centers = centers(env, cells);
        let bounds: CGRect = msg![env; (cells[0].0) bounds];
        let (cell, on_top) = cell_at(&centers, bounds.size.width, center)?;
        let range = &self.pages[page];
        let index = range.start + cell;
        if index == drag.index {
            return None;
        }
        if index >= range.end {
            // An empty place: go behind the last icon of the page.
            let last = range.end - 1;
            return (drag.index != last).then_some(Target::Place(last));
        }
        if on_top && self.arrangement.can_put_together(drag.index, index) {
            Some(Target::Folder(index))
        } else {
            Some(Target::Place(index))
        }
    }

    /// Continue to drag an icon of the home screen.
    pub(super) fn drag_to(
        &mut self,
        env: &mut Environment,
        context: &FolderContext,
        apps: &mut [AppInfo],
        page: &mut usize,
        drag: &mut Drag,
        finger: CGPoint,
    ) {
        if self.dragged != Some(drag.index) {
            self.dragged = Some(drag.index);
            self.refresh(env, apps, context.apps_dir, page);
        }
        let center = drag.follow(env, finger);
        let target = self.target_at(env, drag, *page, finger, center);
        self.folder_target = None;
        let Some(target) = drag.settle(target) else {
            return;
        };
        let (index, new_page) = match target {
            Target::Folder(index) => {
                // Wait for the finger to be lifted.
                self.folder_target = Some(index);
                return;
            }
            Target::Place(index) => (index, *page),
            Target::PreviousPage => (self.pages[*page].start - 1, *page - 1),
            Target::NextPage => (self.pages[*page + 1].start, *page + 1),
            Target::Outside => return,
        };
        self.arrangement.move_item(drag.index, index);
        drag.index = index;
        drag.target = None;
        self.dragged = Some(index);
        self.arrange(apps, context.apps_dir);
        if new_page != *page {
            let direction = if new_page > *page { 1.0 } else { -1.0 };
            *page = new_page;
            let (run_loop, delegate) = (context.run_loop, context.delegate);
            slide_to_page(env, run_loop, delegate, self, apps, new_page, direction);
        }
        self.refresh(env, apps, context.apps_dir, page);
    }

    /// The finger that dragged an icon was lifted.
    pub(super) fn drop_icon(
        &mut self,
        env: &mut Environment,
        context: &FolderContext,
        apps: &mut [AppInfo],
        page: &mut usize,
        drag: Drag,
    ) {
        if let Some(target) = self.folder_target.take() {
            let name = self.language.text(Text::Folder);
            self.arrangement.put_together(drag.index, target, name);
        } else if let Some((Target::Place(index), _)) = drag.target {
            self.arrangement.move_item(drag.index, index);
        }
        self.dragged = None;
        drag.finish(env);
        self.refresh(env, apps, context.apps_dir, page);
        self.arrangement.save();
    }
}

/// How the user left an open folder
pub(super) enum FolderResult {
    Closed,
    /// Start an app. The frame of its icon and its image are for the
    /// animation.
    Launch(usize, CGRect, id),
    /// Tapped on the badge of an app
    Delete(usize),
    /// Tapped on an app while the icons jiggle
    Menu(usize),
    /// Dragged an app out of it.
    Drag(Drag),
}

/// The parts of the picker that an open folder needs
pub(super) struct FolderContext<'a> {
    pub(super) run_loop: id,
    pub(super) delegate: id,
    pub(super) main_view: id,
    pub(super) screen_size: CGSize,
    pub(super) apps_dir: &'a Path,
}

const FOLDER_TITLE_HEIGHT: CGFloat = 30.0;
const FOLDER_MARGIN: CGFloat = 10.0;

struct FolderView {
    /// All of the below are in this one.
    root: id,
    /// `UITextField*`
    title: id,
    cells: Vec<(id, id)>,
    badges: Vec<id>,
}

fn make_folder_view(
    env: &mut Environment,
    context: &FolderContext,
    name: &str,
    app_count: usize,
) -> FolderView {
    let size = context.screen_size;
    let layout = app_picker_layout(size.width, size.height);
    let row_height = layout.icon_size
        + APP_PICKER_LABEL_TOP_GAP
        + layout.label_size.height
        + layout.icon_gap_y.max(4.0);
    let rows = app_count.div_ceil(APP_PICKER_ICON_COLS);

    let screen = rect(0.0, 0.0, size.width, size.height);
    let clear: id = msg_class![env; UIColor clearColor];
    let root = new_view(env, screen, clear);
    () = msg![env; (context.main_view) addSubview:root];

    // Tapping next to the folder closes it.
    let dimmer: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
    () = msg![env; dimmer setFrame:screen];
    let color = ui_color(env, 0.0, 0.0, 0.0, 0.45);
    () = msg![env; dimmer setBackgroundColor:color];
    let selector = env
        .objc
        .lookup_selector_or_register("folderClose", &mut env.mem);
    () = msg![env; dimmer addTarget:(context.delegate)
                             action:selector
                   forControlEvents:UIControlEventTouchUpInside];
    () = msg![env; root addSubview:dimmer];

    let height = FOLDER_MARGIN * 3.0 + FOLDER_TITLE_HEIGHT + row_height * rows as CGFloat;
    let top = ((app_picker_grid_bottom(size.height) - height) / 2.0).max(0.0);
    let color = ui_color(env, 0.16, 0.17, 0.2, 0.96);
    let panel = new_view(env, rect(0.0, top.round(), size.width, height), color);
    let layer: id = msg![env; panel layer];
    let border = ui_color(env, 0.7, 0.72, 0.76, 0.8);
    let border: id = msg![env; border CGColor];
    () = msg![env; layer setBorderColor:border];
    () = msg![env; layer setBorderWidth:(1.0 as CGFloat)];
    () = msg![env; root addSubview:panel];

    let title: id = msg_class![env; UITextField alloc];
    let title: id = msg![env; title initWithFrame:(rect(
        layout.grid_origin.x,
        FOLDER_MARGIN,
        size.width - layout.grid_origin.x * 2.0,
        FOLDER_TITLE_HEIGHT,
    ))];
    let font: id = msg_class![env; UIFont boldSystemFontOfSize:(18.0 as CGFloat)];
    () = msg![env; title setFont:font];
    let text = ns_string::from_rust_string(env, name.to_string());
    () = msg![env; title setText:text];
    release(env, text);
    () = msg![env; title setReturnKeyType:(9 as NSInteger)]; // UIReturnKeyDone
    () = msg![env; title setTag:NAME_FIELD_TAG];
    () = msg![env; title setDelegate:(context.delegate)];
    let layer: id = msg![env; title layer];
    () = msg![env; layer setCornerRadius:(6.0 as CGFloat)];
    () = msg![env; panel addSubview:title];

    let (mut cells, mut badges) = (Vec::new(), Vec::new());
    for cell in 0..rows * APP_PICKER_ICON_COLS {
        let (column, row) = (cell % APP_PICKER_ICON_COLS, cell / APP_PICKER_ICON_COLS);
        let origin = CGPoint {
            x: layout.grid_origin.x + column as CGFloat * (layout.icon_size + layout.icon_gap_x),
            y: FOLDER_MARGIN * 2.0 + FOLDER_TITLE_HEIGHT + row as CGFloat * row_height,
        };
        let (icon, label, badge) = make_icon_cell(env, context.delegate, panel, &layout, origin);
        cells.push((icon, label));
        badges.push(badge);
    }
    FolderView {
        root,
        title,
        cells,
        badges,
    }
}

impl FolderView {
    /// Show what is in the folder, except for the `dragged` icon.
    fn update(
        &self,
        env: &mut Environment,
        grid: &mut IconGridStuff,
        apps: &mut [AppInfo],
        inside: &[usize],
        dragged: Option<usize>,
    ) {
        let editing = grid.editing_since.is_some();
        for (cell, &(icon, label)) in self.cells.iter().enumerate() {
            let badge = self.badges[cell];
            let app = inside.get(cell);
            let (image, text) = match app {
                Some(&app) => {
                    let app = &mut apps[app];
                    let image = app_image(env, app, &mut grid.placeholder_icon);
                    (image, app_label_text(env, app, label))
                }
                None => (nil, ns_string::get_static_str(env, "")),
            };
            () = msg![env; icon setImage:image forState:UIControlStateNormal];
            () = msg![env; label setText:text];
            let alpha: CGFloat = if dragged == Some(cell) { 0.0 } else { 1.0 };
            () = msg![env; icon setAlpha:alpha];
            () = msg![env; label setAlpha:alpha];
            if let Some(&app) = app {
                () = msg![env; badge setTag:(app as NSInteger)];
                set_delete_badge_label(env, badge, grid.language, &apps[app].display_name);
            }
            let show_badge = editing && app.is_some() && dragged != Some(cell);
            () = msg![env; badge setHidden:(!show_badge)];
        }

        // The name can be changed while the icons jiggle.
        () = msg![env; (self.title) setUserInteractionEnabled:editing];
        let (text, background): (id, id) = if editing {
            (
                msg_class![env; UIColor blackColor],
                msg_class![env; UIColor whiteColor],
            )
        } else {
            (
                msg_class![env; UIColor whiteColor],
                msg_class![env; UIColor clearColor],
            )
        };
        () = msg![env; (self.title) setTextColor:text];
        () = msg![env; (self.title) setBackgroundColor:background];
    }
}

/// Open the folder at `folder` until the user leaves it.
pub(super) fn run_folder(
    env: &mut Environment,
    context: &FolderContext,
    grid: &mut IconGridStuff,
    apps: &mut [AppInfo],
    folder: usize,
    page: &mut usize,
) -> FolderResult {
    let inside = |grid: &IconGridStuff| match grid.items.get(folder) {
        Some(GridItem::Folder { apps, .. }) => apps.clone(),
        _ => Vec::new(),
    };
    let GridItem::Folder { name, .. } = grid.items[folder].clone() else {
        return FolderResult::Closed;
    };
    let app_count = inside(grid).len();
    let view = make_folder_view(env, context, &name, app_count);
    view.update(env, grid, apps, &inside(grid), None);
    forget_touches(env, context.delegate);

    let mut changed = false;
    let mut press: Option<(id, Instant)> = None;
    let mut long_pressed_icon = nil;
    let mut touch: Option<(id, CGPoint)> = None;
    let mut drag: Option<Drag> = None;
    let result = loop {
        run_run_loop_single_iteration(env, context.run_loop);
        let count = inside(grid).len();
        let icon_cell = |icon: id| {
            let cell = view.cells.iter().position(|cell| cell.0 == icon)?;
            (cell < count).then_some(cell)
        };

        let host = env
            .objc
            .borrow_mut::<AppPickerDelegateHostObject>(context.delegate);
        host.swipe_left = false;
        host.swipe_right = false;
        let close = std::mem::take(&mut host.folder_close);
        let end_naming = std::mem::take(&mut host.folder_named);
        let remove = host.remove_icon.take();
        let icon_down = std::mem::take(&mut host.icon_touch_down);
        let cancelled = std::mem::take(&mut host.icon_touch_cancelled);
        let mut tapped = std::mem::take(&mut host.icon_tapped);
        let released = std::mem::take(&mut host.icon_released);
        let finger = host.icon_touch_point;
        if end_naming {
            let _: bool = msg![env; (view.title) resignFirstResponder];
        }

        if icon_down != nil {
            press = Some((icon_down, Instant::now()));
            touch = Some((icon_down, finger));
            long_pressed_icon = nil;
        }
        if cancelled {
            press = None;
        }
        if let Some((icon, since)) = press {
            let is_app = icon_cell(icon).is_some();
            if is_app && since.elapsed() >= APP_LONG_PRESS_DURATION {
                press = None;
                long_pressed_icon = icon;
                grid.set_editing(env, true);
                view.update(env, grid, apps, &inside(grid), None);
            }
        }

        if let (None, true, Some((icon, from))) = (&drag, grid.editing_since.is_some(), touch) {
            if let Some(cell) = icon_cell(icon) {
                drag = Drag::start(env, context.main_view, icon, cell, (from, finger));
                if drag.is_some() {
                    view.update(env, grid, apps, &inside(grid), Some(cell));
                }
            }
        }
        if let Some(dragged) = drag.as_mut() {
            let center = dragged.follow(env, finger);
            let panel: id = msg![env; (view.title) superview];
            let in_panel: CGPoint = msg![env; (context.main_view) convertPoint:center toView:panel];
            let bounds: CGRect = msg![env; panel bounds];
            let target = if in_panel.y < 0.0 || in_panel.y > bounds.size.height {
                Some(Target::Outside)
            } else {
                let centers = centers(env, &view.cells);
                let icon: CGRect = msg![env; (view.cells[0].0) bounds];
                cell_at(&centers, icon.size.width, in_panel)
                    .map(|(cell, _)| cell.min(count - 1))
                    .filter(|&cell| cell != dragged.index)
                    .map(Target::Place)
            };
            let settled = dragged.settle(target);
            // Also when the finger is lifted before the others make way
            let settled = if released { target } else { settled };
            match settled {
                Some(Target::Place(cell)) => {
                    let from = dragged.index;
                    grid.arrangement.move_in_folder(folder, from, cell);
                    dragged.index = cell;
                    dragged.target = None;
                    grid.arrange(apps, context.apps_dir);
                    changed = true;
                    view.update(env, grid, apps, &inside(grid), Some(cell));
                }
                Some(Target::Outside) => {
                    let to = grid.pages[*page].end;
                    let index = grid.arrangement.take_out(folder, dragged.index, to);
                    let mut dragged = drag.take().unwrap();
                    dragged.index = index.unwrap();
                    dragged.target = None;
                    dragged.folder_view = view.root;
                    () = msg![env; (view.root) setHidden:true];
                    grid.dragged = Some(dragged.index);
                    changed = true;
                    if released {
                        // The main loop has to see this as well.
                        let host = env
                            .objc
                            .borrow_mut::<AppPickerDelegateHostObject>(context.delegate);
                        host.icon_released = true;
                    }
                    break FolderResult::Drag(dragged);
                }
                _ => (),
            }
        }
        if released {
            touch = None;
            if let Some(drag) = drag.take() {
                drag.finish(env);
                view.update(env, grid, apps, &inside(grid), None);
                tapped = nil;
            }
        }

        if grid.editing_since.is_some() {
            grid.animate_icons(env, &view.cells);
        }
        if let Some(app) = remove {
            break FolderResult::Delete(app);
        }
        if tapped != nil {
            press = None;
            if std::mem::replace(&mut long_pressed_icon, nil) != tapped {
                if let Some(cell) = icon_cell(tapped) {
                    let app = inside(grid)[cell];
                    if grid.editing_since.is_some() {
                        break FolderResult::Menu(app);
                    }
                    let frame: CGRect = msg![env; tapped frame];
                    let panel: id = msg![env; tapped superview];
                    let main_view = context.main_view;
                    let frame: CGRect = msg![env; panel convertRect:frame toView:main_view];
                    let image: id = msg![env; tapped currentImage];
                    break FolderResult::Launch(app, frame, image);
                }
            }
        }
        if close && drag.is_none() {
            break FolderResult::Closed;
        }
    };

    let _: bool = msg![env; (view.title) resignFirstResponder];
    let new_name: id = msg![env; (view.title) text];
    if new_name != nil {
        let new_name = ns_string::to_rust_string(env, new_name).into_owned();
        // The folder is gone if its last app was dragged out of it.
        let still_there = matches!(
            grid.arrangement.items.get(folder),
            Some(Item::Folder { name: old_name, .. }) if *old_name == name
        );
        if still_there && new_name != name {
            grid.arrangement.rename(folder, &new_name);
            changed = true;
        }
    }
    if !matches!(result, FolderResult::Drag(_)) {
        () = msg![env; (view.root) removeFromSuperview];
        forget_touches(env, context.delegate);
    }
    if changed {
        grid.arrangement.save();
    }
    grid.refresh(env, apps, context.apps_dir, page);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragged_icons_find_the_nearest_cell() {
        let centers = [30.0, 110.0, 190.0].map(|x| CGPoint { x, y: 40.0 });
        let at = |x, y| cell_at(&centers, 60.0, CGPoint { x, y });
        assert_eq!(at(110.0, 40.0), Some((1, true)));
        assert_eq!(at(125.0, 50.0), Some((1, true)));
        // Between two icons
        assert_eq!(at(135.0, 40.0), Some((1, false)));
        assert_eq!(at(160.0, 40.0), Some((2, false)));
        assert_eq!(at(110.0, 120.0), None);
        assert_eq!(cell_at(&[], 60.0, CGPoint { x: 0.0, y: 0.0 }), None);
    }

    #[test]
    fn icons_only_settle_after_a_delay() {
        let zero = CGPoint { x: 0.0, y: 0.0 };
        let mut drag = Drag {
            index: 0,
            view: nil,
            offset: zero,
            target: None,
            folder_view: nil,
        };
        let place = Some(Target::Place(1));
        assert_eq!(drag.settle(place), None);
        drag.target = Some((Target::Place(1), Instant::now() - PAGE_DELAY));
        assert_eq!(drag.settle(place), place);
        // Another target starts from the beginning.
        assert_eq!(drag.settle(Some(Target::Folder(1))), None);
        assert_eq!(drag.settle(None), None);
        assert!(drag.target.is_none());
    }
}
