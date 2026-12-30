/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! ICU regular expressions, shared by `libicucore` (`uregex_*`) and
//! `NSRegularExpression`.
//!
//! ICU supports look-around, back-references, atomic groups and possessive
//! quantifiers, so the `regex` crate alone cannot run its patterns.
//!
//! Resources:
//! - [ICU: Regular Expressions](https://unicode-org.github.io/icu/userguide/strings/regexp.html)

use fancy_regex::{Captures, Regex};

#[derive(Copy, Clone, Default, Debug, PartialEq, Eq)]
pub struct IcuRegexFlags {
    pub case_insensitive: bool,
    /// Ignore white space and `#` comments in the pattern.
    pub comments: bool,
    /// `.` matches line terminators.
    pub dot_all: bool,
    /// `^` and `$` match at each line.
    pub multiline: bool,
    /// The pattern is literal text.
    pub literal: bool,
}

/// Compile an ICU pattern.
pub fn compile(pattern: &str, flags: IcuRegexFlags) -> Result<Regex, String> {
    let translated = if flags.literal {
        regex::escape(pattern)
    } else {
        expand_quotes(pattern)
    };
    let mut inline_flags = String::new();
    for (enabled, flag) in [
        (flags.case_insensitive, 'i'),
        (flags.comments && !flags.literal, 'x'),
        (flags.dot_all, 's'),
        (flags.multiline, 'm'),
    ] {
        if enabled {
            inline_flags.push(flag);
        }
    }
    let translated = if inline_flags.is_empty() {
        translated
    } else {
        format!("(?{inline_flags}){translated}")
    };
    Regex::new(&translated).map_err(|error| error.to_string())
}

/// Replace `\Q...\E` with the escaped text. `\\Q` is a backslash and a `Q`.
fn expand_quotes(pattern: &str) -> String {
    let mut result = String::with_capacity(pattern.len());
    let mut rest = pattern;
    while let Some(backslash) = rest.find('\\') {
        result.push_str(&rest[..backslash]);
        rest = &rest[backslash..];
        if let Some(quoted) = rest.strip_prefix("\\Q") {
            let (text, after) = quoted.split_once("\\E").unwrap_or((quoted, ""));
            result.push_str(&regex::escape(text));
            rest = after;
        } else if let Some(after) = rest.strip_prefix("\\E") {
            rest = after;
        } else {
            // Copy the escape with the character it escapes.
            let mut chars = rest.chars();
            result.extend(chars.by_ref().take(2));
            rest = chars.as_str();
        }
    }
    result.push_str(rest);
    result
}

/// The first match at or after the byte offset `start`. Look-behind can see the
/// text before it. A pattern that backtracks without end does not match.
pub fn captures_from<'t>(regex: &Regex, text: &'t str, start: usize) -> Option<Captures<'t>> {
    match regex.captures_from_pos(text, start) {
        Ok(captures) => captures,
        Err(error) => {
            log!("Regular expression {:?} stopped: {}", regex.as_str(), error);
            None
        }
    }
}

/// Every match in the text, in order.
pub fn captures_all<'t>(regex: &Regex, text: &'t str) -> Vec<Captures<'t>> {
    regex.captures_iter(text).map_while(Result::ok).collect()
}

/// Expand a replacement template: `$n` is a capture group and a backslash
/// makes the next character literal.
///
/// As in ICU, `$` takes further digits only while they name a group.
pub fn expand_template(template: &str, captures: &Captures<'_>) -> String {
    let mut result = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => result.extend(chars.next()),
            '$' => {
                let mut group: Option<usize> = None;
                while let Some(digit) = chars.peek().and_then(|c| c.to_digit(10)) {
                    let next = group.unwrap_or(0) * 10 + digit as usize;
                    if group.is_some() && next >= captures.len() {
                        break;
                    }
                    group = Some(next);
                    chars.next();
                }
                match group {
                    Some(group) => {
                        result.push_str(captures.get(group).map_or("", |m| m.as_str()));
                    }
                    None => result.push('$'),
                }
            }
            _ => result.push(c),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(pattern: &str, flags: IcuRegexFlags, text: &str) -> Vec<String> {
        let regex = compile(pattern, flags).unwrap();
        captures_all(&regex, text)
            .iter()
            .map(|captures| captures.get(0).unwrap().as_str().to_owned())
            .collect()
    }

    #[test]
    fn look_behind_and_capture_groups() {
        // From the MGTemplateEngine library, which apps use with RegexKitLite.
        let pattern = r#""(.*?)(?<!\\)"|'(.*?)(?<!\\)'|(\S+)"#;
        let regex = compile(pattern, Default::default()).unwrap();
        assert_eq!(regex.captures_len(), 4);
        assert_eq!(
            matches(pattern, Default::default(), r#""a \" b" 'c d' e"#),
            [r#""a \" b""#, "'c d'", "e"]
        );
        let start = captures_from(&regex, "xx yy", 3).unwrap();
        assert_eq!(start.get(3).unwrap().start(), 3);
    }

    #[test]
    fn back_references_and_anchors_see_the_whole_text() {
        assert_eq!(matches(r"(\w)\1", Default::default(), "abccd"), ["cc"]);
        let regex = compile("^b", Default::default()).unwrap();
        assert!(captures_from(&regex, "ab", 1).is_none());
    }

    #[test]
    fn quotes_are_literal() {
        assert_eq!(expand_quotes(r"\Q{%\E(\s+)?"), r"\{%(\s+)?");
        assert_eq!(expand_quotes(r"\\Q.\E"), r"\\Q.");
        assert_eq!(expand_quotes(r"a\Q.*"), r"a\.\*");
        assert_eq!(expand_quotes("a\\"), "a\\");
    }

    #[test]
    fn flags() {
        let flags = |set: fn(&mut IcuRegexFlags)| {
            let mut flags = IcuRegexFlags::default();
            set(&mut flags);
            flags
        };
        let text = "a.b\nA.b";
        assert_eq!(
            matches("a.b", flags(|f| f.case_insensitive = true), text).len(),
            2
        );
        assert_eq!(
            matches("^a", flags(|f| f.multiline = true), "a\na").len(),
            2
        );
        assert_eq!(matches("b.A", flags(|f| f.dot_all = true), text).len(), 1);
        assert_eq!(
            matches("a . b # x", flags(|f| f.comments = true), text).len(),
            1
        );
        assert!(matches("a..", flags(|f| f.literal = true), text).is_empty());
        assert!(compile("(", Default::default()).is_err());
    }

    #[test]
    fn templates() {
        let regex = compile("(a)(b)?", Default::default()).unwrap();
        let captures = captures_from(&regex, "a", 0).unwrap();
        // $12 is group 1 and a "2": there is no group 12.
        assert_eq!(
            expand_template(r"$1x[$2]$12 \$1 $", &captures),
            "ax[]a2 $1 $"
        );
    }
}
