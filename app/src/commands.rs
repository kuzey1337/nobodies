use crate::{
    client,
    engine::{self, Live},
    session,
    store::{now, Account, Rank, Settings},
    update,
    vault::{self, Login},
    App,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Serialize;
use std::{
    fs,
    io::{self, Write},
    path::Path,
    sync::atomic::Ordering,
    thread,
};
use tauri::{AppHandle, Manager, WebviewWindow};

const TIERS: [&str; 11] = [
    "iron",
    "bronze",
    "silver",
    "gold",
    "platinum",
    "emerald",
    "diamond",
    "master",
    "grandmaster",
    "challenger",
    "unranked",
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    #[serde(flatten)]
    account: Account,
    decay: Option<i64>,
    flex_decay: Option<i64>,
    ready: bool,
    login: Option<String>,
}

#[derive(Serialize)]
pub struct View {
    accounts: Vec<Row>,
    live: Live,
    offline: bool,
    settings: Settings,
    installed: bool,
    version: &'static str,
    update: update::Status,
}

#[derive(Serialize)]
pub struct Key {
    id: String,
    login: Option<Login>,
}

#[tauri::command(async)]
pub fn load(app: AppHandle) -> View {
    let state = app.state::<App>();
    let (accounts, offline, settings) = state
        .store
        .read(|d| (d.accounts.clone(), d.offline, d.settings.clone()));
    let live = state.live.lock().unwrap().clone();
    let update = state.update.lock().unwrap().clone();
    let at = now();
    let days = |rank: &Option<Rank>| rank.as_ref()?.days_left(at);
    View {
        accounts: accounts
            .into_iter()
            .map(|account| Row {
                decay: days(&account.solo),
                flex_decay: days(&account.flex),
                ready: engine::has_session(&state.dir, &account),
                login: vault::login_of(&state.dir, &account.id).map(|login| login.username),
                account,
            })
            .collect(),
        live,
        offline,
        settings,
        installed: state.paths.is_some(),
        version: update::CURRENT,
        update,
    }
}

#[tauri::command(async)]
pub fn ready(window: WebviewWindow) {
    let _ = window.show();
    if !cfg!(feature = "offscreen") {
        let _ = window.set_focus();
    }
    engine::tell_missed(window.app_handle());
}

#[tauri::command(async)]
pub fn save_settings(app: AppHandle, settings: Settings) {
    if settings.is_valid() {
        app.state::<App>().store.write(|d| d.settings = settings);
    }
}

#[tauri::command(async)]
pub fn arrange(app: AppHandle, ids: Vec<String>) {
    app.state::<App>().store.write(|d| d.arrange(&ids));
    engine::changed(&app);
}

#[tauri::command(async)]
pub fn reveal(app: AppHandle, id: String) -> Option<Login> {
    vault::login_of(&app.state::<App>().dir, &id)
}

#[tauri::command(async)]
pub fn logins(app: AppHandle) -> Vec<Key> {
    let state = app.state::<App>();
    let ids = state
        .store
        .read(|d| d.accounts.iter().map(|a| a.id.clone()).collect::<Vec<_>>());
    ids.into_iter()
        .map(|id| Key {
            login: vault::login_of(&state.dir, &id),
            id,
        })
        .collect()
}

#[tauri::command(async)]
pub fn export(app: AppHandle, text: String) -> Result<(), &'static str> {
    const FAILED: &str = "The file could not be saved in Downloads";
    let dir = if cfg!(feature = "offscreen") {
        app.state::<App>().dir.clone()
    } else {
        app.path().download_dir().map_err(|_| FAILED)?
    };
    new_file(&dir)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .map_err(|_| FAILED)
}

fn new_file(dir: &Path) -> io::Result<fs::File> {
    let mut n = 1;
    loop {
        let name = if n == 1 {
            "accounts-export.txt".into()
        } else {
            format!("accounts-export-{n}.txt")
        };
        match fs::File::create_new(dir.join(name)) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => n += 1,
            file => return file,
        }
    }
}

#[tauri::command(async)]
pub fn check_update(app: AppHandle) {
    update::check(&app, false);
}

#[tauri::command(async)]
pub fn install_update(app: AppHandle) {
    update::install(&app);
}

fn region(app: &AppHandle) -> String {
    app.state::<App>()
        .paths
        .as_ref()
        .and_then(|p| session::configured_region(&p.riot))
        .unwrap_or_else(|| "euw".into())
}

fn clean(login: Login) -> Option<Login> {
    let username = login.username.trim().to_string();
    (!username.is_empty() && !login.password.is_empty()).then_some(Login {
        username,
        password: login.password,
    })
}

#[tauri::command(async)]
pub fn add(app: AppHandle, list: Vec<Login>) {
    let state = app.state::<App>();
    let region = region(&app);
    let mut ids = Vec::new();
    for login in list.into_iter().filter_map(clean) {
        let wanted = login.username.to_lowercase();
        let same = state.store.read(|d| d.accounts.clone()).into_iter().find(|a| {
            vault::login_of(&state.dir, &a.id).is_some_and(|l| l.username.to_lowercase() == wanted)
        });
        let id = same.map_or_else(
            || state.store.write(|d| d.insert("", "", &region)),
            |account| account.id,
        );
        if !vault::save_login(&state.dir, &id, &login) {
            engine::tell(&app, true, "Windows could not encrypt the password, nothing was saved");
            state.store.write(|d| d.accounts.retain(|a| a.id != id || !a.name.is_empty()));
            break;
        }
        let account = state.store.read(|d| d.get(&id).cloned());
        let signed_in = account.is_some_and(|a| engine::has_session(&state.dir, &a));
        if !signed_in && !ids.contains(&id) {
            ids.push(id);
        }
    }
    engine::changed(&app);
    thread::spawn(move || engine::collect(&app, &ids));
}

#[tauri::command(async)]
pub fn add_by_hand(app: AppHandle) {
    engine::add_by_hand(&app, &region(&app));
}

#[tauri::command(async)]
pub fn add_stranger(app: AppHandle) {
    engine::adopt_stranger(&app);
    let _ = engine::refresh(&app);
}

#[tauri::command(async)]
pub fn edit(app: AppHandle, id: String, username: String, password: String, note: String) {
    let state = app.state::<App>();
    let old = vault::login_of(&state.dir, &id);
    let typed = !password.is_empty();
    let login = clean(Login {
        username,
        password: if typed {
            password
        } else {
            old.as_ref().map(|l| l.password.clone()).unwrap_or_default()
        },
    });
    let fresh = login.filter(|login| old.as_ref() != Some(login));
    if let Some(login) = &fresh {
        if !vault::save_login(&state.dir, &id, login) {
            engine::tell(&app, true, "Windows could not encrypt the password");
            return;
        }
    }
    let waiting = state.store.write(|d| {
        let account = d.get_mut(&id)?;
        account.note = note.trim().chars().take(40).collect();
        if fresh.is_some() {
            account.problem.clear();
        }
        Some(account.clone())
    });
    engine::changed(&app);
    let sign_in = fresh.is_some()
        && waiting.is_some_and(|account| !engine::has_session(&state.dir, &account));
    if sign_in {
        thread::spawn(move || engine::collect(&app, &[id]));
    }
}

#[tauri::command(async)]
pub fn remove(app: AppHandle, id: String) {
    let state = app.state::<App>();
    let _ = fs::remove_file(session::file_for(&state.dir, &id));
    let _ = fs::remove_file(vault::login_file(&state.dir, &id));
    state.store.write(|d| d.accounts.retain(|a| a.id != id));
    engine::live(&app, |live| {
        if live.active.as_deref() == Some(&id) {
            live.active = None;
        }
    });
    engine::changed(&app);
}

#[tauri::command(async)]
pub fn open_account(app: AppHandle, id: String) {
    engine::open(&app, &id);
}

#[tauri::command(async)]
pub fn sign_in_again(app: AppHandle, id: String) {
    app.state::<App>().store.write(|d| {
        if let Some(account) = d.get_mut(&id) {
            account.expired = true;
        }
    });
    engine::live(&app, |live| live.active = None);
    engine::open(&app, &id);
}

#[tauri::command(async)]
pub fn cancel(app: AppHandle) {
    app.state::<App>().stop.store(true, Ordering::Relaxed);
}

#[tauri::command(async)]
pub fn set_offline(app: AppHandle, on: bool) -> bool {
    let found = !on || client::deceive().is_some();
    if found {
        app.state::<App>().store.write(|d| d.offline = on);
        engine::changed(&app);
    }
    found
}

#[tauri::command(async)]
pub fn get_deceive() {
    if !cfg!(feature = "offscreen") {
        let _ = open::that_detached("https://github.com/molenzwiebel/Deceive/releases/latest");
    }
}

#[tauri::command(async)]
pub fn refresh(app: AppHandle) -> Result<usize, &'static str> {
    engine::refresh(&app)
}

#[tauri::command(async)]
pub fn profile(app: AppHandle, id: String) -> Option<String> {
    let url = app.state::<App>().store.read(|d| d.get(&id).map(profile_url))?;
    if !cfg!(feature = "offscreen") {
        let _ = open::that_detached(&url);
    }
    Some(url)
}

fn profile_url(account: &Account) -> String {
    let path: String = format!("{}-{}", account.name, account.tag)
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("https://www.leagueofgraphs.com/summoner/{}/{path}", account.region)
}

#[tauri::command(async)]
pub fn icon(app: AppHandle, id: u32) -> Option<String> {
    let bytes = engine::art(
        &app,
        &format!("icon-{id}.jpg"),
        &format!("/lol-game-data/assets/v1/profile-icons/{id}.jpg"),
        &format!("rcp-be-lol-game-data/global/default/v1/profile-icons/{id}.jpg"),
    )?;
    Some(format!("data:image/jpeg;base64,{}", STANDARD.encode(bytes)))
}

#[tauri::command(async)]
pub fn crest(app: AppHandle, tier: String) -> Option<String> {
    let tier = tier.to_lowercase();
    if !TIERS.contains(&tier.as_str()) {
        return None;
    }
    let bytes = engine::art(
        &app,
        &format!("crest-{tier}.svg"),
        "",
        &format!("rcp-fe-lol-static-assets/global/default/images/ranked-mini-crests/{tier}.svg"),
    )?;
    Some(format!("data:image/svg+xml;base64,{}", STANDARD.encode(bytes)))
}

#[tauri::command(async)]
pub fn drag(window: WebviewWindow) {
    let _ = window.start_dragging();
}

#[tauri::command(async)]
pub fn minimize(app: AppHandle, window: WebviewWindow) {
    let state = app.state::<App>();
    if state.tray.load(Ordering::Relaxed) && state.store.read(|d| d.settings.tray) {
        state.hidden.store(true, Ordering::Relaxed);
        let _ = window.destroy();
    } else {
        let _ = window.minimize();
    }
}

#[tauri::command(async)]
pub fn close(window: WebviewWindow) {
    let _ = window.close();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_address_handles_spaces_and_accents() {
        let account = |name: &str, tag: &str, region: &str| Account {
            name: name.into(),
            tag: tag.into(),
            region: region.into(),
            ..Account::default()
        };
        assert_eq!(
            profile_url(&account("Teio", "EUW", "euw")),
            "https://www.leagueofgraphs.com/summoner/euw/Teio-EUW"
        );
        assert_eq!(
            profile_url(&account("Zoë Ågren", "TR1", "tr")),
            "https://www.leagueofgraphs.com/summoner/tr/Zo%C3%AB%20%C3%85gren-TR1"
        );
    }
}
