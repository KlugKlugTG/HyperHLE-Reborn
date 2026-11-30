//! Drawing primitives for the launcher's iOS 6 chrome. Dimensions are in
//! points. RETableViewManager's June 2013 Controls capture is the reference
//! for the navigation gradient, grouped background and cell surfaces.
use super::{
    cg_image, id, msg, msg_class, new_label, ns_string, rect, release,
    rounded_rect_distance, set_view_x, ui_color, AppPickerDelegateHostObject, Environment,
    CGFloat, CGRect, CGSize, Image, UITextAlignmentCenter,
};
use std::time::Instant;

pub(super) const CELL: [u8; 3] = [247, 247, 247];
pub(super) const HEADER: [u8; 3] = [76, 86, 108];
pub(super) const VALUE: [u8; 3] = [56, 84, 135];
pub(super) const RULE: [u8; 3] = [171, 175, 183];

pub(super) fn rgb(env: &mut Environment, [r, g, b]: [u8; 3]) -> id {
    ui_color(env, r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0)
}

#[derive(Clone, Copy)]
pub(super) enum Finish { Navigation, BarButton, Silver, Selected, Destructive, Track, BlueTrack, Knob, TabBar, Alert }

impl Finish {
    fn stops(self) -> &'static [(f32, [u8; 3])] {
        match self {
            Self::Navigation => &[(0., [213,221,232]), (0.025,[191,205,222]),
                (0.23,[172,188,208]), (0.50,[138,158,185]), (0.74,[110,133,166]),
                (0.97,[88,114,151]), (1.,[69,97,131])],
            Self::BarButton => &[(0.,[163,181,204]),(0.48,[112,139,174]),(0.50,[92,120,159]),(1.,[65,93,133])],
            Self::Silver => &[(0.,[255,255,255]),(0.49,[232,234,237]),(0.51,[215,218,223]),(1.,[199,204,212])],
            Self::Selected => &[(0.,[111,161,220]),(0.48,[68,130,207]),(0.50,[44,108,192]),(1.,[29,88,170])],
            Self::Destructive => &[(0.,[218,142,143]),(0.49,[185,79,82]),(0.51,[164,55,58]),(1.,[130,34,41])],
            Self::Track => &[(0.,[160,162,164]),(0.14,[208,209,211]),(0.52,[230,230,231]),(1.,[248,248,248])],
            Self::BlueTrack => &[(0.,[36,98,151]),(0.08,[1,114,209]),(0.16,[0,127,234]),
                (0.47,[0,127,234]),(0.55,[38,146,237]),(1.,[109,181,244])],
            Self::Knob => &[(0.,[209,209,209]),(1.,[254,254,254])],
            Self::TabBar => &[(0.,[94,94,96]),(0.04,[54,54,55]),(0.49,[36,36,37]),(0.51,[9,9,10]),(1.,[0,0,0])],
            Self::Alert => &[(0.,[87,104,144]),(0.39,[55,73,115]),(0.41,[38,55,94]),(1.,[28,43,80])],
        }
    }
}

/// Rasterize a surface once at the configured UI scale. Antialias the rim
/// into premultiplied RGBA, including on the 1x display.
pub(super) fn plate(env: &mut Environment, size: CGSize, radius: f32, finish: Finish) -> id {
    let scale = env.options.ui_scale.get() as f32;
    let w = (size.width * scale).round().max(1.0) as u32;
    let h = (size.height * scale).round().max(1.0) as u32;
    let stops = finish.stops();
    let mut pixels = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        let t = y as f32 / h.saturating_sub(1).max(1) as f32;
        let hi = stops.partition_point(|(p, _)| *p < t).clamp(1, stops.len() - 1);
        let (a, c0) = stops[hi - 1];
        let (b, c1) = stops[hi];
        let mix = (t - a) / (b - a);
        let color = std::array::from_fn::<_, 3, _>(|i| super::lerp_f(c0[i] as f32, c1[i] as f32, mix));
        for x in 0..w {
            let d = if radius > 0.0 {
                rounded_rect_distance(x as f32 + 0.5, y as f32 + 0.5, 0.0, 0.0,
                    w as f32, h as f32, radius * scale)
            } else { -2.0 * scale };
            let opacity = if matches!(finish, Finish::Alert) { 0.94 } else { 1.0 };
            let coverage = (0.5 - d).clamp(0.0, 1.0) * opacity;
            let rim = (d + scale + 0.5).clamp(0.0, 1.0);
            for c in color {
                // DCRoundSwitch uses a 1.5pt pencil edge and a separate white inner ring.
                let face = match finish {
                    Finish::Knob => {
                        let depth = -d / scale;
                        let edge = ((1.5 - depth) * scale + 0.5).clamp(0.0, 1.0);
                        let highlight = ((2.5 - depth) * scale + 0.5).clamp(0.0, 1.0);
                        let inner = super::lerp_f(c, 255.0, highlight * (1.0 - 0.5 * t));
                        super::lerp_f(inner, 158.0, edge)
                    }
                    Finish::Alert => super::lerp_f(c, 230.0, (d + 2.0 * scale + 0.5).clamp(0.0, 1.0)),
                    _ => c * (1.0 - 0.33 * rim),
                };
                pixels.push((face * coverage).round() as u8);
            }
            pixels.push((255.0 * coverage).round() as u8);
        }
    }
    let cg = cg_image::from_image(env, Image::from_pixels(w, h, pixels));
    let result: id = msg_class![env; UIImage imageWithCGImage:cg scale:scale];
    release(env, cg);
    result
}

pub(super) fn picture(env: &mut Environment, parent: id, frame: CGRect, image: id) -> id {
    let view: id = msg_class![env; UIImageView alloc];
    let view: id = msg![env; view initWithFrame:frame];
    () = msg![env; view setImage:image];
    let layer: id = msg![env; view layer];
    let resize = ns_string::get_static_str(env, "resize");
    () = msg![env; layer setContentsGravity:resize];
    () = msg![env; view setUserInteractionEnabled:false];
    () = msg![env; parent addSubview:view];
    view
}

pub(super) fn bar(env: &mut Environment, parent: id, frame: CGRect, finish: Finish) {
    let image = plate(env, CGSize { width: 1.0, height: frame.size.height }, 0.0, finish);
    picture(env, parent, frame, image);
}

pub(super) fn alert_panel(env: &mut Environment, frame: CGRect) -> id {
    let clear: id = msg_class![env; UIColor clearColor];
    let panel = super::new_view(env, frame, clear);
    let face = plate(env, frame.size, 12.0, Finish::Alert);
    picture(env, panel, rect(0.0, 0.0, frame.size.width, frame.size.height), face);
    panel
}

pub(super) fn etch(env: &mut Environment, label: id, light: bool) {
    let color = if light { ui_color(env, 1.0, 1.0, 1.0, 0.95) }
        else { ui_color(env, 0.0, 0.0, 0.0, 0.55) };
    () = msg![env; label setShadowColor:color];
    () = msg![env; label setShadowOffset:(CGSize { width: 0.0, height: if light { 1.0 } else { -1.0 } })];
}

pub(super) fn button(env: &mut Environment, button: id, finish: Finish, radius: CGFloat) {
    let frame: CGRect = msg![env; button bounds];
    let face = plate(env, frame.size, radius, finish);
    let pressed = plate(env, frame.size, radius, Finish::Selected);
    () = msg![env; button setBackgroundImage:face forState:0u32];
    for state in [1u32, 4, 5] {
        () = msg![env; button setBackgroundImage:pressed forState:state];
    }
}

pub(super) fn stripes(env: &mut Environment, parent: id, size: CGSize) {
    // A single pre-rendered scanline stretches vertically behind the list.
    let width = size.width.ceil() as u32;
    let mut bytes = Vec::with_capacity(width as usize * 4);
    for x in 0..width {
        let color = match x % 7 {
            0 | 1 => [205, 210, 219],
            2 => [209, 214, 223],
            _ => [214, 219, 228],
        };
        bytes.extend_from_slice(&[color[0], color[1], color[2], 255]);
    }
    let cg = cg_image::from_image(env, Image::from_pixels(width, 1, bytes));
    let image: id = msg_class![env; UIImage imageWithCGImage:cg];
    release(env, cg);
    picture(env, parent, rect(0.0, 0.0, size.width, size.height), image);
}

// Normalized critically damped step response. Both endpoints are exact and
// the resumption of a partially travelled switch starts at its displayed value.
pub(super) fn spring(t: f64) -> f64 {
    let phase = 9.0 * t.clamp(0.0, 1.0);
    (1.0 - (1.0 + phase) * (-phase).exp()) / (1.0 - 10.0 * (-9.0_f64).exp())
}

pub(super) const SWITCH_WIDTH: CGFloat = 79.0;
const SWITCH_HEIGHT: CGFloat = 27.0;
const TRAVEL: CGFloat = SWITCH_WIDTH - SWITCH_HEIGHT;
pub(super) struct SwitchImages { off: id, on: id, knob: id }

impl SwitchImages {
    pub(super) fn new(env: &mut Environment) -> Self {
        let size = CGSize { width: SWITCH_WIDTH, height: SWITCH_HEIGHT };
        Self { off: plate(env, size, 13.5, Finish::Track),
            on: plate(env, size, 13.5, Finish::BlueTrack),
            knob: plate(env, CGSize { width: 27.0, height: 27.0 }, 13.5, Finish::Knob) }
    }
}

#[derive(Clone, Copy)]
pub(super) struct SwitchMotion {
    control: id, knob: id, on: id, off_label: id, start: Instant, from: CGFloat, to: CGFloat,
}

pub(super) fn make_switch(env: &mut Environment, frame: CGRect, images: &SwitchImages,
    label: &str, on: bool, enabled: bool) -> id {
    let control: id = msg_class![env; UIControl alloc];
    let control: id = msg![env; control initWithFrame:frame];
    let name = ns_string::from_rust_string(env, label.to_owned());
    () = msg![env; control setAccessibilityLabel:name];
    release(env, name);
    () = msg![env; control setSelected:on];
    () = msg![env; control setEnabled:enabled];
    let y = (frame.size.height - SWITCH_HEIGHT) / 2.0;
    let track = rect(0.0, y, SWITCH_WIDTH, SWITCH_HEIGHT);
    picture(env, control, track, images.off);
    let gray = rgb(env, [112, 112, 112]);
    let off_label = new_label(env, rect(27.0, y, TRAVEL - 1.0, SWITCH_HEIGHT), "OFF", 16.0, true, gray);
    () = msg![env; off_label setTextAlignment:UITextAlignmentCenter];
    etch(env, off_label, true);
    () = msg![env; off_label setTag:2i32];
    () = msg![env; control addSubview:off_label];
    let fill = picture(env, control, track, images.on);
    () = msg![env; fill setTag:1i32];
    let white: id = msg_class![env; UIColor whiteColor];
    let on_label = new_label(env, rect(1.0, 0.0, TRAVEL - 1.0, SWITCH_HEIGHT), "ON", 16.0, true, white);
    () = msg![env; on_label setTextAlignment:UITextAlignmentCenter];
    etch(env, on_label, false);
    () = msg![env; fill addSubview:on_label];
    let knob = picture(env, control, rect(if on { TRAVEL } else { 0.0 }, y, 27.0, 27.0), images.knob);
    () = msg![env; knob setTag:3i32];
    () = msg![env; fill setAlpha:(if on { 1.0f32 } else { 0.0f32 })];
    () = msg![env; off_label setAlpha:(if on { 0.0f32 } else { 1.0f32 })];
    if !enabled { () = msg![env; control setAlpha:0.5f32]; }
    control
}

pub(super) fn flip_switch(env: &mut Environment, delegate: id, control: id) -> bool {
    let old: bool = msg![env; control isSelected];
    () = msg![env; control setSelected:(!old)];
    let on: id = msg![env; control viewWithTag:1i32];
    let off_label: id = msg![env; control viewWithTag:2i32];
    let knob: id = msg![env; control viewWithTag:3i32];
    let from: CGFloat = msg![env; on alpha];
    let motions = &mut env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate).switch_motions;
    motions.retain(|m| m.control != control);
    motions.push(SwitchMotion { control, on, off_label, knob, start: Instant::now(), from,
        to: if old { 0.0 } else { 1.0 } });
    !old
}

pub(super) fn advance_switches(env: &mut Environment, delegate: id) {
    let mut motions = std::mem::take(
        &mut env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate).switch_motions);
    motions.retain(|m| {
        let t = m.start.elapsed().as_secs_f64() / 0.25;
        let p = super::lerp_f(m.from, m.to, spring(t) as f32);
        () = msg![env; (m.on) setAlpha:p];
        () = msg![env; (m.off_label) setAlpha:(1.0 - p)];
        set_view_x(env, m.knob, TRAVEL * p);
        t < 1.0
    });
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate).switch_motions = motions;
}

pub(super) fn remove_badge_image(env: &mut Environment) -> id {
    let scale = env.options.ui_scale.get() as f32;
    let size = (23.0 * scale) as u32;
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 + 0.5) / scale - 11.5;
            let dy = (y as f32 + 0.5) / scale - 11.5;
            let radius = dx.hypot(dy);
            let coverage = ((11.5 - radius) * scale + 0.5).clamp(0.0, 1.0);
            let rim = ((radius - 9.5) * scale + 0.5).clamp(0.0, 1.0);
            let cross_distance = ((dx.abs() - dy.abs()).abs() * 0.7071 - 1.1)
                .max(dx.abs().max(dy.abs()) - 4.6);
            let cross = (0.5 - cross_distance * scale).clamp(0.0, 1.0);
            let base = if dy < 0.0 { 35.0 - 3.0 * dy } else { 18.0 };
            let c = (super::lerp_f(base, 255.0, cross.max(rim)) * coverage).round() as u8;
            pixels.extend_from_slice(&[c, c, c, (255.0 * coverage).round() as u8]);
        }
    }
    let cg = cg_image::from_image(env, Image::from_pixels(size, size, pixels));
    let image: id = msg_class![env; UIImage imageWithCGImage:cg scale:scale];
    release(env, cg);
    image
}
