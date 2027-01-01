/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The other players of a game: who they are, and what they have reached.
//!
//! Games show them on their own screens. Everything here comes from the
//! achievement server, so there is nobody without an account. All of these
//! functions may take a while, and aren't for the thread of the game.

use super::dashboard;
use super::sync::{self, Error};
use super::{current_game, Provider};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How many places the server sends at once.
const PAGE: usize = 30;
/// "The maximum number of scores that can be requested is 100."
/// <https://developer.apple.com/documentation/gamekit/gkleaderboard/range>
pub const MOST: usize = 100;
/// A game can have a leaderboard for each of its levels. Who plays it is known
/// after the first few.
const MOST_BOARDS: usize = 6;
/// Games ask again each time that a screen opens.
const FRESH: Duration = Duration::from_secs(30);
/// The side of a square portrait. Games make textures of them, and those need
/// a power of two on old devices.
const PORTRAIT: u32 = 128;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Player {
    /// Never changes, unlike the name.
    pub id: String,
    pub name: String,
    /// The number of their picture, if they have one.
    pub avatar: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// `None` is the player of this device.
    pub player: Option<Player>,
    pub value: i64,
    pub at: i64,
    pub rank: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    pub lowest_first: bool,
    /// How many have a score, also those that aren't in `places`.
    pub total: usize,
    /// From the best on.
    pub places: Vec<Place>,
}

impl Board {
    fn is_better(&self, a: i64, b: i64) -> bool {
        if self.lowest_first {
            a < b
        } else {
            a > b
        }
    }

    pub fn mine(&self) -> Option<&Place> {
        self.places.iter().find(|place| place.player.is_none())
    }

    /// Puts in the best score on this device. The server may not have it yet,
    /// or there is no connection to it.
    pub fn add_mine(&mut self, value: i64, at: i64) {
        match self.places.iter().position(|place| place.player.is_none()) {
            Some(old) if !self.is_better(value, self.places[old].value) => return,
            Some(old) => drop(self.places.remove(old)),
            None => self.total += 1,
        }
        let index = self
            .places
            .iter()
            .position(|place| self.is_better(value, place.value))
            .unwrap_or(self.places.len());
        let mine = Place {
            player: None,
            value,
            at,
            rank: 0,
        };
        self.places.insert(index, mine);
        self.total = self.total.max(self.places.len());
        // Equal scores share a place.
        for index in 0..self.places.len() {
            self.places[index].rank = match index.checked_sub(1) {
                Some(above) if self.places[above].value == self.places[index].value => {
                    self.places[above].rank
                }
                _ => index as i64 + 1,
            };
        }
    }
}

static BOARDS: Mutex<Option<HashMap<String, (Instant, Board)>>> = Mutex::new(None);

/// The best scores of all players, as many as Game Center would give.
pub fn board(provider: Provider, id: &str, period: &str) -> Result<Board, Error> {
    let game = current_game();
    let account = sync::account().ok_or(Error::SignedOut)?;
    let path = dashboard::leaderboard_path(&game, provider, id, period);
    let key = format!("{}:{path}", account.user_name);
    let boards = || BOARDS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, board)) = boards().get_or_insert_default().get(&key) {
        if at.elapsed() < FRESH {
            return Ok(board.clone());
        }
    }
    let mut board = Board::default();
    for page in 0..MOST.div_ceil(PAGE) {
        let answer = match sync::ask("GET", &format!("{path}&page={page}"), None) {
            // Nobody has sent a score for it.
            Err(Error::Refused { code, .. }) if code == "not_found" => break,
            answer => answer?,
        };
        let count = read_page(&mut board, &answer, &account.user_name);
        if count < PAGE {
            break;
        }
    }
    board.places.truncate(MOST);
    boards()
        .get_or_insert_default()
        .insert(key, (Instant::now(), board.clone()));
    Ok(board)
}

/// Adds what the server sent, and returns how many places that were.
fn read_page(board: &mut Board, answer: &Value, me: &str) -> usize {
    board.lowest_first = match &answer["lowest_first"] {
        Value::Bool(value) => *value,
        value => value.as_i64() == Some(1),
    };
    board.total = answer["total"].as_u64().unwrap_or(0) as usize;
    let places = answer["scores"].as_array().map_or(&[][..], Vec::as_slice);
    for place in places {
        // It's a text, because not all numbers would survive JSON.
        let text = place["value"].as_str().unwrap_or_default();
        let whole = text.parse::<i64>().ok();
        let value = whole.or_else(|| text.parse::<f64>().ok().map(|value| value as i64));
        let (Some(value), Some(player)) = (value, read_player(&place["player"])) else {
            continue;
        };
        board.places.push(Place {
            player: (!player.name.eq_ignore_ascii_case(me)).then_some(player),
            value,
            at: place["at"].as_i64().unwrap_or(0),
            rank: place["rank"].as_i64().unwrap_or(0),
        });
    }
    places.len()
}

fn read_player(card: &Value) -> Option<Player> {
    Some(Player {
        id: card["id"].as_str()?.to_string(),
        name: card["username"].as_str()?.to_string(),
        avatar: card["avatar"].as_str().map(ToString::to_string),
    })
}

/// Everybody else who has a score in this game.
pub fn all(provider: Provider) -> Result<Vec<Player>, Error> {
    if !sync::is_signed_in() {
        return Err(Error::SignedOut);
    }
    let game = current_game();
    let path = format!("/v1/games/{}", dashboard::escape(&game));
    let answer = match sync::ask("GET", &path, None) {
        Err(Error::Refused { code, .. }) if code == "not_found" => return Ok(Vec::new()),
        answer => answer?,
    };
    let boards = answer["leaderboards"].as_array();
    let boards = boards
        .into_iter()
        .flatten()
        .filter(|board| board["provider"] == provider.key())
        .filter_map(|board| board["id"].as_str())
        .take(MOST_BOARDS);
    let mut players: Vec<Player> = Vec::new();
    for id in boards {
        for player in board(provider, id, "all")?
            .places
            .into_iter()
            .filter_map(|place| place.player)
        {
            if !players.iter().any(|known| known.id == player.id) {
                players.push(player);
            }
        }
    }
    players.truncate(MOST);
    Ok(players)
}

/// Finds a player by their number.
pub fn find(id: &str) -> Result<Player, Error> {
    let path = format!("/v1/players/{}", dashboard::escape(id));
    let answer = sync::ask("GET", &path, None)?;
    read_player(&answer).ok_or_else(|| Error::Offline("This isn't a player".to_string()))
}

/// The player of this device, as the others see them.
pub fn me() -> Option<Player> {
    find(&sync::account()?.user_name).ok()
}

/// The picture of a player. Like in Game Center, those without one have the
/// first letter of their name.
///
/// It is as wide as high, and RGBA with premultiplied alpha, for
/// [crate::image::Image::from_pixels].
pub fn portrait(player: &Player) -> (u32, Vec<u8>) {
    let picture = dashboard::portrait(&player.name, player.avatar.as_deref(), PORTRAIT);
    let premultiplied = picture.pixels.chunks_exact(4).flat_map(|pixel| {
        let alpha = u32::from(pixel[3]);
        let part = |value: u8| ((u32::from(value) * alpha + 127) / 255) as u8;
        [part(pixel[0]), part(pixel[1]), part(pixel[2]), pixel[3]]
    });
    (picture.width, premultiplied.collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn board_of(scores: &[(&str, &str)], lowest_first: i64) -> Board {
        let scores: Vec<Value> = scores
            .iter()
            .enumerate()
            .map(|(index, (name, value))| {
                json!({ "value": value, "at": 5, "rank": index + 1,
                        "player": { "id": format!("id-{name}"), "username": name,
                                    "avatar": null } })
            })
            .collect();
        let answer = json!({ "lowest_first": lowest_first, "total": scores.len(),
                             "scores": scores });
        let mut board = Board::default();
        assert_eq!(read_page(&mut board, &answer, "Me"), scores.len());
        board
    }
    fn ranks(board: &Board) -> Vec<(Option<&str>, i64, i64)> {
        let places = board.places.iter();
        places
            .map(|place| {
                let player = place.player.as_ref().map(|player| player.name.as_str());
                (player, place.value, place.rank)
            })
            .collect()
    }

    #[test]
    fn a_new_score_goes_between_the_others() {
        let mut board = board_of(&[("Ann", "900"), ("Bob", "500"), ("me", "40")], 0);
        assert_eq!(board.mine().map(|place| place.value), Some(40));
        // The server already knows a better one than this.
        board.add_mine(30, 6);
        assert_eq!(board.mine().map(|place| place.value), Some(40));
        board.add_mine(500, 6);
        let expected = [(Some("Ann"), 900, 1), (Some("Bob"), 500, 2), (None, 500, 2)];
        assert_eq!(ranks(&board), expected);
        assert_eq!(board.total, 3);
    }

    #[test]
    fn the_lowest_can_be_the_best() {
        let mut board = board_of(&[("Ann", "12"), ("Bob", "30")], 1);
        board.add_mine(20, 6);
        let expected = [(Some("Ann"), 12, 1), (None, 20, 2), (Some("Bob"), 30, 3)];
        assert_eq!(ranks(&board), expected);
        assert_eq!(board.total, 3);
    }

    #[test]
    fn without_a_server_there_is_the_local_player() {
        let mut board = Board::default();
        board.add_mine(7, 6);
        assert_eq!(ranks(&board), [(None, 7, 1)]);
        assert_eq!(board.total, 1);
    }

    #[test]
    fn large_scores_stay_exact() {
        let board = board_of(&[("Ann", "9007199254740993"), ("Bob", "12.0")], 0);
        let values: Vec<i64> = board.places.iter().map(|place| place.value).collect();
        assert_eq!(values, [9_007_199_254_740_993, 12]);
    }
}
