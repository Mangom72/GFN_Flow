//! What Discord shows for a GFN game: the game itself instead of "GeForce NOW", or another game
//! the user chose for that title (for example one started inside it).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::detection::{game_name, game_title};
use crate::settings::Settings;
use crate::{Result, bail};

/// GFN Flow's own Discord application; empty until it is registered. The ID is public.
pub const GFN_FLOW_APP: &str = "";
pub const APPS: [(&str, &str); 2] = [("game", "As the game (recommended)"), ("gfnflow", "Through your own Discord app")];
pub const RECENT_LIMIT: usize = 8;
const SAVED_LIMIT: usize = 200;
const NAME_LIMIT: usize = 100;

/// A Discord ID: 17 to 20 digits.
pub fn is_id(text: &str) -> bool {
    (17..=20).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

/// A game of Discord's public list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub icon_hash: Option<String>,
    #[serde(default)]
    pub aliases: Option<Vec<String>>,
}

impl Listed {
    pub fn icon(&self) -> Option<String> {
        let hash = self.icon_hash.as_ref().filter(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))?;
        Some(format!("https://cdn.discordapp.com/app-icons/{}/{hash}.png?size=512", self.id))
    }
}

/// Letters and digits only, so case, spaces, punctuation and ™ do not matter.
fn plain(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

#[derive(Debug, Default, Clone)]
pub struct Catalog {
    games: Vec<Listed>,
    /// `plain` of each name and of its aliases.
    names: Vec<(String, Vec<String>)>,
    /// `plain` of a title GFN shows in Korean -> the English titles of that game.
    titles: HashMap<String, Vec<String>>,
}

impl Catalog {
    pub fn new(games: Vec<Listed>) -> Self {
        let games: Vec<Listed> = games.into_iter().filter(|g| is_id(&g.id) && !plain(&g.name).is_empty()).collect();
        let names = games
            .iter()
            .map(|g| (plain(&g.name), g.aliases.iter().flatten().map(|a| plain(a)).filter(|a| !a.is_empty()).collect()))
            .collect();
        Catalog { games, names, titles: HashMap::new() }
    }

    /// The same games, also found by the Korean titles GFN uses.
    pub fn with_titles(&self, titles: &Titles) -> Self {
        let mut catalog = self.clone();
        catalog.titles.clear();
        for (shown, english) in titles {
            catalog.titles.entry(plain(shown)).or_default().push(english.clone());
        }
        catalog
    }

    /// Whether GFN's list, when loaded, has this Korean title.
    pub fn knows_title(&self, title: &str) -> bool {
        self.titles.contains_key(&plain(&game_title(title)))
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let Ok(games) = serde_json::from_slice::<Vec<Listed>>(bytes) else { bail!("Discord's game list could not be read.") };
        let catalog = Catalog::new(games);
        if catalog.games.is_empty() {
            bail!("Discord's game list could not be read.");
        }
        Ok(catalog)
    }

    pub fn games(&self) -> &[Listed] {
        &self.games
    }

    pub fn by_id(&self, id: &str) -> Option<&Listed> {
        self.games.iter().find(|g| g.id == id)
    }

    /// The game called `name`, or whose Korean title on GFN is `name`. A Korean title must lead
    /// to one game only.
    pub fn find(&self, name: &str) -> Option<&Listed> {
        self.find_listed(name).or_else(|| {
            let mut found = self.titles.get(&plain(name))?.iter().filter_map(|english| self.find_listed(english));
            let first = found.next()?;
            found.all(|g| g.id == first.id).then_some(first)
        })
    }

    /// By name, then by alias, then by the part after a short prefix ("NTE: Neverness to
    /// Everness"). An alias or a prefix must lead to one game only.
    fn find_listed(&self, name: &str) -> Option<&Listed> {
        let wanted = plain(name);
        if wanted.is_empty() {
            return None;
        }
        let all = || self.games.iter().zip(&self.names);
        let named: Vec<&Listed> = all().filter(|(_, (n, _))| *n == wanted).map(|(g, _)| g).collect();
        if let Some(first) = named.first() {
            return named.iter().find(|g| g.icon().is_some()).or(Some(first)).copied();
        }
        let only = |mut found: Vec<&'_ Listed>| if found.len() == 1 { found.pop().map(|g| g.id.clone()) } else { None };
        let alias = only(all().filter(|(_, (_, a))| a.contains(&wanted)).map(|(g, _)| g).collect());
        let id = alias.or_else(|| {
            if wanted.chars().count() < 8 {
                return None;
            }
            only(self.games.iter().filter(|g| g.name.split_once(": ").is_some_and(|(_, rest)| plain(rest) == wanted)).collect())
        })?;
        self.by_id(&id)
    }

    /// Games matching a typed name or ID, the closest first.
    pub fn search(&self, query: &str, limit: usize) -> Vec<&Listed> {
        let query = query.trim();
        if is_id(query) {
            return self.by_id(query).into_iter().collect();
        }
        // Also the Korean names GFN uses.
        let wanted = match self.titles.get(&plain(query)).and_then(|t| t.first()) {
            Some(english) => plain(english),
            None => plain(&game_name(query)),
        };
        if wanted.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<(u8, usize, &Listed)> = self
            .games
            .iter()
            .zip(&self.names)
            .filter_map(|(game, (name, aliases))| {
                let rank = if *name == wanted {
                    0
                } else if name.starts_with(&wanted) {
                    1
                } else if aliases.contains(&wanted) {
                    2
                } else if name.contains(&wanted) {
                    3
                } else if aliases.iter().any(|a| a.contains(&wanted)) {
                    4
                } else {
                    return None;
                };
                Some((rank, name.chars().count(), game))
            })
            .collect();
        found.sort_by(|a, b| (a.0, a.1, &a.2.name).cmp(&(b.0, b.1, &b.2.name)));
        found.into_iter().take(limit).map(|(_, _, game)| game).collect()
    }
}

/// (Korean title, English title) of GFN's games. GFN names its window in the language of its app,
/// while Discord's list has mostly English names.
pub type Titles = Vec<(String, String)>;

/// The query for one page of GFN's public game list; `after` is the cursor of the page before.
pub fn titles_query(language: &str, after: &str) -> String {
    format!(r#"{{ apps(country:"KR" language:"{language}" after:"{after}") {{ pageInfo {{ endCursor hasNextPage }} items {{ id title }} }} }}"#)
}

/// One page: (game ID, title) and the cursor of the next page.
pub fn titles_page(bytes: &[u8]) -> Result<(Titles, Option<String>)> {
    let page: Value = serde_json::from_slice(bytes).unwrap_or_default();
    let apps = &page["data"]["apps"];
    let Some(items) = apps["items"].as_array() else { bail!("GFN's game list could not be read.") };
    let games = items.iter().filter_map(|g| Some((g["id"].as_str()?.to_string(), g["title"].as_str()?.to_string()))).collect();
    let next = apps["pageInfo"]["endCursor"].as_str().filter(|c| {
        apps["pageInfo"]["hasNextPage"] == true && !c.is_empty() && c.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=-_".contains(&b))
    });
    Ok((games, next.map(String::from)))
}

/// Join the Korean and English lists by game ID, leaving out titles that are the same in both.
pub fn pair_titles(korean: Titles, english: Titles) -> Titles {
    let english: HashMap<String, String> = english.into_iter().collect();
    korean
        .into_iter()
        .filter_map(|(id, title)| Some((title, english.get(&id)?.clone())))
        .filter(|(title, english)| !plain(title).is_empty() && plain(title) != plain(english))
        .collect()
}

/// Whether GFN's list is needed to recognize this window title: the user chose nothing for it,
/// Discord's list does not have it, and it is not in Latin letters only.
pub fn wants_titles(settings: &Settings, title: &str, catalog: &Catalog) -> bool {
    title.chars().any(|c| c.is_alphabetic() && !c.is_ascii())
        && !catalog.knows_title(title)
        && choice(settings, title) == Choice::Auto
        && catalog.find(&game_name(title)).is_none()
}

/// A game the user chose: from the list (with its ID) or typed (without one).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chosen {
    pub name: String,
    #[serde(default)]
    pub id: String,
}

impl Chosen {
    fn valid(&self) -> bool {
        !self.name.trim().is_empty() && self.name.chars().count() <= NAME_LIMIT && (self.id.is_empty() || is_id(&self.id))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// The game GFN runs.
    Auto,
    Hidden,
    Game(Chosen),
}

fn read_choice(value: &Value) -> Option<Choice> {
    if value.get("hidden") == Some(&Value::Bool(true)) {
        return Some(Choice::Hidden);
    }
    serde_json::from_value::<Chosen>(value.clone()).ok().filter(Chosen::valid).map(Choice::Game)
}

pub fn valid_saved(value: &Value) -> bool {
    value.as_object().is_some_and(|map| map.len() <= SAVED_LIMIT && map.values().all(|v| read_choice(v).is_some()))
}

pub fn valid_recent(value: &Value) -> bool {
    value.as_array().is_some_and(|list| list.len() <= RECENT_LIMIT && list.iter().all(|v| matches!(read_choice(v), Some(Choice::Game(_)))))
}

/// The choices saved per GFN title, by title.
pub fn saved(settings: &Settings) -> Vec<(String, Choice)> {
    let mut all: Vec<(String, Choice)> = settings
        .get("discord_games")
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(title, value)| Some((title.clone(), read_choice(value)?)))
        .collect();
    all.sort_by_key(|(title, _)| title.to_lowercase());
    all
}

/// The choice for a GFN window title.
pub fn choice(settings: &Settings, title: &str) -> Choice {
    settings.get("discord_games").get(game_title(title)).and_then(read_choice).unwrap_or(Choice::Auto)
}

/// The name the F9 popup shows for a GFN window title: the game chosen for Discord, when Discord
/// status and "Use the chosen name in the F9 popup" are both on; else None (the popup keeps GFN's name).
pub fn popup_name(settings: &Settings, title: &str) -> Option<String> {
    if !settings.bool("discord") || !settings.bool("discord_popup_name") {
        return None;
    }
    match choice(settings, title) {
        Choice::Game(game) => Some(game.name),
        _ => None,
    }
}

/// The games chosen last, newest first.
pub fn recent(settings: &Settings) -> Vec<Chosen> {
    settings.get("discord_recent").as_array().into_iter().flatten().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect()
}

/// Remember `choice` for a GFN window title.
pub fn choose(settings: &mut Settings, title: &str, choice: &Choice) -> Result<()> {
    let key = game_title(title);
    if key.is_empty() {
        bail!("Open a GFN game first.");
    }
    let mut games: Map<String, Value> = settings.get("discord_games").as_object().cloned().unwrap_or_default();
    match choice {
        Choice::Auto => {
            games.remove(&key);
        }
        Choice::Hidden => {
            games.insert(key, json!({"hidden": true}));
        }
        Choice::Game(game) => {
            games.insert(key, json!(game));
            let mut list = recent(settings);
            list.retain(|g| g != game);
            list.insert(0, game.clone());
            list.truncate(RECENT_LIMIT);
            settings.set("discord_recent", json!(list))?;
        }
    }
    settings.set("discord_games", Value::Object(games))
}

/// The GFN Flow application in use: the one from Settings, else the built-in one.
pub fn own_app(settings: &Settings) -> &str {
    let own = settings.str("discord_app_id");
    if own.is_empty() { GFN_FLOW_APP } else { own }
}

/// A status to send to Discord.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Presence {
    pub client_id: String,
    pub name: String,
    /// Sent only with the GFN Flow ID; a game's own ID brings its own icon.
    pub icon: Option<String>,
    /// Unix seconds.
    pub start: u64,
}

impl Presence {
    pub fn activity(&self) -> Value {
        let mut activity = json!({"name": self.name, "type": 0, "timestamps": {"start": self.start}});
        if let Some(icon) = &self.icon {
            activity["assets"] = json!({"large_image": icon});
        }
        activity
    }
}

/// Why a game cannot be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Hidden,
    /// Not in Discord's list, and there is no GFN Flow ID to show it with.
    Unlisted,
    /// The GFN Flow ID was chosen but is not set.
    NoApp,
}

impl Problem {
    pub fn message(self) -> &'static str {
        match self {
            Problem::Hidden => "This game is hidden from Discord.",
            Problem::Unlisted => "This game is not in Discord's list. Choose which game to show.",
            Problem::NoApp => "Enter your Discord app's Application ID in Settings.",
        }
    }
}

/// The status for a GFN window title.
pub fn presence(settings: &Settings, title: &str, catalog: &Catalog, start: u64) -> std::result::Result<Presence, Problem> {
    let chosen = match choice(settings, title) {
        Choice::Hidden => return Err(Problem::Hidden),
        Choice::Game(game) => game,
        Choice::Auto => Chosen { name: game_name(title), id: String::new() },
    };
    let listed = if chosen.id.is_empty() { catalog.find(&chosen.name) } else { catalog.by_id(&chosen.id) };
    let own = own_app(settings);
    if settings.str("discord_app") == "game" {
        if let Some(game) = listed {
            return Ok(Presence { client_id: game.id.clone(), name: game.name.clone(), icon: None, start });
        }
        if !chosen.id.is_empty() {
            return Ok(Presence { client_id: chosen.id, name: chosen.name, icon: None, start });
        }
        if own.is_empty() {
            return Err(Problem::Unlisted);
        }
    } else if own.is_empty() {
        return Err(Problem::NoApp);
    }
    let name = listed.map(|g| g.name.clone()).unwrap_or(chosen.name);
    Ok(Presence { client_id: own.into(), name, icon: listed.and_then(Listed::icon), start })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: &str = "999999999999999999";

    fn catalog() -> Catalog {
        Catalog::parse(
            br#"[
            {"id": "111111111111111111", "name": "Wuthering Waves", "icon_hash": "abc1", "aliases": [], "themes": ["x"]},
            {"id": "222222222222222222", "name": "NTE: Neverness to Everness", "icon_hash": null, "aliases": null},
            {"id": "333333333333333333", "name": "Zenless Zone Zero", "icon_hash": "abc3", "aliases": ["Honkai Star Rail"]},
            {"id": "444444444444444444", "name": "Honkai: Star Rail", "icon_hash": "abc4"},
            {"id": "555555555555555555", "name": "Raft"},
            {"id": "666666666666666666", "name": "Raft", "icon_hash": "abc6"},
            {"id": "777777777777777777", "name": "Super Raft Boat"},
            {"id": "bad", "name": "Broken"}
            ]"#,
        )
        .unwrap()
    }

    fn settings() -> (tempfile::TempDir, Settings) {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::load(dir.path().join("settings.json"));
        (dir, settings)
    }

    #[test]
    fn finds_games_by_name_alias_and_prefix() {
        let c = catalog();
        let id = |name: &str| c.find(name).map(|g| g.id.as_str().chars().next().unwrap());
        assert_eq!(c.games().len(), 7);
        assert_eq!(id("WUTHERING WAVES™"), Some('1'));
        assert_eq!(id("Neverness to Everness"), Some('2'));
        assert_eq!(id("Honkai: Star Rail"), Some('4')); // The name wins over another game's alias.
        assert_eq!(id("Raft"), Some('6')); // Of two, the one with an icon.
        assert_eq!(id("Salsa Now"), None);
        assert_eq!(id("™"), None);
        assert!(Catalog::parse(b"[]").is_err() && Catalog::parse(b"<html>").is_err());
    }

    fn page(items: &str, more: bool) -> Vec<u8> {
        format!(r#"{{"data":{{"apps":{{"pageInfo":{{"endCursor":"MTA=","hasNextPage":{more}}},"items":[{items}]}}}}}}"#).into_bytes()
    }

    #[test]
    fn korean_titles_lead_to_discords_games() {
        let korean = r#"{"id":"z","title":"젠레스 존 제로"},{"id":"w","title":"Wuthering Waves"},{"id":"a","title":"뗏목"},{"id":"b","title":"뗏목"},{"id":"n","title":"없는 게임"},{"id":"k","title":"한국 전용"}"#;
        let english = r#"{"id":"n","title":"Not on Discord"},{"id":"z","title":"Zenless Zone Zero"},{"id":"w","title":"Wuthering Waves"},{"id":"a","title":"Raft"},{"id":"b","title":"Super Raft Boat"}"#;
        let (korean, next) = titles_page(&page(korean, true)).unwrap();
        assert_eq!(next.as_deref(), Some("MTA="));
        assert!(titles_query("ko_KR", "MTA=").contains(r#"language:"ko_KR" after:"MTA=""#));
        let (english, next) = titles_page(&page(english, false)).unwrap();
        assert_eq!(next, None);
        assert!(titles_page(br#"{"errors":[]}"#).is_err() && titles_page(b"<html>").is_err());
        let titles = pair_titles(korean, english);
        assert_eq!(titles.len(), 4);

        let (_dir, mut s) = settings();
        let (before, window) = (catalog(), "GeForce NOW 젠레스 존 제로");
        assert!(wants_titles(&s, window, &before));
        assert_eq!(presence(&s, window, &before, 5), Err(Problem::Unlisted));
        assert!(!wants_titles(&s, "GeForce NOW 명조", &before) && !wants_titles(&s, "GeForce NOW Unknown", &before));
        let c = before.with_titles(&titles);
        assert!(!wants_titles(&s, window, &c) && c.knows_title(window));
        let shown = presence(&s, window, &c, 5).unwrap();
        assert_eq!((shown.client_id.as_str(), shown.name.as_str()), ("333333333333333333", "Zenless Zone Zero"));
        assert_eq!(c.search("젠레스 존 제로", 3)[0].id, "333333333333333333");
        // One title of two games, and a game Discord does not list.
        assert_eq!(c.find("뗏목"), None);
        assert!(c.find("없는 게임").is_none() && !wants_titles(&s, "없는 게임", &c));
        // The user's own choice needs no list.
        choose(&mut s, window, &Choice::Hidden).unwrap();
        assert!(!wants_titles(&s, window, &before));
    }

    #[test]
    fn searches_by_name_and_id() {
        let c = catalog();
        let ids = |q: &str| c.search(q, 3).iter().map(|g| g.id.chars().next().unwrap()).collect::<String>();
        assert_eq!(ids("raft"), "567");
        assert_eq!(ids("star rail"), "43");
        assert_eq!(ids(" 333333333333333333 "), "3");
        assert_eq!(ids("명조"), "1");
        assert_eq!(ids("  "), "");
    }

    #[test]
    fn choices_are_kept_per_title() {
        let (dir, mut s) = settings();
        assert_eq!(choice(&s, "GeForce NOW Host"), Choice::Auto);
        let game = |name: &str, id: &str| Chosen { name: name.into(), id: id.into() };
        choose(&mut s, "GeForce NOW Host", &Choice::Game(game("Wuthering Waves", "111111111111111111"))).unwrap();
        choose(&mut s, "GeForce NOW Host", &Choice::Game(game("My mod", ""))).unwrap();
        choose(&mut s, "Other - GeForce NOW", &Choice::Hidden).unwrap();
        let s = Settings::load(dir.path().join("settings.json"));
        assert_eq!(choice(&s, "Host on GeForce NOW"), Choice::Auto);
        assert_eq!(choice(&s, "Host"), Choice::Game(game("My mod", "")));
        assert_eq!(choice(&s, "Other"), Choice::Hidden);
        assert_eq!(recent(&s).iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["My mod", "Wuthering Waves"]);
        assert_eq!(saved(&s).len(), 2);
        let mut s = s;
        choose(&mut s, "Host", &Choice::Auto).unwrap();
        assert_eq!(choice(&s, "Host"), Choice::Auto);
        assert!(choose(&mut s, "GeForce NOW", &Choice::Hidden).is_err());
        assert!(choose(&mut s, "Host", &Choice::Game(game("x", "12"))).is_err());
    }

    #[test]
    fn the_popup_uses_the_chosen_name_only_when_asked() {
        let (_dir, mut s) = settings();
        let chosen = Choice::Game(Chosen { name: "My mod".into(), id: String::new() });
        choose(&mut s, "GeForce NOW Host", &chosen).unwrap();
        choose(&mut s, "Other", &Choice::Hidden).unwrap();
        assert_eq!(popup_name(&s, "Host"), None);
        s.set("discord", json!(true)).unwrap();
        assert_eq!(popup_name(&s, "Host"), None);
        s.set("discord_popup_name", json!(true)).unwrap();
        assert_eq!(popup_name(&s, "GeForce NOW Host").as_deref(), Some("My mod"));
        assert_eq!(popup_name(&s, "Other"), None);
        assert_eq!(popup_name(&s, "Unchosen"), None);
        s.set("discord", json!(false)).unwrap();
        assert_eq!(popup_name(&s, "Host"), None);
    }

    #[test]
    fn the_games_own_id_comes_first() {
        let (_dir, mut s) = settings();
        let c = catalog();
        let shown = presence(&s, "GeForce NOW Wuthering Waves", &c, 5).unwrap();
        assert_eq!((shown.client_id.as_str(), shown.icon.as_ref()), ("111111111111111111", None));
        assert_eq!(shown.activity(), json!({"name": "Wuthering Waves", "type": 0, "timestamps": {"start": 5}}));
        assert_eq!(presence(&s, "Unknown", &c, 5), Err(Problem::Unlisted));
        // A game chosen by ID works even when the list no longer has it.
        choose(&mut s, "Unknown", &Choice::Game(Chosen { name: "Old".into(), id: "888888888888888888".into() })).unwrap();
        assert_eq!(presence(&s, "Unknown", &c, 5).unwrap().client_id, "888888888888888888");
        choose(&mut s, "Unknown", &Choice::Hidden).unwrap();
        assert_eq!(presence(&s, "Unknown", &c, 5), Err(Problem::Hidden));
        // With the GFN Flow ID set, unlisted names can be shown too.
        s.set("discord_app_id", json!(OWN)).unwrap();
        choose(&mut s, "Unknown", &Choice::Game(Chosen { name: "My mod".into(), id: String::new() })).unwrap();
        let shown = presence(&s, "Unknown", &c, 5).unwrap();
        assert_eq!((shown.client_id.as_str(), shown.name.as_str()), (OWN, "My mod"));
    }

    #[test]
    fn the_gfn_flow_id_names_every_game() {
        let (_dir, mut s) = settings();
        let c = catalog();
        s.set("discord_app", json!("gfnflow")).unwrap();
        if GFN_FLOW_APP.is_empty() {
            assert_eq!(presence(&s, "Wuthering Waves", &c, 5), Err(Problem::NoApp));
        }
        assert!(s.set("discord_app_id", json!("my token")).is_err());
        s.set("discord_app_id", json!(OWN)).unwrap();
        let shown = presence(&s, "Wuthering Waves", &c, 5).unwrap();
        assert_eq!(shown.client_id, OWN);
        assert_eq!(
            shown.activity()["assets"]["large_image"],
            json!("https://cdn.discordapp.com/app-icons/111111111111111111/abc1.png?size=512")
        );
    }
}
