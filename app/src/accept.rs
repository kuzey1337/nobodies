use crate::{client::Local, engine, App};
use serde_json::Value;
use std::{
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};

const CHECK: &str = "/lol-matchmaking/v1/ready-check";
const ACCEPT: &str = "/lol-matchmaking/v1/ready-check/accept";
const OFTEN: Duration = Duration::from_millis(350);
const SELDOM: Duration = Duration::from_millis(1500);

pub fn watch(app: AppHandle) {
    let Some(paths) = app.state::<App>().paths.clone() else {
        return;
    };
    let mut found: Option<Instant> = None;
    let mut matched = false;
    loop {
        let settings = app.state::<App>().store.read(|d| d.settings.clone());
        let listen = settings.accept && engine::live(&app, |l| l.league);
        let lcu = listen.then(|| Local::from_lock(&paths.league_lock)).flatten();
        let phase = lcu.as_ref().and_then(Local::phase).unwrap_or_default();
        let mut pause = SELDOM;
        matched &= settings.accept;
        match (phase.as_str(), &lcu) {
            ("ReadyCheck", Some(lcu)) => {
                matched = true;
                pause = OFTEN;
                if lcu.get(CHECK, &[]).is_ok_and(|check| unanswered(&check)) {
                    let wait = Duration::from_secs(settings.accept_wait.into());
                    let passed = found.get_or_insert_with(Instant::now).elapsed();
                    if passed < wait {
                        pause = pause.min(wait - passed);
                    } else if lcu.post(ACCEPT) && app.get_webview_window("main").is_some() {
                        engine::tell(&app, false, "Match accepted");
                    }
                } else {
                    found = None;
                }
            }
            ("GameStart" | "InProgress", _) => {
                found = None;
                if std::mem::take(&mut matched) && settings.accept_once {
                    set(&app, false);
                }
            }
            (phase, _) => {
                found = None;
                if phase == "Matchmaking" {
                    pause = OFTEN;
                }
            }
        }
        thread::sleep(pause);
    }
}

fn unanswered(check: &Value) -> bool {
    check["state"] == "InProgress" && check["playerResponse"] == "None"
}

pub fn set(app: &AppHandle, on: bool) {
    app.state::<App>().store.write(|d| d.settings.accept = on);
    engine::changed(app);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_an_open_question_is_answered() {
        let check = |state: &str, answer: &str| {
            unanswered(&json!({"state": state, "playerResponse": answer, "timer": 2.0}))
        };
        assert!(check("InProgress", "None"));
        assert!(!check("InProgress", "Accepted"));
        assert!(!check("InProgress", "Declined"));
        assert!(!check("EveryoneReady", "None"));
        assert!(!unanswered(&json!({})));
    }
}
