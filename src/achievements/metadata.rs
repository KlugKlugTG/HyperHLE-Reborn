/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Titles, points and so on of achievements.
//!
//! They were mostly on the servers of the services. There are two sources:
//! games with OpenFeint contain a copy, and the community's database (see
//! `achievement-database/` in the repository). That one is built in, and a
//! server can send newer files.

use super::store::{self, Store};
use super::{Definition, LeaderboardDefinition, Provider, Source};
use crate::fs::GuestPath;
use crate::Environment;
use quick_xml::events::Event;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;

/// "openfeint_offline_config.xml", which developers downloaded from OpenFeint
/// and added to their game, "so that it works offline".
/// Examples: <https://github.com/alexiob/Be2/blob/HEAD/Resources/openfeint_offline_config.xml>,
/// <https://github.com/mgrebenets/the-eggs-ios/blob/HEAD/openfeint_offline_config.xml>
const OPENFEINT_FILE: &str = "openfeint_offline_config.xml";

type Definitions = (Vec<Definition>, Vec<LeaderboardDefinition>);

/// The definitions inside the game, if it has any.
pub fn from_bundle(env: &Environment) -> Option<Definitions> {
    let path = env.bundle.bundle_path().join(OPENFEINT_FILE);
    let path: &GuestPath = path.as_ref();
    let bytes = env.fs.read(path).ok()?;
    let definitions = parse_openfeint(&String::from_utf8_lossy(&bytes));
    log!(
        "Achievements: the game defines {} achievements and {} leaderboards for OpenFeint.",
        definitions.0.len(),
        definitions.1.len()
    );
    Some(definitions)
}

/// The names of elements are written with "_" or, by older versions, "-".
fn parse_openfeint(xml: &str) -> Definitions {
    let mut result = Definitions::default();
    let mut reader = quick_xml::Reader::from_str(xml);
    // Inside of <achievement> or <leaderboard>.
    let mut item: Option<(String, HashMap<String, String>)> = None;
    let mut field = String::new();
    let mut text = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) => {
                let name = String::from_utf8_lossy(start.name().as_ref()).replace('-', "_");
                if name == "achievement" || name == "leaderboard" {
                    item = Some((name, HashMap::new()));
                } else {
                    field = name;
                }
                text.clear();
            }
            Ok(Event::Text(part)) => {
                if let Ok(part) = part.decode() {
                    text.push_str(&part);
                }
            }
            Ok(Event::CData(part)) => text.push_str(&String::from_utf8_lossy(&part)),
            Ok(Event::GeneralRef(entity)) => {
                if let Ok(Some(character)) = entity.resolve_char_ref() {
                    text.push(character);
                } else if let Ok(name) = entity.decode() {
                    text.push_str(
                        quick_xml::escape::resolve_predefined_entity(&name).unwrap_or(""),
                    );
                }
            }
            Ok(Event::End(end)) => {
                let name = String::from_utf8_lossy(end.name().as_ref()).replace('-', "_");
                match &mut item {
                    Some((kind, fields)) if *kind == name => {
                        add_openfeint(&mut result, kind, fields);
                        item = None;
                    }
                    Some((_, fields)) if name == field => {
                        fields.insert(std::mem::take(&mut field), text.trim().to_string());
                    }
                    _ => (),
                }
                text.clear();
            }
            Ok(Event::Eof) => return result,
            Ok(_) => (),
            Err(error) => {
                log!("Achievements: {OPENFEINT_FILE} has an error: {error}");
                return result;
            }
        }
    }
}

fn add_openfeint(result: &mut Definitions, kind: &str, fields: &HashMap<String, String>) {
    let get = |name: &str| fields.get(name).cloned().unwrap_or_default();
    let id = get("id");
    if id.is_empty() {
        return;
    }
    let position = get("position").parse().unwrap_or(0);
    if kind == "achievement" {
        let mut definition = Definition::new(&id, &get("title"), Source::Bundle);
        definition.locked_text = get("description");
        definition.unlocked_text = definition.locked_text.clone();
        definition.points = get("gamerscore").parse().unwrap_or(0);
        definition.hidden = matches!(get("is_secret").as_str(), "true" | "1");
        definition.position = position;
        definition.first_version = get("start_version");
        definition.last_version = get("end_version");
        result.0.push(definition);
    } else {
        result.1.push(LeaderboardDefinition {
            id,
            title: get("name"),
            lowest_first: get("descending_sort_order") == "false",
            position,
            source: Source::Bundle,
        });
    }
}

/// The community's database at the time of the build: bundle identifiers and
/// files.
const BUILT_IN: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/achievement_database.rs"));

/// Where newer files from the community's database are kept.
fn file(game: &str) -> Option<PathBuf> {
    // It's a part of a path, and comes from the game.
    let is_safe = game
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    (is_safe && !game.is_empty() && !game.starts_with('.')).then(|| {
        crate::paths::user_data_base_path()
            .join(crate::paths::ACHIEVEMENT_DATA_DIR)
            .join(format!("{game}.json"))
    })
}

/// Adds the definitions from the community's database, if there is a file for
/// the game.
pub fn install(store: &mut Store, game: &str) -> store::Result<()> {
    let built_in = BUILT_IN.iter().find(|(name, _)| *name == game);
    let saved = file(game).and_then(|path| std::fs::read_to_string(path).ok());
    for text in built_in
        .map(|(_, text)| *text)
        .into_iter()
        .chain(saved.as_deref())
    {
        match parse(game, text) {
            Ok(providers) => {
                for (provider, (achievements, leaderboards)) in providers {
                    store.define(game, provider, &achievements)?;
                    store.define_leaderboards(game, provider, &leaderboards)?;
                }
            }
            Err(error) => log!("Achievements: the metadata of {game} can't be used: {error}"),
        }
    }
    Ok(())
}

/// Keeps a file from the community's database, if it is valid.
pub fn save(game: &str, text: &str) -> Result<(), String> {
    parse(game, text)?;
    let path = file(game).ok_or("unusual bundle identifier")?;
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| e.to_string())
}

/// See `achievement-database/schema.json` for the format.
fn parse(game: &str, text: &str) -> Result<Vec<(Provider, Definitions)>, String> {
    let json: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if json["schema"] != 1 {
        return Err("unknown schema version".to_string());
    }
    if json["game"] != game {
        return Err("it's for another game".to_string());
    }
    let string = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let empty = Vec::new();
    let mut result = Vec::new();
    for (key, service) in json["services"].as_object().ok_or("no services")? {
        // A newer database may have services that this version doesn't know.
        let Some(provider) = Provider::from_key(key) else {
            continue;
        };
        let mut definitions = Definitions::default();
        let achievements = service["achievements"].as_array().unwrap_or(&empty);
        for (index, entry) in achievements.iter().enumerate() {
            let id = entry["id"].as_str().ok_or("achievement without id")?;
            let title = entry["title"].as_str().ok_or("achievement without title")?;
            definitions.0.push(Definition {
                locked_text: string(&entry["locked_text"]),
                unlocked_text: string(&entry["unlocked_text"]),
                points: entry["points"].as_i64().unwrap_or(0),
                hidden: entry["hidden"].as_bool().unwrap_or(false),
                category: string(&entry["category"]),
                stages: entry["stages"].as_i64().unwrap_or(1).max(1),
                position: index as i64,
                first_version: string(&entry["first_version"]),
                last_version: string(&entry["last_version"]),
                localized: match &entry["localized"] {
                    Value::Object(texts) => serde_json::to_string(texts).unwrap(),
                    _ => "{}".to_string(),
                },
                ..Definition::new(id, title, Source::Database)
            });
        }
        let leaderboards = service["leaderboards"].as_array().unwrap_or(&empty);
        for (index, entry) in leaderboards.iter().enumerate() {
            definitions.1.push(LeaderboardDefinition {
                id: entry["id"]
                    .as_str()
                    .ok_or("leaderboard without id")?
                    .to_string(),
                title: string(&entry["title"]),
                lowest_first: entry["lowest_first"].as_bool().unwrap_or(false),
                position: index as i64,
                source: Source::Database,
            });
        }
        result.push((provider, definitions));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_openfeint_file() {
        let (achievements, leaderboards) = parse_openfeint(
            "<resources><game_profile_page_info><id>1</id><name>Game</name>
             </game_profile_page_info><offline><leaderboards><leaderboard>
             <id>332743</id><name>Fast &amp; Best</name><score nil=\"true\"></score>
             <descending_sort_order>false</descending_sort_order></leaderboard>
             </leaderboards><achievements><achievement><id>7</id>
             <title>First</title><gamerscore>25</gamerscore><is-secret>true</is-secret>
             <description>It&#39;s easy</description><position>3</position>
             </achievement></achievements></offline></resources>",
        );
        assert_eq!(leaderboards.len(), 1);
        assert_eq!(leaderboards[0].title, "Fast & Best");
        assert!(leaderboards[0].lowest_first);
        assert_eq!(achievements.len(), 1);
        let first = &achievements[0];
        assert_eq!((first.id.as_str(), first.title.as_str()), ("7", "First"));
        assert_eq!((first.points, first.hidden, first.position), (25, true, 3));
        assert_eq!(first.locked_text, "It's easy");
        // Broken files don't stop the game.
        assert_eq!(parse_openfeint("<a><b></a>").0.len(), 0);
    }

    #[test]
    fn reads_the_example_of_the_database() {
        let text = include_str!("../../achievement-database/games/com.yourcompany.TestApp.json");
        let services = parse("com.yourcompany.TestApp", text).unwrap();
        let (provider, (achievements, leaderboards)) = &services[0];
        assert_eq!(*provider, Provider::GameCenter);
        assert!(!achievements.is_empty() && !leaderboards.is_empty());
        assert!(parse("another.game", text).is_err());
        assert!(file("../x").is_none());
        assert!(file("a/b").is_none());
    }

    #[test]
    fn the_built_in_database_is_valid() {
        assert!(BUILT_IN
            .iter()
            .any(|(game, _)| *game == "com.yourcompany.TestApp"));
        for (game, text) in BUILT_IN {
            assert!(!parse(game, text).unwrap().is_empty(), "{game}");
        }
    }
}
