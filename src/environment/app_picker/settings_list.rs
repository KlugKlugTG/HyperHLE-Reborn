//! Grouped Settings lists in the 320-point phone layout.
//! https://www.macworld.com/article/219275/hands-on-with-ios-6-settings.html

use super::{
    cg_image, classic, id, msg, msg_class, new_view, rect, release, Environment, CGFloat, Image,
    NSInteger, LocalizedViews, SettingsRow, Text, UIButtonTypeCustom, UIControlEventTouchUpInside,
    UITextAlignmentRight,
    SETTINGS_GROUP_INSET, SETTINGS_ROW_HEIGHT, SETTINGS_ROW_SIDE_INSET,
};

const TILE: CGFloat = 29.0;
const ICON_INSET: CGFloat = 7.0;
/// Space to reserve at the end of a row for the disclosure indicator.
pub(super) const DETAIL_INSET: CGFloat = 30.0;
const ART: &[u8] =
    include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/res/settings_sections.png"));

/// Split at semantic boundaries, independent of any platform-specific rows.
/// The outline occupies one point on each side of the 20pt gap.
pub(super) fn groups(
    rows: &[SettingsRow],
) -> impl Iterator<Item = (CGFloat, CGFloat, &[SettingsRow])> {
    let mut y = 11.0;
    rows.chunk_by(|_, next| {
        !matches!(
            next,
            SettingsRow::Navigation(Text::Hacks | Text::General, ..)
                | SettingsRow::Toggle(
                    Text::BindButtons
                        | Text::PerformanceDisplay
                        | Text::MoviePlayerFix
                        | Text::ShowLockScreen
                        | Text::DebugLog
                        | Text::NetworkAccess,
                    ..
                )
        )
    })
    .map(move |group| {
        let height: CGFloat = group.iter().map(super::settings_row_height).sum();
        let top = y;
        y += height + 22.0;
        (top, height, group)
    })
}

/// The tint, cell colours and tiles are shared across all Settings pages.
pub(super) struct SettingsArt {
    tiles: [id; 8],
    tint: id,
    fill: id,
    border: id,
    separator: id,
    highlight: id,
    ink: id,
    value: id,
}

impl SettingsArt {
    pub(super) fn new(env: &mut Environment, width: CGFloat) -> Self {
        // Use the same tiles at every UI scale. The picker needs no SVG
        // decoder, filesystem access or per-frame rasterization.
        let atlas = Image::from_bytes(ART).unwrap();
        let (side, height) = atlas.dimensions();
        assert_eq!(height, side * 8);
        let mut tiles = atlas.pixels().chunks_exact((side * side * 4) as usize);
        let tiles = std::array::from_fn(|_| {
            let image = Image::from_pixels(side, side, tiles.next().unwrap().to_vec());
            let cg = cg_image::from_image(env, image);
            let scale = side as CGFloat / TILE;
            let tile: id = msg_class![env; UIImage imageWithCGImage:cg scale:scale];
            release(env, cg);
            tile
        });
        let size = rect(0.0, 0.0, width, SETTINGS_ROW_HEIGHT).size;
        Self {
            tiles,
            tint: classic::plate(env, size, 9.0, classic::Finish::Selected),
            fill: classic::rgb(env, classic::CELL),
            border: classic::rgb(env, classic::RULE),
            separator: classic::rgb(env, [199, 199, 199]),
            highlight: msg_class![env; UIColor whiteColor],
            ink: msg_class![env; UIColor blackColor],
            value: classic::rgb(env, classic::VALUE),
        }
    }

    /// Keep the rim and fill together so a group scrolls as one view.
    pub(super) fn group(
        &self,
        env: &mut Environment,
        scroll: id,
        y: CGFloat,
        width: CGFloat,
        height: CGFloat,
        hidden: bool,
    ) -> (id, id) {
        let rim = new_view(
            env,
            rect(SETTINGS_GROUP_INSET - 1.0, y - 1.0, width + 2.0, height + 2.0),
            self.border,
        );
        let group = new_view(env, rect(1.0, 1.0, width, height), self.fill);
        for (view, radius) in [(rim, 9.0 as CGFloat), (group, 8.0)] {
            let layer: id = msg![env; view layer];
            () = msg![env; layer setCornerRadius:radius];
        }
        () = msg![env; rim addSubview:group];
        () = msg![env; rim setHidden:hidden];
        () = msg![env; scroll addSubview:rim];
        (rim, group)
    }

    pub(super) fn rule(&self, env: &mut Environment, group: id, width: CGFloat, y: CGFloat) {
        for (dy, color) in [(-1.0, self.separator), (0.0, self.highlight)] {
            let line = new_view(env, rect(0.0, y + dy, width, 1.0), color);
            () = msg![env; line setUserInteractionEnabled:false];
            () = msg![env; group addSubview:line];
        }
    }

    pub(super) fn disclosure(&self, env: &mut Environment, group: id, width: CGFloat, y: CGFloat) {
        let frame = rect(width - TILE, y + ICON_INSET, TILE, TILE);
        classic::picture(env, group, frame, self.tiles[7]);
    }

    pub(super) fn pressed_tint(&self, env: &mut Environment, button: id) {
        () = msg![env; button setBackgroundImage:(self.tint) forState:1u32];
        let background: id = msg![env; button backgroundImageView];
        () = msg![env; background setAlpha:(0.26 as CGFloat)];
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn navigation(
        &self,
        env: &mut Environment,
        delegate: id,
        localized: &mut LocalizedViews,
        group: id,
        width: CGFloat,
        y: CGFloat,
        row: SettingsRow,
    ) {
        let SettingsRow::Navigation(key, detail, selector, page) = row else {
            unreachable!();
        };
        let button: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
        () = msg![env; button setFrame:(rect(0.0, y, width, SETTINGS_ROW_HEIGHT))];
        self.pressed_tint(env, button);
        localized.accessibility_label(button, key);
        if let Some(index) = page {
            () = msg![env; button setTag:(index as NSInteger)];
        }
        let action = env.objc.lookup_selector_or_register(selector, &mut env.mem);
        () = msg![env; button addTarget:delegate
                                 action:action
                       forControlEvents:UIControlEventTouchUpInside];
        () = msg![env; group addSubview:button];

        let tile = match key {
            Text::Display => Some(0),
            Text::Graphics => Some(1),
            Text::Device => Some(2),
            Text::Emulation => Some(3),
            Text::Hacks => Some(4),
            Text::Achievements => Some(5),
            Text::General => Some(6),
            _ => None,
        };
        let left = if let Some(tile) = tile {
            let frame = rect(ICON_INSET, y + ICON_INSET, TILE, TILE);
            classic::picture(env, group, frame, self.tiles[tile]);
            ICON_INSET + TILE + SETTINGS_ROW_SIDE_INSET
        } else {
            SETTINGS_ROW_SIDE_INSET
        };
        let end = width - DETAIL_INSET;
        let split = end - if tile.is_some() { 78.0 } else { 96.0 };
        let label = localized.label(
            env,
            rect(left, y, split - left - 6.0, SETTINGS_ROW_HEIGHT),
            key,
            17.0,
            true,
            self.ink,
        );
        let value = localized.label(
            env,
            rect(split, y, end - split, SETTINGS_ROW_HEIGHT),
            detail,
            17.0,
            false,
            self.value,
        );
        () = msg![env; value setTextAlignment:UITextAlignmentRight];
        for view in [label, value] {
            () = msg![env; view setUserInteractionEnabled:false];
            () = msg![env; group addSubview:view];
        }
        self.disclosure(env, group, width, y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_settings_group_positions() {
        let rows = [
            Text::Display,
            Text::Graphics,
            Text::Device,
            Text::Emulation,
            Text::Hacks,
            Text::Achievements,
            Text::General,
        ]
        .map(|key| SettingsRow::Navigation(key, Text::OpenAchievements, "", None));
        let layout: Vec<_> = groups(&rows).map(|(y, h, _)| (y, h)).collect();
        assert_eq!(layout, [(11.0, 176.0), (209.0, 88.0), (319.0, 44.0)]);
        assert_eq!(groups(&rows[..6]).count(), 2);
    }

    #[test]
    fn section_icons_and_disclosure_are_square_retina_tiles() {
        let atlas = Image::from_bytes(ART).unwrap();
        assert_eq!(atlas.dimensions(), (87, 696));
    }
}
