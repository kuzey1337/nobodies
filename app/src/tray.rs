use crate::{
    engine, show,
    store::{decay_text, now, Account, Rank, SOON},
    update, App, TESTING,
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
    update: Option<String>,
    tip: String,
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
    for line in &look.lines {
        let id = format!("{PICK}{}", line.id);
        if line.open {
            menu.append(&CheckMenuItem::with_id(app, id, &line.text, !look.busy, true, None::<&str>)?)?;
        } else {
            menu.append(&MenuItem::with_id(app, id, &line.text, !look.busy, None::<&str>)?)?;
        }
    }
    if !look.lines.is_empty() {
        menu.append(&PredefinedMenuItem::separator(app)?)?;
    }
    if look.busy {
        menu.append(&MenuItem::with_id(app, "cancel", "Cancel", true, None::<&str>)?)?;
    }
    if let Some(version) = &look.update {
        let text = format!("Update to {version}");
        menu.append(&MenuItem::with_id(app, "update", text, !look.busy, None::<&str>)?)?;
    }
    menu.append(&MenuItem::with_id(app, "open", "Open", true, None::<&str>)?)?;
    menu.append(&MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?)?;
    Ok(menu)
}

fn look(app: &AppHandle) -> Look {
    let state = app.state::<App>();
    let live = state.live.lock().unwrap().clone();
    let (accounts, decay) = state.store.read(|d| (d.in_order(), d.settings.decay));
    let at = decay.then(now);
    let lines = accounts
        .iter()
        .map(|account| {
            let busy = live.busy.as_ref().filter(|busy| busy.id == account.id);
            let about = busy.map_or_else(|| about(account, at), |busy| busy.step.into());
            Line {
                id: account.id.clone(),
                text: line(account, &about),
                open: live.league && live.active.as_ref() == Some(&account.id),
            }
        })
        .collect();
    let update = update::waiting(app);
    let news = update.as_ref().map(|version| format!("Version {version} is out"));
    let tips: Vec<_> = engine::decay_notice(app).into_iter().chain(news).collect();
    Look {
        lines,
        busy: live.busy.is_some(),
        update,
        tip: if tips.is_empty() { "Accounts".into() } else { tips.join("\n") },
    }
}

fn line(account: &Account, about: &str) -> String {
    let name = match (account.name.as_str(), account.tag.as_str()) {
        ("", _) => "New account".into(),
        (name, tag) => format!("{name} #{tag}"),
    };
    let text = if about.is_empty() {
        name
    } else {
        format!("{name}\t{about}")
    };
    text.replace('&', "&&")
}

fn about(account: &Account, at: Option<u64>) -> String {
    let Some(solo) = account.solo.as_ref().filter(|rank| !rank.tier.is_empty()) else {
        return String::new();
    };
    let rank = rank_name(solo);
    match at.and_then(|at| solo.days_left(at)).filter(|days| *days <= SOON) {
        Some(days) => format!("{rank}, {}", decay_text(days)),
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
        let text = |account: &Account| line(account, &about(account, Some(0)));
        assert_eq!(text(&account), "Salt && Pepper #EUW\tMaster 210 LP");
        let solo = account.solo.as_mut().unwrap();
        (solo.tier, solo.division) = ("DIAMOND".into(), "II".into());
        solo.decay = Some(Decay { days: 1, at: 0 });
        assert_eq!(
            text(&account),
            "Salt && Pepper #EUW\tDiamond II 210 LP, decays in 1 day"
        );
        assert_eq!(
            line(&account, &about(&account, None)),
            "Salt && Pepper #EUW\tDiamond II 210 LP"
        );
        assert_eq!(text(&Account::default()), "New account");
    }
}
