use crate::App;
use std::{collections::HashMap, sync::LazyLock};
use tauri::{AppHandle, Manager};

pub const LANGUAGES: [&str; 2] = ["en", "tr"];

static TURKISH: LazyLock<HashMap<String, String>> =
    LazyLock::new(|| serde_json::from_str(include_str!("tr.json")).unwrap_or_default());

#[tauri::command]
pub fn turkish() -> &'static HashMap<String, String> {
    &TURKISH
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Words {
    turkish: bool,
}

impl Words {
    pub fn of(app: &AppHandle) -> Self {
        let store = &app.state::<App>().store;
        store.read(|d| Self::named(&d.settings.language))
    }

    pub fn named(language: &str) -> Self {
        Self {
            turkish: language == "tr",
        }
    }

    pub fn say(self, text: &str) -> &str {
        if self.turkish {
            TURKISH.get(text).map_or(text, String::as_str)
        } else {
            text
        }
    }

    pub fn fill(self, text: &str, parts: &[&str]) -> String {
        let text = self.say(text).to_string();
        parts.iter().enumerate().fold(text, |text, (n, part)| {
            text.replace(&format!("{{{n}}}"), part)
        })
    }

    pub fn decay(self, days: i64) -> String {
        match days {
            0 => self.say("decays today").into(),
            1 => self.say("decays in 1 day").into(),
            _ => self.fill("decays in {0} days", &[&days.to_string()]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turkish_keeps_every_blank() {
        assert!(TURKISH.len() > 100);
        let blanks = |text: &str| (0..4).map(|n| text.contains(&format!("{{{n}}}"))).collect::<Vec<_>>();
        for (english, turkish) in TURKISH.iter() {
            assert!(!turkish.trim().is_empty(), "{english}");
            assert_eq!(blanks(english), blanks(turkish), "{english}");
        }
    }

    #[test]
    fn unknown_text_and_english_stay_as_they_are() {
        let (english, turkish) = (Words::named("en"), Words::named("tr"));
        assert_eq!(english.decay(2), "decays in 2 days");
        assert_eq!(turkish.decay(2), "2 gün sonra eriyor");
        assert_eq!(turkish.say("Something Riot said"), "Something Riot said");
    }
}
