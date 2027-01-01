use crate::{
    accept, engine, show,
    store::{now, Account, Rank, SOON},
    update,
    words::Words,
    App, TESTING,
};
use std::{sync::atomic::Ordering, thread};
use tauri::{
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager,
};

const NAME: &str = "main";
const PICK: &str = "account ";

#[derive(Clone, Default, PartialEq)]
pub struct Look {
    lines: Vec<Line>,
    busy: bool,
    accept: bool,
    update: Option<String>,
    tip: String,
    words: Words,
}

#[derive(Clone, PartialEq)]
struct Line {
    id: String,
    text: String,
    open: bool,
}

pub fn add(app: &AppHandle) -> tauri::Result<()> {
    if TESTING && std::env::var_os("ACCOUNTS_TRAY").is_none() {
        return Ok(());
    }
    let mut tray = TrayIconBuilder::with_id(NAME)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show(app),
            "cancel" => app.state::<App>().stop.store(true, Ordering::Relaxed),
            "update" => update::install_from_outside(app),
            "accept" => {
                let on = app.state::<App>().store.read(|d| d.settings.accept);
                accept::set(app, !on);
            }
            "quit" => app.exit(0),
            other => {
                if let Some(id) = other.strip_prefix(PICK) {
                    pick(app, id);
                }
            }
        })
        .on_tray_icon_event(|tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } => show(tray.app_handle()),
            TrayIconEvent::Enter { .. }
            | TrayIconEvent::Click {
                button: MouseButton::Right,
                button_state: MouseButtonState::Down,
                ..
            } => draw(tray.app_handle()),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    draw(app);
    Ok(())
}

fn pick(app: &AppHandle, id: &str) {
    *app.state::<App>().look.lock().unwrap() = Look::default();
    let (app, id) = (app.clone(), id.to_string());
    thread::spawn(move || {
        if !engine::open_quietly(&app, &id) && app.get_webview_window("main").is_none() {
            show(&app);
        }
    });
}

fn draw(app: &AppHandle) {
    let fresh = look(app);
    let last = std::mem::replace(&mut *app.state::<App>().look.lock().unwrap(), fresh.clone());
    if last == fresh {
        return;
    }
    let Some(tray) = app.tray_by_id(NAME) else {
        return;
    };
    if let Ok(menu) = build(app, &fresh) {
        let _ = tray.set_menu(Some(menu));
    }
    let _ = tray.set_tooltip(Some(&fresh.tip));
}

fn build(app: &AppHandle, look: &Look) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::new(app)?;
    let words = look.words;
    let item = |id: &str, text: &str, on: bool| MenuItem::with_id(app, id, text, on, None::<&str>);
    for line in &look.lines {
        let id = format!("{PICK}{}", line.id);
        if line.open {
            menu.append(&CheckMenuItem::with_id(app, id, &line.text, !look.busy, true, None::<&str>)?)?;
        } else {
            menu.append(&item(&id, &line.text, !look.busy)?)?;
        }
    }
    if !look.lines.is_empty() {
        menu.append(&PredefinedMenuItem::separator(app)?)?;
    }
    if look.busy {
        menu.append(&item("cancel", words.say("Cancel"), true)?)?;
    }
    if let Some(version) = &look.update {
        menu.append(&item("update", &words.fill("Update to {0}", &[version]), !look.busy)?)?;
    }
    let text = words.say("Auto accept");
    menu.append(&CheckMenuItem::with_id(app, "accept", text, true, look.accept, None::<&str>)?)?;
    menu.append(&item("open", words.say("Open the list"), true)?)?;
    menu.append(&item("quit", words.say("Quit"), true)?)?;
    Ok(menu)
}

fn look(app: &AppHandle) -> Look {
    let state = app.state::<App>();
    let words = Words::of(app);
    let live = state.live.lock().unwrap().clone();
    let (accounts, decay, accept) = state
        .store
        .read(|d| (d.in_order(), d.settings.decay, d.settings.accept));
    let at = decay.then(now);
    let lines = accounts
        .iter()
        .map(|account| {
            let busy = live.busy.as_ref().filter(|busy| busy.id == account.id);
            let about = busy.map_or_else(|| about(account, at, words), |busy| words.say(busy.step).into());
            Line {
                id: account.id.clone(),
                text: line(account, &about, words),
                open: live.league && live.active.as_ref() == Some(&account.id),
            }
        })
        .collect();
    let update = update::waiting(app);
    let news = update.as_ref().map(|version| words.fill("Version {0} is out", &[version]));
    let tips: Vec<_> = engine::decay_notice(app).into_iter().chain(news).collect();
    Look {
        lines,
        busy: live.busy.is_some(),
        accept,
        update,
        tip: if tips.is_empty() { words.say("Accounts").into() } else { tips.join("\n") },
        words,
    }
}

fn line(account: &Account, about: &str, words: Words) -> String {
    let name = match (account.name.as_str(), account.tag.as_str()) {
        ("", _) => words.say("New account").into(),
        (name, tag) => format!("{name} #{tag}"),
    };
    let text = if about.is_empty() {
        name
    } else {
        format!("{name}\t{about}")
    };
    text.replace('&', "&&")
}

fn about(account: &Account, at: Option<u64>, words: Words) -> String {
    let Some(solo) = account.solo.as_ref().filter(|rank| !rank.tier.is_empty()) else {
        return String::new();
    };
    let rank = rank_name(solo);
    match at.and_then(|at| solo.days_left(at)).filter(|days| *days <= SOON) {
        Some(days) => format!("{rank}, {}", words.decay(days)),
        None => rank,
    }
}

fn rank_name(rank: &Rank) -> String {
    let (first, rest) = rank.tier.split_at(1);
    let tier = format!("{first}{}", rest.to_lowercase());
    if rank.division.is_empty() {
        format!("{tier} {} LP", rank.lp)
    } else {
        format!("{tier} {} {} LP", rank.division, rank.lp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Decay;

    #[test]
    fn lines_say_rank_and_only_a_close_decay() {
        let mut account = Account {
            name: "Salt & Pepper".into(),
            tag: "EUW".into(),
            solo: Some(Rank {
                tier: "MASTER".into(),
                lp: 210,
                decay: Some(Decay { days: 9, at: 0 }),
                ..Rank::default()
            }),
            ..Account::default()
        };
        let (english, turkish) = (Words::default(), Words::named("tr"));
        let text = |account: &Account| line(account, &about(account, Some(0), english), english);
        assert_eq!(text(&account), "Salt && Pepper #EUW\tMaster 210 LP");
        let solo = account.solo.as_mut().unwrap();
        (solo.tier, solo.division) = ("DIAMOND".into(), "II".into());
        solo.decay = Some(Decay { days: 1, at: 0 });
        assert_eq!(
            text(&account),
            "Salt && Pepper #EUW\tDiamond II 210 LP, decays in 1 day"
        );
        assert_eq!(
            line(&account, &about(&account, None, english), english),
            "Salt && Pepper #EUW\tDiamond II 210 LP"
        );
        assert_eq!(
            line(&account, &about(&account, Some(0), turkish), turkish),
            "Salt && Pepper #EUW\tDiamond II 210 LP, 1 gün sonra eriyor"
        );
        assert_eq!(text(&Account::default()), "New account");
    }
}
