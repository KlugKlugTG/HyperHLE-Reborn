/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Kiloo's service for high scores of friends, which Subway Surfers used
//! before 2014.
//!
//! The game gets its friends from Game Center, and then asks this service for
//! their scores. Only those that it knows are on the game's own list, and are
//! overtaken during a run. The identifiers of our Game Center mean nothing to
//! any server of Kiloo, so this answers from the achievement server.
//!
//! It isn't documented. This is what the game sends and accepts, and what the
//! public copies of its `SocialManager` class show, such as
//! <https://github.com/Lamb1145/SubwaySurf1_5_2>:
//!
//! - A request is a form. An answer is `<result>[name]value...</result>`.
//! - `/register2.php` gets `gcid`, `score`, `meters`, `games` and `rank` of the
//!   player, and gives these numbers with a `userid`.
//! - `/friends2.php` gets identifiers of Game Center in `gclist`, and gives a
//!   `friendslist` of `(userid;gcid;fbid;score;meters;games)`. Later versions
//!   also take a `rank`, but earlier ones accept nothing with more than six
//!   parts.
//! - `/scores2.php` gets `idlist`, and gives `scores` of
//!   `(userid;score;meters;games)`.
//! - Lists are like `(1;2);(3;4)`.
//! - Each answer has a `checksum` of its values. The game throws an exception
//!   if it's missing, and ignores the rest if it's wrong.
//!
//! Nobody has sent the distance and the number of runs to the achievement
//! server, so these are 0. The game only uses them to give a reward for each
//! run of a friend.

use super::players::{self, Place, Player};
use super::{sync, Provider, Score};
use crate::frameworks::game_kit::{gk_leaderboard, gk_player};
use sha1::{Digest, Sha1};

const HOST: &str = "hoodrunner.kiloo.com";
const LEADERBOARD: &str = "com.kiloo.subwaysurfers.ScoreLeaderboard";

/// What the values are followed by for the checksum. It's the same text in all
/// copies of the game.
const CHECKSUM_END: &str = "resxrctrv7tgv7gb8h9h9u0909kllfmolkjnhghgjjkhjghg";

/// Answers a request for this service. All others, and those that it can't
/// answer, get `None` and have to go to their servers. This may take a while.
pub fn answer(url: &str, body: &[u8]) -> Option<Vec<u8>> {
    let path = path_of(url)?;
    let form = read_form(body);
    if path == "/register2.php" && is_valid(&form) {
        keep_score(&form);
    }
    if !["/register2.php", "/friends2.php", "/scores2.php"].contains(&path) || !sync::is_signed_in()
    {
        return None;
    }
    let places = || match players::board(Provider::GameCenter, LEADERBOARD, "all") {
        Ok(board) => Some(board.places),
        Err(error) => {
            log!("The scores of friends aren't known: {error}");
            None
        }
    };
    let text = match path {
        "/register2.php" => registered(&form, &sync::account()?.user_name),
        "/friends2.php" => friends(&form, &places()?),
        _ => scores(&form, &places()?),
    };
    Some(format!("<result>{text}</result>").into_bytes())
}

/// Whether [answer] may have one for this address.
pub fn is_for(url: &str) -> bool {
    path_of(url).is_some()
}

/// Whether all values have arrived as the game sent them.
fn is_valid(form: &[(String, String)]) -> bool {
    let values = form.iter().filter(|(name, _)| name != "checksum");
    let values: String = values.map(|(_, value)| value.as_str()).collect();
    checksum(&values) == value_of(form, "checksum")
}

/// The game tells Game Center about a score when a run ends, but this service
/// about the best one at each start. So this gets what was reached before there
/// was anything to report it to.
fn keep_score(form: &[(String, String)]) {
    let best: i64 = value_of(form, "score").parse().unwrap_or(0);
    let game = super::current_game();
    let known =
        super::with_store(|store| store.scores(&game, Provider::GameCenter, LEADERBOARD, 0, 1));
    let Some(known) = known else {
        return;
    };
    if best > known.first().map_or(0, |entry| entry.value.as_i64()) {
        let leaderboard = gk_leaderboard::reported(LEADERBOARD.to_string());
        super::report_score(Provider::GameCenter, &leaderboard, Score::Int(best), "", 0);
    }
}

fn checksum(values: &str) -> String {
    let digest = Sha1::digest(format!("{values}{CHECKSUM_END}"));
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn list(name: &str, entries: impl Iterator<Item = String>) -> String {
    let entries = entries.collect::<Vec<_>>().join(";");
    format!("[{name}]{entries}[checksum]{}", checksum(&entries))
}

fn path_of(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("http://")?.strip_prefix(HOST)?;
    rest.starts_with('/')
        .then(|| rest.split(['?', '#']).next().unwrap_or_default())
}

/// <https://url.spec.whatwg.org/#urlencoded-parsing>
fn read_form(body: &[u8]) -> Vec<(String, String)> {
    let decode = |text: &[u8]| {
        let mut bytes = Vec::new();
        let mut at = 0;
        while at < text.len() {
            let code = text.get(at + 1..at + 3);
            let code = code.and_then(|code| std::str::from_utf8(code).ok());
            let code = code.and_then(|code| u8::from_str_radix(code, 16).ok());
            match (text[at], code) {
                (b'%', Some(code)) => {
                    bytes.push(code);
                    at += 2;
                }
                (b'+', _) => bytes.push(b' '),
                (byte, _) => bytes.push(byte),
            }
            at += 1;
        }
        String::from_utf8_lossy(&bytes).into_owned()
    };
    body.split(|&byte| byte == b'&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let mut parts = pair.splitn(2, |&byte| byte == b'=');
            let mut part = || decode(parts.next().unwrap_or_default());
            (part(), part())
        })
        .collect()
}

fn value_of<'a>(form: &'a [(String, String)], name: &str) -> &'a str {
    let found = form.iter().find(|(key, _)| key == name);
    found.map_or("", |(_, value)| value)
}

/// The service gave its users numbers. These have to be the same each time,
/// because the game saves them.
fn user_id(name: &str) -> u32 {
    // <https://www.rfc-editor.org/rfc/rfc9923.html> (FNV-1a)
    let hash = name.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    (hash & 0x7fff_ffff).max(1)
}

fn registered(form: &[(String, String)], user_name: &str) -> String {
    let mut values = user_id(&user_name.to_lowercase()).to_string();
    let mut text = format!("[userid]{values}");
    for name in ["score", "meters", "games", "rank"] {
        let value: i32 = value_of(form, name).parse().unwrap_or(0);
        text.push_str(&format!("[{name}]{value}"));
        values.push_str(&value.to_string());
    }
    format!("{text}[checksum]{}", checksum(&values))
}

/// The others, with scores as the game can read them.
fn others(places: &[Place]) -> impl Iterator<Item = (&Player, i32)> {
    places.iter().filter_map(|place| {
        let score = place.value.clamp(0, i64::from(i32::MAX)) as i32;
        Some((place.player.as_ref()?, score))
    })
}

/// The game looks up each one that it gets in its list of Game Center, so
/// nobody else may be in the answer.
fn friends(form: &[(String, String)], places: &[Place]) -> String {
    let asked: Vec<&str> = identifiers(value_of(form, "gclist")).collect();
    let friends = others(places).filter_map(|(player, score)| {
        let identifier = gk_player::identifier(&Some(player.clone()));
        let number = user_id(&player.id);
        asked
            .contains(&identifier.as_str())
            .then(|| format!("({number};{identifier};;{score};0;0)"))
    });
    list("friendslist", friends)
}

fn scores(form: &[(String, String)], places: &[Place]) -> String {
    let asked: Vec<&str> = identifiers(value_of(form, "idlist")).collect();
    let scores = others(places).filter_map(|(player, score)| {
        let number = user_id(&player.id).to_string();
        asked
            .contains(&number.as_str())
            .then(|| format!("({number};{score};0;0)"))
    });
    list("scores", scores)
}

fn identifiers(list: &str) -> impl Iterator<Item = &str> {
    list.split([',', ';', '(', ')'])
        .map(str::trim)
        .filter(|identifier| !identifier.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(name: &str, value: i64) -> Place {
        let player = Player {
            id: format!("id-{name}"),
            name: name.to_string(),
            avatar: None,
        };
        Place {
            player: Some(player),
            value,
            at: 0,
            rank: 0,
        }
    }

    /// What version 1.4.0 sent when it started.
    #[test]
    fn checksums_are_those_of_the_game() {
        let sent = concat!(
            "aa82a229fb4def3ceec3cbd64f5dd5191357512197", // identifier
            "1.4.0",
            "GKLocalPlayer:touchHLE",
            "0000", // score, meters, games and rank
        );
        assert_eq!(checksum(sent), "e512a54d178adbb067ea5043be0a9eabf0dd0c6f");
    }

    #[test]
    fn changed_numbers_are_noticed() {
        let sent = "identifier=aa82a229fb4def3ceec3cbd64f5dd5191357512197\
            &checksum=e512a54d178adbb067ea5043be0a9eabf0dd0c6f&version=1.4.0\
            &gcid=GKLocalPlayer%3atouchHLE&fbid=&devicetoken=&score=0&meters=0\
            &games=0&rank=0";
        assert!(is_valid(&read_form(sent.as_bytes())));
        let changed = sent.replace("&score=0", "&score=9");
        assert!(!is_valid(&read_form(changed.as_bytes())));
    }

    #[test]
    fn only_this_service_is_answered() {
        for (url, path) in [
            (
                "http://hoodrunner.kiloo.com/friends2.php?android",
                Some("/friends2.php"),
            ),
            ("http://hoodrunner.kiloo.com", None),
            ("http://hoodrunner.kiloo.com.example.org/friends2.php", None),
            ("http://graph.facebook.com/friends2.php", None),
        ] {
            assert_eq!(path_of(url), path, "{url}");
        }
    }

    #[test]
    fn registration_gives_back_the_numbers() {
        let form = read_form(b"gcid=GKLocalPlayer%3atouchHLE&score=120&meters=3&games=2&rank=x");
        assert_eq!(value_of(&form, "gcid"), "GKLocalPlayer:touchHLE");
        let number = user_id("nekono");
        let expected = format!("[userid]{number}[score]120[meters]3[games]2[rank]0");
        let expected = format!(
            "{expected}[checksum]{}",
            checksum(&format!("{number}120320"))
        );
        assert_eq!(registered(&form, "Nekono"), expected);
    }

    #[test]
    fn only_friends_that_the_game_knows_are_sent() {
        let mine = Place {
            player: None,
            ..place("", 50)
        };
        let places = [place("ann", 900), mine, place("bob", i64::MAX)];
        let form = read_form(b"fblist=&gclist=G%3Aid-bob%3BG%3Aid-eve");
        let bob = user_id("id-bob");
        let entries = format!("({bob};G:id-bob;;2147483647;0;0)");
        let expected = format!("[friendslist]{entries}[checksum]{}", checksum(&entries));
        assert_eq!(friends(&form, &places), expected);

        let ann = user_id("id-ann");
        let form = read_form(format!("idlist={ann};{bob}").as_bytes());
        let entries = format!("({ann};900;0;0);({bob};2147483647;0;0)");
        let expected = format!("[scores]{entries}[checksum]{}", checksum(&entries));
        assert_eq!(scores(&form, &places), expected);
    }
}
