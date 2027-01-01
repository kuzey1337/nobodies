use crate::words::LANGUAGES;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

pub const DAY: u64 = 24 * 60 * 60 * 1000;
pub const SOON: i64 = 3;
const LONGEST_WAIT: u8 = 8;
const TIERS: [&str; 10] = [
    "IRON",
    "BRONZE",
    "SILVER",
    "GOLD",
    "PLATINUM",
    "EMERALD",
    "DIAMOND",
    "MASTER",
    "GRANDMASTER",
    "CHALLENGER",
];
const DIVISIONS: [&str; 4] = ["IV", "III", "II", "I"];

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Decay {
    pub days: i64,
    pub at: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Rank {
    pub tier: String,
    pub division: String,
    pub lp: i64,
    pub wins: u32,
    pub losses: u32,
    pub decay: Option<Decay>,
}

impl Rank {
    fn days_per_game_and_most(&self) -> Option<(i64, i64)> {
        match self.tier.as_str() {
            "DIAMOND" => Some((7, 28)),
            "MASTER" | "GRANDMASTER" | "CHALLENGER" => Some((1, 14)),
            _ => None,
        }
    }

    pub fn days_left(&self, at: u64) -> Option<i64> {
        self.days_per_game_and_most()?;
        let decay = self.decay?;
        let passed = (at / DAY).saturating_sub(decay.at / DAY) as i64;
        Some((decay.days - passed).max(0))
    }

    pub fn keep_decay(&mut self, old: &Rank, at: u64) {
        let rule = self.days_per_game_and_most();
        if self.decay.is_some() || rule != old.days_per_game_and_most() {
            return;
        }
        let (Some((per_game, most)), Some(left)) = (rule, old.days_left(at)) else {
            return;
        };
        let both = self.losses > 0 && old.losses > 0;
        let games = |rank: &Rank| i64::from(rank.wins) + if both { i64::from(rank.losses) } else { 0 };
        let fresh = (games(self) - games(old)).max(0);
        self.decay = if fresh == 0 {
            old.decay
        } else {
            Some(Decay {
                days: (left + fresh * per_game).min(most),
                at,
            })
        };
    }

    fn strength(&self) -> i64 {
        let Some(tier) = TIERS.iter().position(|tier| *tier == self.tier) else {
            return -1;
        };
        let division = DIVISIONS.iter().position(|d| *d == self.division).unwrap_or(0);
        let base = if tier >= 7 { 2800 } else { tier * 400 + division * 100 };
        (base as i64 + self.lp) * 10 + if tier >= 7 { tier as i64 } else { 0 }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub name: String,
    pub tag: String,
    pub region: String,
    pub note: String,
    pub puuid: Option<String>,
    pub icon: Option<u32>,
    pub level: Option<u32>,
    pub solo: Option<Rank>,
    pub flex: Option<Rank>,
    pub ranked_at: Option<u64>,
    pub missing: bool,
    pub expired: bool,
    pub problem: String,
    pub session_until: Option<u64>,
    pub used_at: Option<u64>,
    pub added_at: u64,
}

impl Account {
    pub fn is_named(&self, name: &str, tag: &str) -> bool {
        same(&self.name, name) && same(&self.tag, tag)
    }
}

fn same(a: &str, b: &str) -> bool {
    let plain = |text: &str| {
        text.chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    plain(a) == plain(b)
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub x: i32,
    pub y: i32,
    pub w: f64,
    pub h: f64,
}

pub const THEMES: [(&str, [u8; 3]); 6] = [
    ("night", [0x1a, 0x1b, 0x26]),
    ("black", [0x0b, 0x0b, 0x0d]),
    ("slate", [0x1f, 0x21, 0x24]),
    ("plum", [0x21, 0x1a, 0x2b]),
    ("forest", [0x16, 0x20, 0x1c]),
    ("ember", [0x24, 0x1b, 0x18]),
];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub theme: String,
    pub accent: String,
    pub by_rank: bool,
    pub decay: bool,
    pub accept: bool,
    pub accept_once: bool,
    pub accept_wait: u8,
    pub tray: bool,
    pub motion: bool,
    pub language: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: THEMES[0].0.into(),
            accent: "#bb9af7".into(),
            by_rank: true,
            decay: true,
            accept: false,
            accept_once: false,
            accept_wait: 3,
            tray: true,
            motion: true,
            language: LANGUAGES[0].into(),
        }
    }
}

impl Settings {
    pub fn is_valid(&self) -> bool {
        let digits = self.accent.strip_prefix('#').unwrap_or_default();
        THEMES.iter().any(|(name, _)| *name == self.theme)
            && LANGUAGES.contains(&self.language.as_str())
            && self.accept_wait <= LONGEST_WAIT
            && digits.len() == 6
            && digits.bytes().all(|b| b.is_ascii_hexdigit())
    }

    pub fn background(&self) -> [u8; 3] {
        THEMES
            .iter()
            .find(|(name, _)| *name == self.theme)
            .map_or(THEMES[0].1, |(_, color)| *color)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Data {
    pub accounts: Vec<Account>,
    pub offline: bool,
    pub settings: Settings,
    pub frame: Option<Frame>,
}

impl Data {
    pub fn get(&self, id: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Account> {
        self.accounts.iter_mut().find(|a| a.id == id)
    }

    pub fn in_order(&self) -> Vec<Account> {
        let mut list = self.accounts.clone();
        if self.settings.by_rank {
            let strength = |a: &Account| a.solo.as_ref().map_or(-1, Rank::strength);
            list.sort_by(|a, b| {
                strength(b)
                    .cmp(&strength(a))
                    .then(b.used_at.cmp(&a.used_at))
                    .then(a.added_at.cmp(&b.added_at))
            });
        }
        list
    }

    pub fn arrange(&mut self, ids: &[String]) {
        let place = |a: &Account| ids.iter().position(|id| *id == a.id).unwrap_or(ids.len());
        self.accounts.sort_by_key(place);
        self.settings.by_rank = false;
    }

    pub fn find(&self, puuid: &str, name: &str, tag: &str) -> Option<String> {
        self.accounts
            .iter()
            .find(|a| a.puuid.as_deref() == Some(puuid))
            .or_else(|| {
                self.accounts
                    .iter()
                    .find(|a| a.puuid.is_none() && a.is_named(name, tag))
            })
            .map(|a| a.id.clone())
    }

    pub fn add(&mut self, name: &str, tag: &str, region: &str) -> Option<String> {
        let taken = self
            .accounts
            .iter()
            .any(|a| a.region == region && a.is_named(name, tag));
        (!taken).then(|| self.insert(name, tag, region))
    }

    pub fn insert(&mut self, name: &str, tag: &str, region: &str) -> String {
        let mut stamp = now();
        while self.get(&format!("{stamp:x}")).is_some() {
            stamp += 1;
        }
        let id = format!("{stamp:x}");
        self.accounts.push(Account {
            id: id.clone(),
            name: name.trim().into(),
            tag: tag.trim().into(),
            region: region.into(),
            added_at: stamp,
            ..Account::default()
        });
        id
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub struct Store {
    data: Mutex<Data>,
    file: PathBuf,
}

impl Store {
    pub fn open(dir: &Path) -> Self {
        let _ = fs::create_dir_all(dir);
        let file = dir.join("accounts.json");
        let backup = file.with_extension("backup.json");
        let parse = |path: &Path| -> Option<Data> {
            serde_json::from_slice(&fs::read(path).ok()?).ok()
        };
        let data = match parse(&file) {
            Some(data) => {
                let _ = fs::copy(&file, &backup);
                data
            }
            None => {
                if file.exists() {
                    let _ = fs::rename(&file, file.with_extension(format!("broken-{}.json", now())));
                }
                parse(&backup).unwrap_or_default()
            }
        };
        Self {
            data: Mutex::new(data),
            file,
        }
    }

    pub fn read<R>(&self, f: impl FnOnce(&Data) -> R) -> R {
        f(&self.data.lock().unwrap())
    }

    pub fn write<R>(&self, f: impl FnOnce(&mut Data) -> R) -> R {
        let mut data = self.data.lock().unwrap();
        let result = f(&mut data);
        if let Ok(json) = serde_json::to_vec_pretty(&*data) {
            let _ = replace_file(&self.file, &json);
        }
        result
    }
}

pub fn replace_file(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temp = file.with_extension("tmp");
    let mut out = fs::File::create(&temp)?;
    out.write_all(bytes)?;
    out.sync_all()?;
    drop(out);
    fs::rename(&temp, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_account_is_not_added_twice() {
        let mut data = Data::default();
        assert!(data.add("Kedi Adam", "TR1", "tr").is_some());
        assert!(data.add("kediadam", "tr1", "tr").is_none());
        assert!(data.add("Kedi Adam", "TR1", "euw").is_some());
        assert!(data.add("Kedi Adam", "0000", "tr").is_some());
        let ids: std::collections::HashSet<_> = data.accounts.iter().map(|a| &a.id).collect();
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn themes_match_the_stylesheet() {
        let css = include_str!("../../ui/main.css");
        for (name, [r, g, b]) in THEMES {
            let start = format!("[data-theme=\"{name}\"] {{ --base: #{r:02x}{g:02x}{b:02x};");
            assert!(css.contains(&start), "{start}");
        }
    }

    #[test]
    fn odd_settings_are_refused() {
        let with = |theme: &str, accent: &str| Settings {
            theme: theme.into(),
            accent: accent.into(),
            ..Settings::default()
        };
        assert!(with("plum", "#7AA2f7").is_valid());
        let waiting = |accept_wait| Settings {
            accept_wait,
            ..Settings::default()
        };
        assert!(waiting(0).is_valid() && waiting(8).is_valid() && !waiting(9).is_valid());
        assert!(!Settings::default().accept);
        for (theme, accent) in [
            ("neon", "#7aa2f7"),
            ("plum", "red"),
            ("plum", "#12345g"),
            ("plum", "#1234567"),
        ] {
            assert!(!with(theme, accent).is_valid());
        }
        let old: Data = serde_json::from_str(r#"{"accounts":[],"offline":true}"#).unwrap();
        assert_eq!(old.settings, Settings::default());
    }

    fn rank(tier: &str, division: &str, lp: i64) -> Rank {
        Rank {
            tier: tier.into(),
            division: division.into(),
            lp,
            wins: 50,
            losses: 40,
            decay: None,
        }
    }

    #[test]
    fn decay_counts_down_by_itself_and_grows_with_games() {
        let read = |tier: &str, days| Rank {
            decay: Some(Decay { days, at: 5 * DAY }),
            ..rank(tier, "", 20)
        };
        let old = read("MASTER", 10);
        assert_eq!(old.days_left(5 * DAY + 9), Some(10));
        assert_eq!(old.days_left(7 * DAY), Some(8));
        assert_eq!(old.days_left(40 * DAY), Some(0));
        assert_eq!(read("EMERALD", 10).days_left(5 * DAY), None);

        let later = |tier: &str, wins, losses, old: &Rank| {
            let mut fresh = Rank { wins, losses, ..rank(tier, "", 20) };
            fresh.keep_decay(old, 7 * DAY);
            fresh.days_left(7 * DAY)
        };
        assert_eq!(later("MASTER", 50, 40, &old), Some(8));
        assert_eq!(later("GRANDMASTER", 51, 42, &old), Some(11));
        assert_eq!(later("MASTER", 70, 60, &old), Some(14));
        assert_eq!(later("MASTER", 50, 0, &old), Some(8));
        assert_eq!(later("DIAMOND", 51, 0, &read("DIAMOND", 4)), Some(9));
        assert_eq!(later("DIAMOND", 50, 40, &old), None);
        assert_eq!(later("EMERALD", 50, 40, &read("DIAMOND", 4)), None);

        let mut fresh = Rank { decay: Some(Decay { days: 14, at: 7 * DAY }), ..rank("MASTER", "", 0) };
        fresh.keep_decay(&old, 7 * DAY);
        assert_eq!(fresh.days_left(7 * DAY), Some(14));
    }

    #[test]
    fn stronger_ranks_come_first_unless_the_order_is_own() {
        let mut data = Data::default();
        for (name, solo) in [
            ("a", None),
            ("b", Some(rank("DIAMOND", "IV", 99))),
            ("c", Some(rank("MASTER", "", 300))),
            ("d", Some(rank("DIAMOND", "I", 0))),
            ("e", Some(rank("GRANDMASTER", "", 300))),
            ("f", Some(Rank::default())),
        ] {
            let id = data.add(name, "TR1", "tr").unwrap();
            data.get_mut(&id).unwrap().solo = solo;
        }
        let names = |data: &Data| data.in_order().iter().map(|a| a.name.clone()).collect::<String>();
        assert_eq!(names(&data), "ecdbaf");
        data.settings.by_rank = false;
        assert_eq!(names(&data), "abcdef");
    }

    #[test]
    fn arranging_never_loses_an_account() {
        let mut data = Data::default();
        let ids: Vec<_> = ["a", "b", "c", "d"]
            .iter()
            .map(|name| data.add(name, "TR1", "tr").unwrap())
            .collect();
        let names = |data: &Data| data.accounts.iter().map(|a| a.name.clone()).collect::<String>();
        data.arrange(&[ids[2].clone(), ids[0].clone(), ids[3].clone(), ids[1].clone()]);
        assert_eq!((names(&data).as_str(), data.settings.by_rank), ("cadb", false));
        data.arrange(&[ids[1].clone(), "gone".into(), ids[1].clone()]);
        assert_eq!(names(&data), "bcad");
        data.arrange(&[]);
        assert_eq!(names(&data), "bcad");
    }

    #[test]
    fn known_puuid_wins_over_a_renamed_account() {
        let mut data = Data::default();
        let a = data.add("Before", "TR1", "tr").unwrap();
        let b = data.add("After", "TR1", "tr").unwrap();
        data.get_mut(&a).unwrap().puuid = Some("p-1".into());
        assert_eq!(data.find("p-1", "After", "TR1"), Some(a));
        assert_eq!(data.find("p-2", "after", "tr1"), Some(b));
        assert_eq!(data.find("p-3", "Before", "TR1"), None);
    }
}
