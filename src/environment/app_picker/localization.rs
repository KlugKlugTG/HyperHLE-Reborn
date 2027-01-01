/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Localization for the emulator's Android launcher.

use super::{id, msg, new_label, ns_string, CGFloat, CGRect, Environment, UIControlStateNormal};
use crate::frameworks::uikit::ui_font::is_arabic_char;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Language {
    #[default]
    English,
    Arabic,
    Russian,
    Ukrainian,
    Polish,
    German,
    French,
    Spanish,
    Italian,
    Portuguese,
    Dutch,
    Turkish,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum LanguagePreference {
    #[default]
    Auto,
    English,
    Arabic,
    Russian,
    Ukrainian,
    Polish,
    German,
    French,
    Spanish,
    Italian,
    Portuguese,
    Dutch,
    Turkish,
}

impl LanguagePreference {
    pub(super) const ALL: [Self; 13] = [
        Self::Auto, Self::English, Self::Arabic,
        Self::Russian,
        Self::Ukrainian,
        Self::Polish,
        Self::German,
        Self::French,
        Self::Spanish,
        Self::Italian,
        Self::Portuguese,
        Self::Dutch,
        Self::Turkish,
    ];

    pub(super) fn from_saved(value: &str) -> Self {
        match value {
            "auto" => Self::Auto,
            "ar" => Self::Arabic,
            "ru" => Self::Russian,
            "uk" => Self::Ukrainian,
            "pl" => Self::Polish,
            "de" => Self::German,
            "fr" => Self::French,
            "es" => Self::Spanish,
            "it" => Self::Italian,
            "pt" => Self::Portuguese,
            "nl" => Self::Dutch,
            "tr" => Self::Turkish,
            _ => Self::English,
        }
    }

    pub(super) fn saved(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::English => "en",
            Self::Arabic => "ar",
            Self::Russian => "ru",
            Self::Ukrainian => "uk",
            Self::Polish => "pl",
            Self::German => "de",
            Self::French => "fr",
            Self::Spanish => "es",
            Self::Italian => "it",
            Self::Portuguese => "pt",
            Self::Dutch => "nl",
            Self::Turkish => "tr",
        }
    }

    pub(super) fn title(self) -> Text {
        match self {
            Self::Auto => Text::SystemLanguage,
            Self::English => Text::English,
            Self::Arabic => Text::Arabic,
            Self::Russian => Text::Russian,
            Self::Ukrainian => Text::Ukrainian,
            Self::Polish => Text::Polish,
            Self::German => Text::German,
            Self::French => Text::French,
            Self::Spanish => Text::Spanish,
            Self::Italian => Text::Italian,
            Self::Portuguese => Text::Portuguese,
            Self::Dutch => Text::Dutch,
            Self::Turkish => Text::Turkish,
        }
    }

    pub(super) fn resolve(self, system: Language) -> Language {
        match self {
            Self::Auto => system,
            Self::English => Language::English,
            Self::Arabic => Language::Arabic,
            Self::Russian => Language::Russian,
            Self::Ukrainian => Language::Ukrainian,
            Self::Polish => Language::Polish,
            Self::German => Language::German,
            Self::French => Language::French,
            Self::Spanish => Language::Spanish,
            Self::Italian => Language::Italian,
            Self::Portuguese => Language::Portuguese,
            Self::Dutch => Language::Dutch,
            Self::Turkish => Language::Turkish,
        }
    }
}

#[cfg(target_os = "android")]
mod android {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU32, Ordering};
    use super::{Language, LanguagePreference};

    // The Java side packs the two ASCII ISO 639-1 letters into an int.
    // Unknown or unsupported system locales fall back to English.
    static SYSTEM_LANGUAGE: AtomicU32 = AtomicU32::new(0);

    #[no_mangle]
    extern "system" fn Java_org_touchhle_android_MainActivity_setSystemUiLanguage(
        _env: *mut c_void,
        _class: *mut c_void,
        code: i32,
    ) {
        SYSTEM_LANGUAGE.store(code as u32, Ordering::Relaxed);
    }

    pub(super) fn system_language() -> Language {
        let bytes = (SYSTEM_LANGUAGE.load(Ordering::Relaxed) as u16).to_be_bytes();
        let code = std::str::from_utf8(&bytes).unwrap_or("");
        LanguagePreference::from_saved(code).resolve(Language::English)
    }
}

pub(super) fn system_language() -> Language {
    #[cfg(target_os = "android")]
    {
        android::system_language()
    }
    #[cfg(not(target_os = "android"))]
    {
        Language::English
    }
}

pub(super) fn prepare_arabic_fonts(_env: &mut Environment) -> bool {
    #[cfg(target_os = "android")]
    {
        use crate::font::Font;
        use crate::frameworks::uikit::ui_font::set_launcher_arabic_fonts;

        // Static 400 and 700 instances from the Google Fonts build with
        // Latin coverage. See fonts/OFL.txt.
        // https://github.com/google/fonts/tree/e5ee31305efa101c2cae65f44d9642df2c8f0b4d/ofl/notosansarabic
        let regular = Font::from_vec(include_bytes!("fonts/NotoSansArabic-Regular.ttf").to_vec());
        let bold = Font::from_vec(include_bytes!("fonts/NotoSansArabic-Bold.ttf").to_vec());
        if let (Some(regular), Some(bold)) = (regular, bold) {
            set_launcher_arabic_fonts(_env, regular, bold);
            return true;
        }
    }
    false
}

macro_rules! english {
    ($($key:ident = $value:literal,)+) => {
        #[derive(Clone, Copy, Debug)]
        pub(crate) enum Text { $($key),+ }

        impl Text {
            #[cfg(test)]
            const ALL: &'static [Text] = &[$(Text::$key),+];

            fn english(self) -> &'static str {
                match self { $(Self::$key => $value),+ }
            }
        }
    };
}

macro_rules! arabic {
    ($($key:ident = $value:literal,)+) => {
        impl Text {
            fn arabic(self) -> Option<&'static str> {
                match self {
                    $(Self::$key => Some($value),)+
                    #[allow(unreachable_patterns)]
                    _ => None,
                }
            }
        }
    };
}

include!("strings/en.rs");
include!("strings/ar.rs");
include!("strings/european.rs");

impl Language {
    /// The ISO 639-1 code.
    pub(crate) fn code(self) -> &'static str {
        LanguagePreference::ALL
            .into_iter()
            .find(|preference| *preference != LanguagePreference::Auto && preference.resolve(Self::English) == self)
            .unwrap_or_default()
            .saved()
    }

    pub(crate) fn from_code(code: &str) -> Self {
        LanguagePreference::from_saved(code).resolve(Self::English)
    }

    pub(crate) fn text(self, key: Text) -> &'static str {
        // The interface language row uses the same translated name as
        // Language, without the old bilingual "Language / Arabic" label.
        let key = match key {
            Text::UiLanguage => Text::Language,
            _ => key,
        };
        if matches!(key, Text::SelectLog) {
            return match self {
                Self::English => "Select log",
                Self::Arabic => "اختيار السجل",
                Self::Russian => "Выбор лога",
                Self::Ukrainian => "Вибір логу",
                Self::Polish => "Wybór logu",
                Self::German => "Log wählen",
                Self::French => "Choix du log",
                Self::Spanish => "Elegir registro",
                Self::Italian => "Scegli log",
                Self::Portuguese => "Escolher log",
                Self::Dutch => "Log kiezen",
                Self::Turkish => "Günlük seç",
            };
        }
        match self {
            Self::English => key.english(),
            Self::Arabic => key.arabic().unwrap_or_else(|| key.english()),
            _ => european_text(self, key).unwrap_or_else(|| key.english()),
        }
    }

    /// Inserts values at successive `{}` markers in a localized template.
    pub(crate) fn format(self, key: Text, values: &[&str]) -> String {
        let mut parts = self.text(key).split("{}");
        let mut text = parts.next().unwrap().to_owned();
        for (value, suffix) in values.iter().zip(parts) {
            text.push_str(value);
            text.push_str(suffix);
        }
        text
    }
}

pub(super) fn contains_arabic(text: &str) -> bool {
    text.chars().any(|c| is_arabic_char(c as u32))
}

#[derive(Clone, Copy)]
enum Property {
    Label,
    Title,
    AccessibilityLabel,
}

/// Keeps the launcher views in place when their text changes.
#[derive(Default)]
pub(super) struct LocalizedViews(Vec<(id, Text, Property)>);

impl LocalizedViews {
    pub(super) fn label(
        &mut self,
        env: &mut Environment,
        frame: CGRect,
        key: Text,
        size: CGFloat,
        bold: bool,
        color: id,
    ) -> id {
        let label = new_label(env, frame, "", size, bold, color);
        self.bind_label(label, key);
        label
    }

    pub(super) fn bind_label(&mut self, label: id, key: Text) {
        self.0.push((label, key, Property::Label));
    }

    pub(super) fn button(&mut self, button: id, key: Text) {
        self.0.push((button, key, Property::Title));
    }

    pub(super) fn accessibility_label(&mut self, view: id, key: Text) {
        self.0.push((view, key, Property::AccessibilityLabel));
    }

    pub(super) fn update(&self, env: &mut Environment, language: Language) {
        for &(view, key, property) in &self.0 {
            let value = language.text(key);
            let text = ns_string::get_static_str(env, value);
            let label = match property {
                Property::Label => {
                    () = msg![env; view setText:text];
                    view
                }
                Property::Title => {
                    () = msg![env; view setTitle:text forState:UIControlStateNormal];
                    msg![env; view titleLabel]
                }
                Property::AccessibilityLabel => {
                    () = msg![env; view setAccessibilityLabel:text];
                    continue;
                }
            };
            fit_arabic_label(env, label, value);
        }
    }
}

pub(super) fn fit_arabic_label(env: &mut Environment, label: id, text: &str) {
    // European translations can also be wider than the English original.
    // Keep every single-line launcher label within its assigned frame.
    let _ = text;
    () = msg![env; label setAdjustsFontSizeToFitWidth:true];
    () = msg![env; label setMinimumFontSize:(9.0 as CGFloat)];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_language_preference_overrides_system_and_round_trips() {
        use LanguagePreference::*;
        for preference in LanguagePreference::ALL {
            assert_eq!(
                LanguagePreference::from_saved(preference.saved()),
                preference
            );
        }
        assert_eq!(Auto.resolve(Language::Arabic), Language::Arabic);
        assert_eq!(Auto.resolve(Language::Russian), Language::Russian);
        assert_eq!(English.resolve(Language::Arabic), Language::English);
        assert_eq!(Arabic.resolve(Language::English), Language::Arabic);
        assert_eq!(
            LanguagePreference::from_saved("unknown").resolve(Language::Arabic),
            Language::English
        );
    }

    #[test]
    fn european_templates_preserve_placeholders_and_have_localized_settings() {
        for preference in LanguagePreference::ALL.into_iter().skip(3) {
            let language = preference.resolve(Language::English);
            assert_ne!(language.text(Text::Settings), Text::Settings.english());
            assert_eq!(language.text(Text::UiLanguage), language.text(Text::Language));
            assert_ne!(language.text(Text::UiLanguage), "Language");
            for &key in Text::ALL {
                assert_eq!(
                    key.english().matches("{}").count(),
                    language.text(key).matches("{}").count(),
                    "{language:?}: {key:?}",
                );
            }
        }
    }

    #[test]
    fn stretch_fix_is_localized_in_every_language() {
        // Settings > Graphics shows this switch next to "Legacy GLES
        // buffers"; every selectable language has to name it in its own
        // words instead of falling back to English.
        for preference in LanguagePreference::ALL.into_iter().skip(2) {
            let language = preference.resolve(Language::English);
            assert_ne!(
                language.text(Text::StretchFix),
                Text::StretchFix.english(),
                "{language:?}"
            );
        }
    }

    #[test]
    fn arabic_templates_preserve_placeholders() {
        for &key in Text::ALL {
            assert_eq!(
                key.english().matches("{}").count(),
                Language::Arabic.text(key).matches("{}").count(),
                "{key:?}",
            );
        }
        assert_eq!(
            Language::Arabic.text(Text::UiLanguage),
            Language::Arabic.text(Text::Language)
        );
    }

    #[test]
    fn arabic_font_covers_mixed_labels_and_fits_launcher_buttons() {
        use crate::font::Font;

        let regular = include_bytes!("fonts/NotoSansArabic-Regular.ttf").as_slice();
        let bold = include_bytes!("fonts/NotoSansArabic-Bold.ttf").as_slice();
        for bytes in [regular, bold] {
            let font = Font::from_vec(bytes.to_vec()).unwrap();
            for &key in Text::ALL {
                let value = Language::Arabic.text(key);
                if contains_arabic(value) {
                    for c in value.chars().filter(|c| !c.is_control()) {
                        assert_ne!(font.glyph_id_for_unicode(c).0, 0, "{key:?}: {c:?}");
                    }
                }
            }
            for (key, point_size, width) in [
                (Text::UiLanguage, 17.0, 119.0),
                (Text::AddIpa, 11.0, 77.0),
                (Text::Settings, 11.0, 77.0),
                (Text::Browse, 11.0, 77.0),
                (Text::RecentApp, 11.0, 77.0),
                (Text::Done, 12.0, 52.0),
                (Text::Default, 13.0, 56.0),
                (Text::BottomRight, 13.0, 70.0),
            ] {
                let (text_width, _) =
                    font.calculate_text_size(point_size, Language::Arabic.text(key), None);
                assert!(text_width <= width, "{key:?}: {text_width} > {width}");
            }
        }
    }
}
