/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The small pictures of the dashboard. They are outlines, written like the
//! paths of SVG, in a square of 24 points.
//! <https://www.w3.org/TR/SVG11/paths.html>

use super::super::canvas::{Canvas, Color};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Icon {
    Home,
    Person,
    Games,
    Trophy,
    Ranking,
    Friends,
    List,
    Posts,
    Bell,
    Statistics,
    Search,
    Settings,
    Admin,
    Arrow,
    More,
    Star,
}

impl Icon {
    fn path(self) -> &'static str {
        match self {
            Icon::Home => "M12 3 2 12 h3 v8 h5 v-6 h4 v6 h5 v-8 h3 z",
            Icon::Person => {
                "M12 3 a4.5 4.5 0 0 1 4.5 4.7 c0 2.8-1.5 5.3-2.5 6 0 1 .5 1.3 2 1.9 2.5.9 5 \
                 1.7 5 5.400 H3 c0-3.7 2.5-4.5 5-5.4 1.5-.6 2-.9 2-1.9-1-.7-2.5-3.2-2.5-6 \
                 A4.5 4.5 0 0 1 12 3 z"
            }
            Icon::Games => {
                "M7 7 h10 a5.5 5.5 0 0 1 5.4 6.5 l-.4 2.300 a2.7 2.7 0 0 1-4.8 1.100 L15.5 \
                 15 h-7 l-1.7 1.9 A2.7 2.7 0 0 1 2 15.800 l-.4-2.300 A5.5 5.5 0 0 1 7 7z m0 \
                 2.5 V11 H5.5 v1.5 H7 V14 h1.5 v-1.5 H10 V11 H8.5 V9.5z m8.5 0 a1.2 1.2 0 1 \
                 0 0 2.4 1.2 1.2 0 0 0 0-2.400z m2.5 2.300 a1.2 1.2 0 1 0 0 2.4 1.2 1.2 0 0 \
                 0 0-2.400 z"
            }
            Icon::Trophy => {
                "M7 3 h10 v2 h4 v2 c0 3-1.8 5-4.5 5.300 A5 5 0 0 1 13.2 15 v2.5 H16 l1 3.5 \
                 H7 l1-3.5 h2.800 V15 a5 5 0 0 1-3.3-2.7 C4.8 12 3 10 3 7 V5 h4z m0 4 H5 c0 \
                 1.7.8 2.8 2.2 3.200z m10 0-.2 3.200 C18.2 9.8 19 8.7 19 7 z"
            }
            Icon::Ranking => "M3 12 h5 v9 H3z M9.5 5 h5 v16 h-5z M16 9 h5 v12 h-5 z",
            Icon::Friends => {
                "M9 5 a3.5 3.5 0 0 1 3.5 3.7 c0 2.2-1.1 4-1.9 4.6 0 .8.4 1 1.5 1.5 2 .7 3.9 \
                 1.3 3.9 4.200 H2 c0-2.9 1.9-3.5 3.9-4.2 1.1-.5 1.5-.7 \
                 1.5-1.5-.8-.6-1.9-2.4-1.9-4.6 A3.5 3.5 0 0 1 9 5z m7-2 a3.3 3.3 0 0 1 3.3 \
                 3.5 c0 2-1 3.8-1.8 4.3 0 .8.4 1 1.4 1.4 1.9.7 3.6 1.2 3.6 3.800 h-5.200 \
                 c-.7-1.5-2.1-2.2-3.6-2.7.9-1.2 1.5-2.8 1.5-4.6 0-1.7-.8-3.2-2-4.100 A3.3 \
                 3.3 0 0 1 16 3 z"
            }
            Icon::List => "M3 4 h18 v3 H3z m0 6.5 h18 v3 H3z M3 17 h12 v3 H3 z",
            Icon::Posts => {
                "M12 4 c5.5 0 10 3.3 10 7.5 S17.5 19 12 19 c-1 0-2-.1-3-.3 L4 21.5 \
                 l1.2-4.300 C3.2 15.8 2 13.8 2 11.5 2 7.3 6.5 4 12 4 z"
            }
            Icon::Bell => {
                "M12 2.5 a1.7 1.7 0 0 1 1.7 1.9 c2.9.8 4.8 3.3 4.8 6.6 0 4 1 5.5 2.5 7 H3 \
                 c1.5-1.5 2.5-3 2.5-7 0-3.3 1.9-5.8 4.8-6.6 A1.7 1.7 0 0 1 12 2.5z M9.5 \
                 19.5 h5 a2.5 2.5 0 0 1-5 0 z"
            }
            Icon::Statistics => {
                "M3 3 h2.5 v15.5 H21 V21 H3z m4 11 4-5 3 2.5 L19.5 5 l1.7 1.3-6.8 8.7-3-2.5 \
                 L8.7 16 z"
            }
            Icon::Search => {
                "M10 3 a7 7 0 0 1 5.6 11.200 l5.6 5.6-1.9 1.9-5.6-5.6 A7 7 0 1 1 10 3z m0 \
                 2.5 a4.5 4.5 0 1 0 0 9 4.5 4.5 0 0 0 0-9 z"
            }
            Icon::Settings => {
                "m10 2-.5 2.7-1.9.8 L5.4 4 3.9 5.400 l1.6 2.2-.8 1.9 L2 10 v4 l2.7.5.8 1.9 \
                 L4 18.6 5.4 20 l2.2-1.5 1.9.8 L10 22 h4 l.5-2.7 1.9-.8 2.2 1.5 \
                 1.4-1.4-1.5-2.2.8-1.9 L22 14 v-4 l-2.7-.5-.8-1.9 L20 5.4 18.6 4 l-2.2 \
                 1.5-1.9-.8 L14 2z m2 6.5 a3.5 3.5 0 1 1 0 7 3.5 3.5 0 0 1 0-7 z"
            }
            Icon::Admin => {
                "M12 2 c3 2 6 2.8 9 3 0 8-2.5 13.5-9 17 C5.5 18.5 3 13 3 5 c3-.2 6-1 9-3z \
                 m-1.2 14 6.4-7-1.8-1.6-4.7 5.2-2.3-2.2-1.7 1.800 z"
            }
            Icon::Arrow => "M12 4 21 13.5 h-5.200 V20 H8.200 v-6.500 H3 z",
            Icon::More => {
                "M5 9.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5z \
                 M12 9.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5z \
                 M19 9.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5z"
            }
            Icon::Star => {
                "m12 2 3 6.6 7 .8-5.200 4.800 1.400 7L12 17.700 5.800 21.200l1.400-7L2 9.400l7-.8z"
            }
        }
    }

    /// Draws it into a square, maybe upside down. Colors depend on the
    /// height, from 0 to 1.
    pub(super) fn draw(
        self,
        canvas: &mut Canvas,
        at: (f32, f32),
        size: f32,
        is_turned: bool,
        color: impl Fn(f32) -> (Color, f32),
    ) {
        let zoom = size / 24.0;
        let outlines: Vec<Vec<(f32, f32)>> = outlines(self.path())
            .into_iter()
            .map(|line| {
                let place = |(x, y): (f32, f32)| {
                    let y = if is_turned { 24.0 - y } else { y };
                    (at.0 + x * zoom, at.1 + y * zoom)
                };
                line.into_iter().map(place).collect()
            })
            .collect();
        canvas.fill_outlines(&outlines, |_, y| color((y - at.1) / size));
    }
}

/// The numbers and letters of a path.
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn skip(&mut self) {
        while let [b' ' | b',' | b'\n', rest @ ..] = self.0 {
            self.0 = rest;
        }
    }
    fn letter(&mut self) -> Option<u8> {
        self.skip();
        match self.0 {
            [letter, rest @ ..] if letter.is_ascii_alphabetic() => {
                self.0 = rest;
                Some(*letter)
            }
            _ => None,
        }
    }
    /// "-.5.5" are two numbers.
    fn number(&mut self) -> Option<f32> {
        self.skip();
        let mut has_point = false;
        let length = self
            .0
            .iter()
            .enumerate()
            .take_while(|(index, byte)| match byte {
                b'-' => *index == 0,
                b'.' => !std::mem::replace(&mut has_point, true),
                byte => byte.is_ascii_digit(),
            })
            .count();
        let (number, rest) = self.0.split_at(length);
        self.0 = rest;
        std::str::from_utf8(number).ok()?.parse().ok()
    }
    /// The flags of arcs can stand without a space.
    fn flag(&mut self) -> bool {
        self.skip();
        let flag = self.0.first() == Some(&b'1');
        self.0 = self.0.get(1..).unwrap_or_default();
        flag
    }
}

/// Closed lines from point to point.
fn outlines(path: &str) -> Vec<Vec<(f32, f32)>> {
    const STEPS: usize = 12;
    let mut reader = Reader(path.as_bytes());
    let mut all: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut line: Vec<(f32, f32)> = Vec::new();
    let (mut at, mut start) = ((0.0, 0.0), (0.0, 0.0));
    let mut handle = None;
    let mut command = b'M';
    loop {
        match reader.letter() {
            Some(letter) => command = letter,
            None if reader.0.is_empty() => break,
            None => (),
        }
        let is_relative = command.is_ascii_lowercase();
        let base = if is_relative { at } else { (0.0, 0.0) };
        let mut point = || Some((base.0 + reader.number()?, base.1 + reader.number()?));
        let mut next_handle = None;
        let known = match command.to_ascii_uppercase() {
            b'M' => point().map(|to| {
                all.extend((!line.is_empty()).then(|| std::mem::take(&mut line)));
                (at, start) = (to, to);
                line.push(to);
                // More points after it are lines.
                command = if is_relative { b'l' } else { b'L' };
            }),
            b'L' => point().map(|to| {
                at = to;
                line.push(to);
            }),
            b'H' => reader.number().map(|x| {
                at.0 = base.0 + x;
                line.push(at);
            }),
            b'V' => reader.number().map(|y| {
                at.1 = base.1 + y;
                line.push(at);
            }),
            curve @ (b'C' | b'S') => (|| {
                let first = match (curve, handle) {
                    (b'C', _) => point()?,
                    (_, Some((x, y))) => (2.0 * at.0 - x, 2.0 * at.1 - y),
                    _ => at,
                };
                let (second, to) = (point()?, point()?);
                for step in 1..=STEPS {
                    let t = step as f32 / STEPS as f32;
                    let mix = |a: f32, b: f32, c: f32, d: f32| {
                        let u = 1.0 - t;
                        u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
                    };
                    line.push((
                        mix(at.0, first.0, second.0, to.0),
                        mix(at.1, first.1, second.1, to.1),
                    ));
                }
                next_handle = Some(second);
                at = to;
                Some(())
            })(),
            b'A' => (|| {
                let (rx, ry, _) = (reader.number()?, reader.number()?, reader.number()?);
                let (is_large, is_clockwise) = (reader.flag(), reader.flag());
                let to = (base.0 + reader.number()?, base.1 + reader.number()?);
                line.extend(arc(at, to, (rx, ry), is_large, is_clockwise));
                at = to;
                Some(())
            })(),
            // "Z", and what these paths don't have.
            _ => {
                at = start;
                all.extend((!line.is_empty()).then(|| std::mem::take(&mut line)));
                Some(())
            }
        };
        if known.is_none() {
            break;
        }
        handle = next_handle;
    }
    all.extend((!line.is_empty()).then_some(line));
    all
}

/// <https://www.w3.org/TR/SVG11/implnote.html#ArcConversionEndpointToCenter>,
/// for ellipses that aren't turned.
fn arc(
    from: (f32, f32),
    to: (f32, f32),
    (rx, ry): (f32, f32),
    is_large: bool,
    is_clockwise: bool,
) -> Vec<(f32, f32)> {
    let half = ((from.0 - to.0) / 2.0 / rx, (from.1 - to.1) / 2.0 / ry);
    let length = (half.0 * half.0 + half.1 * half.1).sqrt();
    // A radius that is too small grows until it fits.
    let grow = length.max(1.0);
    let half = (half.0 / grow, half.1 / grow);
    let (rx, ry) = (rx * grow, ry * grow);
    let square = half.0 * half.0 + half.1 * half.1;
    let side = if is_large == is_clockwise { -1.0 } else { 1.0 };
    let far = side * ((1.0 - square) / square.max(1e-9)).max(0.0).sqrt();
    let center = (far * half.1, -far * half.0);
    let begin = (half.1 - center.1).atan2(half.0 - center.0);
    let end = (-half.1 - center.1).atan2(-half.0 - center.0);
    let whole = 2.0 * std::f32::consts::PI;
    let turn = if is_clockwise {
        (end - begin).rem_euclid(whole)
    } else {
        -(begin - end).rem_euclid(whole)
    };
    let middle = (
        (from.0 + to.0) / 2.0 + center.0 * rx,
        (from.1 + to.1) / 2.0 + center.1 * ry,
    );
    let steps = (turn.abs() * 6.0).ceil().max(1.0) as usize;
    (1..=steps)
        .map(|step| {
            let angle = begin + turn * step as f32 / steps as f32;
            (middle.0 + rx * angle.cos(), middle.1 + ry * angle.sin())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_become_lines() {
        let square = vec![(1.0, 2.0), (3.0, 2.0), (3.0, 4.5), (1.0, 4.5)];
        assert_eq!(outlines("M1 2h2v2.5H1z"), [square.clone()]);
        assert_eq!(outlines("m1,2 2 0L3 4.5l-2 0z m0 0z")[0], square);
        // Half of a circle, in both directions.
        for (path, side) in [("M0 0A2 2 0 0 1 4 0z", -2.0), ("M0 0a2 2 0 004 0z", 2.0)] {
            let line = &outlines(path)[0];
            let far = line.iter().map(|point| point.1 / side).fold(0.0, f32::max);
            assert!((far - 1.0).abs() < 0.01, "{line:?}");
            assert!(line
                .iter()
                .all(|(x, y)| ((x - 2.0).hypot(*y) - 2.0).abs() < 0.01));
        }
    }

    #[test]
    fn icons_fill_a_part_of_their_square() {
        for icon in [
            Icon::Home,
            Icon::Person,
            Icon::Games,
            Icon::Trophy,
            Icon::Ranking,
            Icon::Friends,
            Icon::List,
            Icon::Posts,
            Icon::Bell,
            Icon::Statistics,
            Icon::Search,
            Icon::Settings,
            Icon::Admin,
            Icon::Arrow,
            Icon::More,
            Icon::Star,
        ] {
            let points = outlines(icon.path()).concat();
            assert!(points.len() > 6, "{icon:?}");
            for (x, y) in points {
                assert!(
                    (0.0..=24.0).contains(&x) && (0.0..=24.0).contains(&y),
                    "{icon:?}"
                );
            }
            let mut canvas = Canvas::new((24.0, 24.0), 1.0);
            icon.draw(&mut canvas, (0.0, 0.0), 24.0, false, |_| ([1.0; 3], 1.0));
            let ink: f32 = canvas.pixels.iter().map(|pixel| pixel[3]).sum();
            assert!((50.0..450.0).contains(&ink), "{icon:?} {ink}");
        }
    }
}
