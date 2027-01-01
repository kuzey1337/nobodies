use crate::{
    client::{self, Local, Paths},
    login::{self, Outcome, Watcher},
    session::{self, Identity, Snapshot},
    store::{now, Account, Decay, Rank, DAY, SOON},
    vault::{self, Login},
    words::Words,
    App,
};
use serde::Serialize;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};

const RANK_EVERY: Duration = Duration::from_secs(300);
const LAUNCH_LIMIT: Duration = Duration::from_secs(90);
const RANK_LIMIT: Duration = Duration::from_secs(150);
const SIGNED_OUT_FOR: Duration = Duration::from_secs(5);

#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Live {
    pub active: Option<String>,
    pub stranger: Option<Identity>,
    pub league: bool,
    pub busy: Option<Busy>,
    pub queue: Vec<String>,
    pub refreshing: bool,
}

#[derive(Clone, Serialize)]
pub struct Busy {
    pub id: String,
    pub step: &'static str,
    pub hand: bool,
}

#[derive(Clone, Serialize)]
pub struct Notice {
    text: String,
    bad: bool,
}

enum Fail {
    Everything(&'static str),
    Account(String),
    Stopped,
}

impl From<&'static str> for Fail {
    fn from(text: &'static str) -> Self {
        Self::Everything(text)
    }
}

pub fn changed(app: &AppHandle) {
    let _ = app.emit("changed", ());
}

pub fn tell(app: &AppHandle, bad: bool, text: impl Into<String>) {
    let notice = Notice {
        text: text.into(),
        bad,
    };
    if app.get_webview_window("main").is_some() {
        let _ = app.emit("notice", notice);
    } else {
        *app.state::<App>().missed.lock().unwrap() = Some(notice);
    }
}

pub fn tell_missed(app: &AppHandle) {
    let missed = app.state::<App>().missed.lock().unwrap().take();
    if let Some(notice) = missed {
        let _ = app.emit("notice", notice);
    }
}

pub fn decay_notice(app: &AppHandle) -> Option<String> {
    let store = &app.state::<App>().store;
    if !store.read(|d| d.settings.decay) {
        return None;
    }
    let at = now();
    let mut soon: Vec<_> = store.read(|d| {
        d.accounts
            .iter()
            .filter_map(|a| Some((a.solo.as_ref()?.days_left(at)?, a.name.clone())))
            .filter(|(days, name)| *days <= SOON && !name.is_empty())
            .collect()
    });
    soon.sort();
    let (days, name) = soon.first()?;
    let words = Words::of(app);
    let first = format!("{name} {}", words.decay(*days));
    Some(match soon.len() - 1 {
        0 => first,
        1 => words.fill("{0}, 1 more account soon", &[&first]),
        more => words.fill("{0}, {1} more accounts soon", &[&first, &more.to_string()]),
    })
}

pub fn live<R>(app: &AppHandle, f: impl FnOnce(&mut Live) -> R) -> R {
    f(&mut app.state::<App>().live.lock().unwrap())
}

pub fn has_session(dir: &Path, account: &Account) -> bool {
    let alive = account.session_until.map_or(true, |until| until > now());
    alive && !account.expired && session::file_for(dir, &account.id).is_file()
}

fn keep(app: &AppHandle, paths: &Paths, id: &str, who: &Identity) {
    let state = app.state::<App>();
    let saved = session::identity(&paths.riot).is_some_and(|on_disk| on_disk.puuid == who.puuid)
        && Snapshot::take(&paths.riot)
            .and_then(|snapshot| serde_json::to_vec(&snapshot).map_err(Into::into))
            .and_then(|bytes| vault::save(&session::file_for(&state.dir, id), &bytes))
            .is_ok();
    update(app, id, |account| {
        account.puuid = Some(who.puuid.clone());
        account.name = who.name.clone();
        account.tag = who.tag.clone();
        if let Some(region) = &who.region {
            account.region = region.clone();
        }
        account.session_until = who.until;
        account.expired = !saved;
        account.missing = false;
        account.problem.clear();
        if account.ranked_at.is_none() {
            state.stale.store(true, Ordering::Relaxed);
        }
    });
}

fn known(app: &AppHandle, who: &Identity) -> Option<String> {
    app.state::<App>()
        .store
        .read(|d| d.find(&who.puuid, &who.name, &who.tag))
}

fn read_session(app: &AppHandle, paths: &Paths, adopt: bool) {
    let Some(who) = session::identity(&paths.riot) else {
        live(app, |l| {
            l.stranger = None;
            if !l.league {
                l.active = None;
            }
        });
        changed(app);
        return;
    };
    let id = known(app, &who).or_else(|| adopt.then(|| add_identity(app, paths, &who)).flatten());
    match id {
        Some(id) => {
            keep(app, paths, &id, &who);
            live(app, |l| {
                l.active = Some(id);
                l.stranger = None;
            });
        }
        None => live(app, |l| {
            l.active = None;
            l.stranger = Some(who);
        }),
    }
    changed(app);
}

fn add_identity(app: &AppHandle, paths: &Paths, who: &Identity) -> Option<String> {
    let region = who
        .region
        .clone()
        .or_else(|| session::configured_region(&paths.riot))
        .unwrap_or_else(|| "euw".into());
    app.state::<App>()
        .store
        .write(|d| d.add(&who.name, &who.tag, &region))
}

pub fn adopt_stranger(app: &AppHandle) {
    if let Some(paths) = app.state::<App>().paths.clone() {
        read_session(app, &paths, true);
    }
}

fn begin(app: &AppHandle, id: &str) -> bool {
    let free = live(app, |l| {
        if l.busy.is_some() {
            return false;
        }
        l.busy = Some(Busy {
            id: id.into(),
            step: "Starting",
            hand: false,
        });
        true
    });
    if free {
        app.state::<App>().stop.store(false, Ordering::Relaxed);
        changed(app);
    }
    free
}

pub fn drop_blank(app: &AppHandle, ids: &[String]) {
    let state = app.state::<App>();
    let blank = |a: &Account| {
        ids.contains(&a.id) && a.name.is_empty() && !vault::login_file(&state.dir, &a.id).is_file()
    };
    if state.store.read(|d| d.accounts.iter().any(blank)) {
        state.store.write(|d| d.accounts.retain(|a| !blank(a)));
    }
}

fn end(app: &AppHandle) {
    live(app, |l| {
        l.busy = None;
        l.queue.clear();
    });
    changed(app);
}

fn step(app: &AppHandle, step: &'static str, hand: bool) {
    live(app, |l| {
        if let Some(busy) = &mut l.busy {
            (busy.step, busy.hand) = (step, hand);
        }
    });
    changed(app);
}

fn stopped(app: &AppHandle) -> bool {
    app.state::<App>().stop.load(Ordering::Relaxed)
}

fn report(app: &AppHandle, id: &str, fail: &Fail) {
    match fail {
        Fail::Everything(text) => tell(app, true, *text),
        Fail::Account(text) => {
            let state = app.state::<App>();
            if vault::login_file(&state.dir, id).is_file() {
                update(app, id, |a| a.problem = text.clone());
            } else {
                tell(app, true, text.as_str());
            }
        }
        Fail::Stopped => {}
    }
}

pub fn open(app: &AppHandle, id: &str) {
    if !begin(app, id) {
        return;
    }
    if let Err(fail) = switch(app, id, true) {
        report(app, id, &fail);
    }
    end(app);
}

pub fn open_quietly(app: &AppHandle, id: &str) -> bool {
    let state = app.state::<App>();
    let before = state.missed.lock().unwrap().take();
    open(app, id);
    let troubled = state
        .store
        .read(|d| d.get(id).is_some_and(|a| !a.problem.is_empty()));
    let mut missed = state.missed.lock().unwrap();
    if troubled || missed.is_some() {
        return false;
    }
    *missed = before;
    true
}

pub fn add_by_hand(app: &AppHandle, region: &str) {
    if live(app, |l| l.busy.is_some()) {
        tell(app, true, "Wait for the current sign in to finish");
        return;
    }
    let id = app.state::<App>().store.write(|d| d.insert("", "", region));
    open(app, &id);
    drop_blank(app, &[id]);
    changed(app);
}

pub fn collect(app: &AppHandle, ids: &[String]) {
    let Some(first) = ids.first() else { return };
    if !begin(app, first) {
        tell(app, false, "Saved. Click it when the current sign in is done");
        return;
    }
    collect_all(app, ids);
    end(app);
}

fn collect_all(app: &AppHandle, ids: &[String]) {
    let mut good = Vec::new();
    let mut open = None;
    for (n, id) in ids.iter().enumerate() {
        focus(app, id, &ids[n + 1..]);
        let last = n + 1 == ids.len();
        match switch(app, id, last) {
            Ok(id) => {
                open = last.then(|| id.clone());
                good.push(id);
            }
            Err(fail) => {
                report(app, id, &fail);
                if !matches!(fail, Fail::Account(_)) {
                    return;
                }
            }
        }
    }

    let region_of = |id: &str| {
        app.state::<App>()
            .store
            .read(|d| d.get(id).map(|a| a.region.clone()))
    };
    let mut seen = Vec::new();
    for id in open.iter().chain(&good) {
        let Some(region) = region_of(id).filter(|region| !seen.contains(region)) else {
            continue;
        };
        seen.push(region.clone());
        let more = good
            .iter()
            .any(|other| region_of(other).is_some_and(|region| !seen.contains(&region)));
        if open.as_ref() != Some(id) {
            focus(app, id, &[]);
            if let Err(fail) = switch(app, id, true) {
                report(app, id, &fail);
                continue;
            }
        }
        if more {
            step(app, "Loading ranks", false);
            wait_for_ranks(app, &region, &good);
        }
        if stopped(app) {
            return;
        }
    }
}

fn focus(app: &AppHandle, id: &str, rest: &[String]) {
    live(app, |l| {
        l.busy = Some(Busy {
            id: id.into(),
            step: "Starting",
            hand: false,
        });
        l.queue = rest.to_vec();
    });
    changed(app);
}

fn wait_for_ranks(app: &AppHandle, region: &str, ids: &[String]) {
    let start = Instant::now();
    let ranked = || {
        app.state::<App>()
            .store
            .read(|d| {
                ids.iter()
                    .filter_map(|id| d.get(id))
                    .filter(|account| account.region == region)
                    .all(|account| account.ranked_at.is_some())
            })
    };
    while start.elapsed() < RANK_LIMIT && !stopped(app) && !ranked() {
        thread::sleep(Duration::from_millis(400));
    }
}

fn offline_tool(app: &AppHandle) -> Result<Option<PathBuf>, &'static str> {
    if !app.state::<App>().store.read(|d| d.offline) {
        return Ok(None);
    }
    let tool = client::deceive().ok_or("Deceive.exe is missing. Put it in Downloads or turn offline mode off")?;
    client::stay_offline();
    Ok(Some(tool))
}

fn switch(app: &AppHandle, id: &str, league: bool) -> Result<String, Fail> {
    let state = app.state::<App>();
    let paths = state.paths.clone().ok_or("Riot Client was not found")?;
    let account = state
        .store
        .read(|d| d.get(id).cloned())
        .ok_or("This account is not in the list")?;
    let active = live(app, |l| l.active.clone());
    if league && active.as_deref() == Some(id) && client::league_open() {
        client::launch(&paths, None, true);
        return Ok(id.into());
    }
    if client::in_game(&paths) {
        return Err("You are in a game. Try again when it ends".into());
    }

    let login = vault::login_of(&state.dir, id);
    let ready = has_session(&state.dir, &account);
    let tool = offline_tool(app)?;
    update(app, id, |a| a.problem.clear());

    step(app, "Closing Riot", false);
    if !client::close_all(&paths) {
        return Err("Riot Client did not close. Close it and try again".into());
    }
    read_session(app, &paths, true);
    live(app, |l| l.active = None);

    if ready {
        place(&state.dir, &paths, id)?;
    } else {
        session::forget(&paths.riot).map_err(|_| "The old Riot sign in could not be cleared")?;
    }
    step(app, if league { "Opening LoL" } else { "Opening Riot" }, false);
    if !client::launch(&paths, tool.as_deref(), league) {
        return Err("Riot Client did not start".into());
    }
    update(app, id, |a| a.used_at = Some(now()));

    if ready {
        match stayed_signed_in(app, &paths) {
            Some(true) => {
                live(app, |l| l.active = Some(id.into()));
                return Ok(id.into());
            }
            Some(false) => update(app, id, |a| a.expired = true),
            None => return Err(Fail::Stopped),
        }
    }
    sign_in(app, &paths, id, login.as_ref())
}

fn sign_in(app: &AppHandle, paths: &Paths, id: &str, login: Option<&Login>) -> Result<String, Fail> {
    let state = app.state::<App>();
    let signed_in = || who_is_in(paths);
    let say = |text, hand| step(app, text, hand);
    let outcome = match login {
        Some(login) => login::run(login, &state.stop, signed_in, say),
        None => login::by_hand(&state.stop, signed_in, say),
    };
    let who = match outcome {
        Outcome::Done(who) => who,
        Outcome::Refused(text) => return Err(Fail::Account(text)),
        Outcome::Stopped => return Err(Fail::Stopped),
        Outcome::NoForm => return Err(Fail::Account("The Riot sign in page did not open".into())),
        Outcome::Late => return Err(Fail::Account("The sign in was not finished".into())),
    };
    step(app, "Saving", false);
    settle(paths);
    let id = claim(app, paths, id, &who);
    keep(app, paths, &id, &who);
    live(app, |l| {
        l.active = Some(id.clone());
        l.stranger = None;
    });
    changed(app);
    Ok(id)
}

fn claim(app: &AppHandle, paths: &Paths, id: &str, who: &Identity) -> String {
    let state = app.state::<App>();
    let Some(account) = state.store.read(|d| d.get(id).cloned()) else {
        return id.into();
    };
    let fits = account.puuid.as_ref().map_or(true, |puuid| *puuid == who.puuid);
    let target = known(app, who)
        .or_else(|| fits.then(|| id.to_string()))
        .or_else(|| add_identity(app, paths, who))
        .unwrap_or_else(|| id.into());
    if target != id {
        let (from, to) = (vault::login_file(&state.dir, id), vault::login_file(&state.dir, &target));
        let _ = fs::rename(from, to);
        if account.name.is_empty() {
            state.store.write(|d| d.accounts.retain(|a| a.id != id));
            live(app, |l| {
                if let Some(busy) = &mut l.busy {
                    busy.id = target.clone();
                }
            });
        }
    }
    target
}

fn who_is_in(paths: &Paths) -> Option<Identity> {
    session::identity(&paths.riot).or_else(|| {
        let lcu = client::league(paths)?;
        let me = lcu.get("/lol-summoner/v1/current-summoner", &[]).ok()?;
        let (puuid, name, tag) = (text(&me, "puuid"), text(&me, "gameName"), text(&me, "tagLine"));
        (!puuid.is_empty() && !name.is_empty()).then(|| Identity {
            puuid,
            name,
            tag,
            region: league_region(&lcu),
            until: None,
        })
    })
}

fn league_region(lcu: &Local) -> Option<String> {
    let answer = lcu.get("/riotclient/region-locale", &[]).ok()?;
    session::region_slug(&text(&answer, "region"))
}

fn settle(paths: &Paths) {
    let start = Instant::now();
    let mut stamp = session::stamp(&paths.riot);
    let mut still = Instant::now();
    while start.elapsed() < Duration::from_secs(7) && still.elapsed() < Duration::from_millis(1600) {
        thread::sleep(Duration::from_millis(200));
        let fresh = session::stamp(&paths.riot);
        if fresh != stamp {
            stamp = fresh;
            still = Instant::now();
        }
    }
}

fn place(dir: &Path, paths: &Paths, id: &str) -> Result<(), &'static str> {
    let snapshot: Snapshot = vault::load(&session::file_for(dir, id))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or("The saved sign in could not be read")?;
    let before = Snapshot::take(&paths.riot).map_err(|_| "The Riot sign in could not be read")?;
    if snapshot.put_back(&paths.riot).is_err() {
        let _ = before.put_back(&paths.riot);
        return Err("The account could not be switched");
    }
    Ok(())
}

fn stayed_signed_in(app: &AppHandle, paths: &Paths) -> Option<bool> {
    let watcher = Watcher::new();
    let start = Instant::now();
    let mut lost: Option<Instant> = None;
    let mut asked = 0;
    while start.elapsed() < LAUNCH_LIMIT {
        thread::sleep(Duration::from_millis(500));
        if stopped(app) {
            return None;
        }
        asked = if watcher.asks_to_sign_in() { asked + 1 } else { 0 };
        if asked >= 3 {
            return Some(false);
        }
        if session::identity(&paths.riot).is_some() {
            lost = None;
            if asked == 0 && client::league(paths).is_some() {
                return Some(true);
            }
        } else if lost.get_or_insert_with(Instant::now).elapsed() > SIGNED_OUT_FOR {
            return Some(false);
        }
    }
    Some(true)
}

pub fn refresh(app: &AppHandle) -> Result<usize, &'static str> {
    let state = app.state::<App>();
    let paths = state.paths.clone().ok_or("Riot Client was not found")?;
    let lcu = client::league(&paths).ok_or("Open LoL to refresh ranks")?;
    let me = lcu
        .get("/lol-summoner/v1/current-summoner", &[])
        .map_err(|_| "LoL is still loading")?;
    let region = league_region(&lcu).ok_or("The LoL region could not be read")?;
    let free = live(app, |l| !std::mem::replace(&mut l.refreshing, true));
    if !free {
        return Ok(0);
    }
    changed(app);
    let count = refresh_with(app, &lcu, &me, &region);
    live(app, |l| l.refreshing = false);
    changed(app);
    Ok(count)
}

fn refresh_with(app: &AppHandle, lcu: &Local, me: &Value, region: &str) -> usize {
    let state = app.state::<App>();
    let my_puuid = text(me, "puuid");

    let (name, tag) = (text(me, "gameName"), text(me, "tagLine"));
    let mine = state.store.read(|d| d.find(&my_puuid, &name, &tag));
    if let Some(id) = mine {
        update(app, &id, |account| {
            account.region = region.into();
            account.puuid = Some(my_puuid.clone());
        });
        live(app, |l| {
            l.active.get_or_insert(id);
        });
    }

    let accounts = state.store.read(|d| d.accounts.clone());
    let mut count = 0;
    for account in accounts
        .iter()
        .filter(|a| a.region == region && !a.name.is_empty())
    {
        let puuid = match &account.puuid {
            Some(puuid) => puuid.clone(),
            None => {
                let query = [
                    ("gameName", account.name.as_str()),
                    ("tagLine", account.tag.as_str()),
                ];
                match lcu.get("/lol-summoner/v1/alias/lookup", &query) {
                    Ok(found) if !text(&found, "puuid").is_empty() => text(&found, "puuid"),
                    Ok(_) | Err(Some(404)) => {
                        update(app, &account.id, |a| a.missing = true);
                        continue;
                    }
                    Err(_) => continue,
                }
            }
        };
        let profile = lcu.get(&format!("/lol-summoner/v2/summoners/puuid/{puuid}"), &[]);
        let ranks = lcu.get(&format!("/lol-ranked/v1/ranked-stats/{puuid}"), &[]);
        if profile.is_err() && ranks.is_err() {
            continue;
        }
        update(app, &account.id, |a| {
            a.puuid = Some(puuid);
            a.missing = false;
            if let Ok(profile) = &profile {
                a.icon = number(profile, "profileIconId").map(|n| n as u32).or(a.icon);
                a.level = number(profile, "summonerLevel").map(|n| n as u32).or(a.level);
                let (name, tag) = (text(profile, "gameName"), text(profile, "tagLine"));
                if !name.is_empty() && !tag.is_empty() {
                    (a.name, a.tag) = (name, tag);
                }
            }
            if let Ok(ranks) = &ranks {
                let at = now();
                let fresh = |queue: &str, old: &Option<Rank>| {
                    let mut rank = rank_in(ranks, queue, at)?;
                    if let Some(old) = old {
                        rank.keep_decay(old, at);
                    }
                    Some(rank)
                };
                a.solo = fresh("RANKED_SOLO_5x5", &a.solo);
                a.flex = fresh("RANKED_FLEX_SR", &a.flex);
                a.ranked_at = Some(at);
            }
        });
        count += 1;
        changed(app);
        thread::sleep(Duration::from_millis(120));
    }
    count
}

fn update(app: &AppHandle, id: &str, f: impl FnOnce(&mut Account)) {
    app.state::<App>().store.write(|d| {
        if let Some(account) = d.get_mut(id) {
            f(account);
        }
    });
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn number(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(Value::as_i64)
}

fn rank_in(stats: &Value, queue: &str, at: u64) -> Option<Rank> {
    let entry = stats.get("queueMap")?.get(queue)?;
    let tier = text(entry, "tier");
    if tier.is_empty() || tier == "NONE" || tier == "UNRANKED" {
        return Some(Rank::default());
    }
    let division = text(entry, "division");
    Some(Rank {
        tier,
        division: if division == "NA" { String::new() } else { division },
        lp: number(entry, "leaguePoints").unwrap_or(0),
        wins: number(entry, "wins").unwrap_or(0) as u32,
        losses: number(entry, "losses").unwrap_or(0) as u32,
        decay: entry
            .get("warnings")
            .and_then(|warnings| number(warnings, "daysUntilDecay"))
            .filter(|days| *days >= 0)
            .map(|days| Decay { days, at }),
    })
}

pub fn watch(app: AppHandle) {
    let Some(paths) = app.state::<App>().paths.clone() else {
        return;
    };
    let mut seen = None;
    let mut ranked: Option<Instant> = None;
    let mut day = now() / DAY;
    loop {
        if now() / DAY != day {
            day = now() / DAY;
            if let Some(text) = decay_notice(&app) {
                tell(&app, true, text);
            }
            changed(&app);
        }
        if live(&app, |l| l.busy.is_none()) {
            let stamp = Some(session::stamp(&paths.riot));
            if stamp != seen {
                read_session(&app, &paths, false);
                seen = Some(session::stamp(&paths.riot));
            }
        }
        let league = client::league(&paths).is_some();
        let moved = live(&app, |l| std::mem::replace(&mut l.league, league) != league);
        if moved {
            ranked = None;
            seen = None;
            changed(&app);
        }
        let stale = app.state::<App>().stale.swap(false, Ordering::Relaxed);
        if stale {
            ranked = None;
        }
        if league && ranked.map_or(true, |at| at.elapsed() > RANK_EVERY) && refresh(&app).is_ok() {
            ranked = Some(Instant::now());
        }
        thread::sleep(Duration::from_millis(1500));
    }
}

pub fn art(app: &AppHandle, file: &str, local: &str, remote: &str) -> Option<Vec<u8>> {
    let state = app.state::<App>();
    let path = state.dir.join("art").join(file);
    if let Ok(bytes) = fs::read(&path) {
        if !bytes.is_empty() {
            return Some(bytes);
        }
    }
    let from_client = (!local.is_empty())
        .then(|| client::league(state.paths.as_ref()?)?.bytes(local))
        .flatten();
    let bytes = from_client.or_else(|| {
        client::read_body(
            state
                .web
                .get(&format!("https://raw.communitydragon.org/latest/plugins/{remote}"))
                .call()
                .ok()?,
        )
    })?;
    let _ = fs::create_dir_all(path.parent()?);
    let _ = fs::write(&path, &bytes);
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ranks_are_read_from_the_client_answer() {
        let stats = json!({"queueMap": {
            "RANKED_SOLO_5x5": {"tier": "GOLD", "division": "II", "leaguePoints": 45, "wins": 58, "losses": 52},
            "RANKED_FLEX_SR": {"tier": "", "division": "NA", "leaguePoints": 0, "wins": 0, "losses": 0},
            "APEX": {"tier": "MASTER", "division": "NA", "leaguePoints": 210, "wins": 90, "losses": 0,
                "warnings": {"daysUntilDecay": 10, "displayDecayWarning": false}}
        }});
        let solo = rank_in(&stats, "RANKED_SOLO_5x5", 7).unwrap();
        assert_eq!((solo.tier.as_str(), solo.division.as_str(), solo.lp), ("GOLD", "II", 45));
        assert_eq!(solo.decay, None);
        assert_eq!(rank_in(&stats, "RANKED_FLEX_SR", 7), Some(Rank::default()));
        let apex = rank_in(&stats, "APEX", 7).unwrap();
        assert_eq!((apex.division.as_str(), apex.decay), ("", Some(Decay { days: 10, at: 7 })));
        assert_eq!(rank_in(&stats, "MISSING", 7), None);
    }
}
