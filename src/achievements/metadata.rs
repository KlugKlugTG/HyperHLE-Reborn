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

/// The names of games in the community's database that have no file there.
/// Under its icon, a game often has only a short form.
pub fn game_name(game: &str) -> Option<&'static str> {
    static NAMES: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();
    let names = NAMES.get_or_init(|| {
        serde_json::from_str(include_str!("../../achievement-database/names.json")).unwrap()
    });
    names.get(game).map(String::as_str)
}

/// Something to read for an achievement or a leaderboard without a title. The
/// services only told titles to the game, but most identifiers have words.
pub fn readable(id: &str) -> String {
    // "com.example.game.first_win", or "com.example.game.level.05"
    let mut start = id.len();
    for (at, _) in id.rmatch_indices('.').chain([(0, "")]) {
        start = if at == 0 { 0 } else { at + 1 };
        if id[start..].contains(char::is_alphabetic) {
            break;
        }
    }
    let part = &id[start..];
    let mut words: Vec<String> = Vec::new();
    for piece in part.split(|c: char| !c.is_alphanumeric()) {
        let mut word = String::new();
        let mut letters = piece.chars().peekable();
        while let Some(letter) = letters.next() {
            let before = word.chars().last();
            let is_last = letters.peek().is_none();
            let next_is_small = letters.peek().is_some_and(|next| next.is_lowercase());
            let is_new = before.is_some_and(|before| {
                // "goodEye", "ABird" and "coins1000"
                (before.is_lowercase() && letter.is_uppercase() && !is_last)
                    || (before.is_uppercase() && letter.is_uppercase() && next_is_small)
                    || (before.is_alphabetic() && letter.is_ascii_digit())
            });
            if is_new {
                words.push(std::mem::take(&mut word));
            }
            word.push(letter);
        }
        if !word.is_empty() {
            words.push(word);
        }
    }
    // These say what it is, and that is known.
    const KINDS: &[&str] = &["achievement", "achievements", "ach", "leaderboard", "lb"];
    let is_kind = |word: &String| KINDS.contains(&word.to_lowercase().as_str());
    let is_word = |word: &String| word.contains(char::is_alphabetic);
    if words.iter().any(|word| is_word(word) && !is_kind(word)) {
        words.retain(|word| !is_kind(word));
    }
    let mut text = words.join(" ");
    // "THINK_INSIDE_THE_BOX"
    if words.len() > 1 && !text.contains(char::is_lowercase) {
        text = text.to_lowercase();
    }
    if !text.chars().any(char::is_alphabetic) {
        return format!("#{id}");
    }
    let mut letters = text.chars();
    let first = letters.next().unwrap();
    first.to_uppercase().chain(letters).collect()
}

/// The title, or what can be read instead.
pub fn title_or_id(title: &str, id: &str) -> String {
    match title {
        "" => readable(id),
        title => title.to_string(),
    }
}

/// Files that can have the titles aren't larger.
const MOST_BYTES: usize = 2 * 1024 * 1024;

/// Many games have a list of their achievements for a page of their own, for
/// example <https://github.com/mariotaku/FruitNinja>. There is no common
/// format, but the entries have the identifier and the title side by side.
/// They are only used for what the game reports with that identifier.
pub fn titles_in_files(env: &Environment) -> HashMap<String, Definition> {
    let mut titles = HashMap::new();
    let bundle = env.bundle.bundle_path();
    let Ok(mut files) = env.fs.enumerate_recursive(&bundle) else {
        return titles;
    };
    // The game's own language comes before translations.
    files.sort_by_key(|path| (path.as_str().contains(".lproj/"), path.as_str().to_string()));
    for path in files {
        let name = path.as_str().rsplit('/').next().unwrap().to_lowercase();
        let is_other = path.as_str().contains(".lproj/") && !path.as_str().contains("/en.lproj/");
        if !name.contains("achiev") || is_other {
            continue;
        }
        let is_known = [".plist", ".json", ".xml"]
            .iter()
            .any(|end| name.ends_with(end));
        if !is_known || !env.fs.is_file(&path) {
            continue;
        }
        let Ok(bytes) = env.fs.read(&path) else {
            continue;
        };
        if bytes.len() <= MOST_BYTES {
            find_titles(&bytes, &mut titles);
        }
    }
    if !titles.is_empty() {
        log!(
            "Achievements: the game's files have {} titles.",
            titles.len()
        );
    }
    titles
}

fn find_titles(bytes: &[u8], titles: &mut HashMap<String, Definition>) {
    if let Ok(value) = plist::Value::from_reader(std::io::Cursor::new(bytes)) {
        if let Ok(value) = serde_json::to_value(&value) {
            return find_in_value(None, &value, titles);
        }
    }
    if let Ok(value) = serde_json::from_slice::<Value>(bytes) {
        return find_in_value(None, &value, titles);
    }
    let text = String::from_utf8_lossy(bytes);
    let mut reader = quick_xml::Reader::from_str(&text);
    loop {
        match reader.read_event() {
            Ok(Event::Start(element) | Event::Empty(element)) => {
                let fields: Vec<(String, String)> = element
                    .attributes()
                    .flatten()
                    .filter_map(|attribute| {
                        let name = String::from_utf8_lossy(attribute.key.as_ref()).into_owned();
                        Some((name, attribute.unescape_value().ok()?.into_owned()))
                    })
                    .collect();
                add_title(None, &fields, titles);
            }
            Ok(Event::Eof) | Err(_) => return,
            Ok(_) => (),
        }
    }
}

fn find_in_value(key: Option<&str>, value: &Value, titles: &mut HashMap<String, Definition>) {
    match value {
        Value::Array(entries) => {
            for entry in entries {
                find_in_value(None, entry, titles);
            }
        }
        Value::Object(entries) => {
            let fields: Vec<(String, String)> = entries
                .iter()
                .filter_map(|(name, value)| {
                    let text = match value {
                        Value::String(text) => text.clone(),
                        Value::Number(number) => number.to_string(),
                        _ => return None,
                    };
                    Some((name.clone(), text))
                })
                .collect();
            add_title(key, &fields, titles);
            for (name, value) in entries {
                find_in_value(Some(name), value, titles);
            }
        }
        _ => (),
    }
}

/// `key` is the name of the entry itself, which can also be the identifier.
fn add_title(
    key: Option<&str>,
    fields: &[(String, String)],
    titles: &mut HashMap<String, Definition>,
) {
    let get = |names: &[&str]| {
        names.iter().find_map(|name| {
            let field = fields
                .iter()
                .find(|(field, _)| field.to_lowercase().replace(['_', '-'], "") == *name);
            field
                .map(|(_, text)| text.trim())
                .filter(|text| !text.is_empty())
        })
    };
    // Not the name of a picture, or of a text that is elsewhere.
    let is_text = |text: &&str| {
        text.len() <= 200
            && text.chars().any(char::is_alphabetic)
            && !text.contains('_')
            && !text.contains(".png")
    };
    let title = [
        "title",
        "achievementtitle",
        "displayname",
        "achievementname",
        "name",
    ]
    .iter()
    .find_map(|name| get(&[name]).filter(is_text));
    let Some(title) = title else {
        return;
    };
    let both = get(&["description", "desc"]).filter(is_text);
    let locked = get(&[
        "unachieveddescription",
        "preearneddescription",
        "lockeddescription",
    ]);
    let unlocked = get(&[
        "achieveddescription",
        "earneddescription",
        "unlockeddescription",
    ]);
    let text = |own: Option<&str>| own.filter(is_text).or(both).unwrap_or_default().to_string();
    let ids = [
        "id",
        "identifier",
        "achievementid",
        "achievementidentifier",
        "gamecenterid",
        "gcid",
        "openfeintid",
        "ofid",
        "crystalid",
    ];
    for id in ids.iter().filter_map(|name| get(&[name])).chain(key) {
        titles.entry(id.to_string()).or_insert_with(|| Definition {
            locked_text: text(locked),
            unlocked_text: text(unlocked),
            // Points aren't always the service's, so they stay unknown.
            ..Definition::new(id, title, Source::Bundle)
        });
    }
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
    fn finds_titles_in_files_of_games() {
        let find = |text: &str| {
            let mut titles = HashMap::new();
            find_titles(text.as_bytes(), &mut titles);
            titles
        };
        let titles = find(
            "<?xml version=\"1.0\"?><list version=\"1\"><achievement type=\"SCORE\"
             name=\"FRUIT &amp; NINJA\" id=\"261454\" score=\"10\"/>
             <achievement name=\"icon_1.png\" id=\"2\"/></list>",
        );
        assert_eq!(titles["261454"].title, "FRUIT & NINJA");
        assert_eq!(titles.len(), 1);
        let titles = find(
            "<plist version=\"1.0\"><dict><key>g.one</key><dict><key>title</key>
             <string>One</string><key>achievedDescription</key><string>Did it</string>
             <key>unachievedDescription</key><string>Do it</string></dict></dict></plist>",
        );
        let one = &titles["g.one"];
        assert_eq!((one.title.as_str(), one.points), ("One", 0));
        assert_eq!(
            (one.locked_text.as_str(), one.unlocked_text.as_str()),
            ("Do it", "Did it")
        );
        let titles = find(r#"{"all": [{"gc_id": "a", "of-id": 7, "name": "A", "desc": "B"}]}"#);
        assert_eq!(
            (titles["a"].title.as_str(), titles["7"].locked_text.as_str()),
            ("A", "B")
        );
        assert!(find("not a list").is_empty());
    }

    #[test]
    fn identifiers_become_readable() {
        for (id, text) in [
            ("OverwhelmingPower", "Overwhelming Power"),
            ("Simon_says_jump", "Simon says jump"),
            ("ItsABird", "Its A Bird"),
            ("coins1000", "Coins 1000"),
            ("com.example.game.first-win", "First win"),
            ("com.example.achievement.05", "Achievement 05"),
            ("ttlhd.10", "Ttlhd 10"),
            ("grp.THINK_INSIDE_THE_BOX", "Think inside the box"),
            ("ACHIEVEMENT_GET_3_STARS_10", "Get 3 stars 10"),
            (".5", "#.5"),
            ("ach_winner", "Winner"),
            ("achievement", "Achievement"),
            ("HoM_LB_kitchen", "HoM kitchen"),
            ("261454", "#261454"),
            ("", "#"),
        ] {
            assert_eq!(readable(id), text, "{id}");
        }
        assert_eq!(title_or_id("Title", "id"), "Title");
        assert_eq!(game_name("com.kiloo.subwaysurfers"), Some("Subway Surfers"));
        assert_eq!(game_name("com.example"), None);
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
