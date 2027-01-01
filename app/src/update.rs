use crate::{engine, notify, show, App, TESTING};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::Duration,
};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const REPO: &str = "kuzey1337/lol-accounts";
const FILE: &str = "Accounts.exe";
const EVERY: Duration = Duration::from_secs(60 * 60);
const RETRY: Duration = Duration::from_secs(5 * 60);
const LARGEST: u64 = 100 * 1024 * 1024;
const SPARES: usize = 5;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Release {
    pub version: String,
    #[serde(skip)]
    link: String,
    #[serde(skip)]
    hash: String,
}

#[derive(Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    #[default]
    Idle,
    Checking,
    Latest,
    Failed,
    Loading,
}

#[derive(Clone, Default, Serialize)]
pub struct Status {
    step: Step,
    text: String,
    percent: u8,
    release: Option<Release>,
    #[serde(skip)]
    told: String,
}

fn site(name: &str) -> Option<String> {
    if cfg!(feature = "offscreen") {
        return std::env::var("ACCOUNTS_GITHUB").ok();
    }
    Some(format!("https://{name}"))
}

fn numbers(tag: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = tag
        .trim_start_matches('v')
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    parts.try_into().ok()
}

fn read(answer: &Value, home: &str, current: &str) -> Result<Option<Release>, &'static str> {
    let text = |value: &Value, key: &str| value[key].as_str().unwrap_or_default().to_string();
    let tag = text(answer, "tag_name");
    if numbers(&tag).is_none() || numbers(&tag) <= numbers(current) {
        return Ok(None);
    }
    let own = format!("{home}/{REPO}/releases/download/");
    answer["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|asset| text(asset, "name") == FILE)
        .and_then(|asset| {
            let link = text(asset, "browser_download_url");
            let hash = text(asset, "digest").strip_prefix("sha256:")?.to_lowercase();
            (link.starts_with(&own) && hash.len() == 64).then(|| Release {
                version: tag.trim_start_matches('v').into(),
                link,
                hash,
            })
        })
        .map(Some)
        .ok_or("The new version has no file that can be checked")
}

fn latest(web: &ureq::Agent) -> Result<Option<Release>, &'static str> {
    let (Some(api), Some(home)) = (site("api.github.com"), site("github.com")) else {
        return Ok(None);
    };
    let answer = web
        .get(&format!("{api}/repos/{REPO}/releases/latest"))
        .set("User-Agent", "lol-accounts")
        .set("Accept", "application/vnd.github+json")
        .call();
    match answer {
        Ok(answer) => {
            let answer: Value = answer.into_json().map_err(|_| "GitHub sent an odd answer")?;
            read(&answer, &home, CURRENT)
        }
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(ureq::Error::Status(403 | 429, _)) => Err("GitHub is busy. Try again in an hour"),
        Err(ureq::Error::Status(..)) => Err("GitHub did not answer. Try again later"),
        Err(_) => Err("No connection to GitHub"),
    }
}

fn set(app: &AppHandle, f: impl FnOnce(&mut Status)) {
    f(&mut app.state::<App>().update.lock().unwrap());
    engine::changed(app);
}

fn begin(app: &AppHandle, step: Step) -> bool {
    let state = app.state::<App>();
    loop {
        let mut status = state.update.lock().unwrap();
        if status.step == Step::Loading || (status.step, step) == (Step::Checking, Step::Checking) {
            return false;
        }
        if status.step != Step::Checking {
            (status.step, status.percent) = (step, 0);
            status.text.clear();
            return true;
        }
        drop(status);
        thread::sleep(Duration::from_millis(100));
    }
}

pub fn waiting(app: &AppHandle) -> Option<String> {
    let state = app.state::<App>();
    let status = state.update.lock().unwrap();
    let release = status.release.as_ref()?;
    (status.step != Step::Loading).then(|| release.version.clone())
}

fn announce(app: &AppHandle) {
    let Some(version) = waiting(app) else {
        return;
    };
    let state = app.state::<App>();
    let told = std::mem::replace(&mut state.update.lock().unwrap().told, version.clone());
    let seen = app
        .get_webview_window("main")
        .is_some_and(|window| window.is_focused().unwrap_or(false));
    if told != version && !seen {
        let _ = notify::new_version(app, &version);
    }
}

fn every() -> Duration {
    let wish = std::env::var("ACCOUNTS_EVERY").ok().filter(|_| TESTING);
    wish.and_then(|text| text.parse().ok())
        .map_or(EVERY, Duration::from_secs)
}

pub fn check(app: &AppHandle, quiet: bool) -> bool {
    if !begin(app, Step::Checking) {
        return true;
    }
    engine::changed(app);
    let found = latest(&app.state::<App>().web);
    let worked = found.is_ok();
    set(app, |status| match found {
        Ok(release) => {
            status.step = if release.is_some() { Step::Idle } else { Step::Latest };
            status.release = release;
        }
        Err(_) if quiet => status.step = Step::Idle,
        Err(text) => (status.step, status.text) = (Step::Failed, text.into()),
    });
    worked
}

pub fn keep_checking(app: AppHandle) {
    thread::sleep(Duration::from_secs(3));
    loop {
        let worked = check(&app, true);
        announce(&app);
        thread::sleep(if worked { every() } else { RETRY });
    }
}

pub fn install_from_outside(app: &AppHandle) {
    let app = app.clone();
    thread::spawn(move || {
        if !install(&app) && app.get_webview_window("main").is_none() {
            show(&app);
        }
    });
}

pub fn install(app: &AppHandle) -> bool {
    let state = app.state::<App>();
    if engine::live(app, |l| l.busy.is_some()) {
        engine::tell(app, true, "Wait for the current sign in to finish");
        return false;
    }
    if !begin(app, Step::Loading) {
        return false;
    }
    engine::changed(app);
    let release = match latest(&state.web) {
        Ok(Some(release)) => Ok(release),
        Ok(None) => {
            set(app, |status| (status.step, status.release) = (Step::Latest, None));
            return false;
        }
        Err(text) => Err(text),
    };
    let done = release.and_then(|release| {
        set(app, |status| status.release = Some(release.clone()));
        let exe = std::env::current_exe().map_err(|_| "Accounts.exe was not found")?;
        let mut shown = 0;
        fetch(&state.web, &release, &exe, |percent| {
            if percent >= shown + 3 {
                shown = percent;
                set(app, |status| status.percent = percent);
            }
        })?;
        restart(&exe)
    });
    match done {
        Ok(()) => {
            notify::clear();
            app.exit(0);
            true
        }
        Err(text) => {
            set(app, |status| (status.step, status.text) = (Step::Failed, text.into()));
            engine::tell(app, true, text);
            false
        }
    }
}

fn fetch(
    web: &ureq::Agent,
    release: &Release,
    exe: &Path,
    say: impl FnMut(u8),
) -> Result<(), &'static str> {
    let fresh = exe.with_extension("update");
    let result = download(web, release, &fresh, say).and_then(|_| swap(&fresh, exe));
    if result.is_err() {
        let _ = fs::remove_file(&fresh);
    }
    result
}

fn download(
    web: &ureq::Agent,
    release: &Release,
    file: &Path,
    mut say: impl FnMut(u8),
) -> Result<(), &'static str> {
    const LOCKED: &str = "This folder is read only. Move Accounts.exe to another folder";
    const BROKEN: &str = "The download stopped. Nothing was changed";
    let answer = web
        .get(&release.link)
        .set("User-Agent", "lol-accounts")
        .timeout(Duration::from_secs(600))
        .call()
        .map_err(|_| BROKEN)?;
    let length: u64 = answer
        .header("Content-Length")
        .and_then(|text| text.parse().ok())
        .unwrap_or(0);
    let mut out = fs::File::create(file).map_err(|_| LOCKED)?;
    let mut body = answer.into_reader().take(LARGEST);
    let mut hash = Sha256::new();
    let mut piece = vec![0; 64 * 1024];
    let mut done = 0;
    loop {
        let size = body.read(&mut piece).map_err(|_| BROKEN)?;
        if size == 0 {
            break;
        }
        out.write_all(&piece[..size]).map_err(|_| LOCKED)?;
        hash.update(&piece[..size]);
        done += size as u64;
        if length > 0 {
            say((done * 100 / length).min(100) as u8);
        }
    }
    out.sync_all().map_err(|_| LOCKED)?;
    let hash: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if hash == release.hash {
        Ok(())
    } else {
        Err("The download was damaged. Nothing was changed")
    }
}

fn spare(exe: &Path, n: usize) -> PathBuf {
    exe.with_extension(format!("replaced{n}"))
}

fn swap(fresh: &Path, exe: &Path) -> Result<(), &'static str> {
    const FAILED: &str = "Accounts.exe could not be replaced. Nothing was changed";
    let old = (0..SPARES)
        .map(|n| spare(exe, n))
        .find(|file| fs::remove_file(file).is_ok() || !file.exists())
        .ok_or(FAILED)?;
    fs::rename(exe, &old).map_err(|_| FAILED)?;
    fs::rename(fresh, exe).map_err(|_| {
        let _ = fs::rename(&old, exe);
        FAILED
    })
}

fn restart(exe: &Path) -> Result<(), &'static str> {
    Command::new(exe)
        .args(["--after", &std::process::id().to_string()])
        .spawn()
        .map(|_| ())
        .map_err(|_| "The update is ready. Close the app and open it again")
}

pub fn was_updated() -> bool {
    let mut args = std::env::args().skip_while(|arg| arg != "--after").skip(1);
    let Some(old) = args.next().and_then(|id| id.parse().ok()) else {
        return false;
    };
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, old);
        if !process.is_null() {
            WaitForSingleObject(process, 15_000);
            CloseHandle(process);
        }
    }
    true
}

pub fn tidy() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    for file in (0..SPARES).map(|n| spare(&exe, n)) {
        for _ in 0..20 {
            if fs::remove_file(&file).is_ok() || !file.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(250));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const HOME: &str = "https://github.com";

    fn release(tag: &str, link: &str, digest: &str) -> Value {
        let file = json!({"name": FILE, "digest": digest, "browser_download_url": link});
        json!({"tag_name": tag, "assets": [{"name": "other.zip"}, file]})
    }

    fn good() -> (String, String) {
        (
            format!("{HOME}/{REPO}/releases/download/v9.0.0/{FILE}"),
            format!("sha256:{}", "a".repeat(64)),
        )
    }

    #[test]
    fn only_a_higher_version_is_an_update() {
        let (link, digest) = good();
        for (tag, newer) in [
            ("v0.5.1", true),
            ("v0.10.0", true),
            ("v1.0.0", true),
            ("v0.5.0", false),
            ("v0.4.9", false),
            ("nightly", false),
            ("v0.6", false),
            ("v0.6.0-beta", false),
            ("", false),
        ] {
            let found = read(&release(tag, &link, &digest), HOME, "0.5.0").unwrap();
            assert_eq!(found.is_some(), newer, "{tag}");
        }
    }

    #[test]
    fn a_file_that_cannot_be_checked_is_refused() {
        let (link, digest) = good();
        let other = link.replace(REPO, "someone/lol-accounts");
        for (link, digest) in [(&other, digest.as_str()), (&link, ""), (&link, "sha256:abc")] {
            assert!(read(&release("v9.0.0", link, digest), HOME, "0.5.0").is_err());
        }
        assert!(read(&json!({"tag_name": "v9.0.0"}), HOME, "0.5.0").is_err());
    }

    #[test]
    fn a_failed_swap_keeps_the_old_file() {
        let dir = std::env::temp_dir().join(format!("accounts-update-{}", crate::store::now()));
        fs::create_dir_all(&dir).unwrap();
        let (exe, fresh) = (dir.join(FILE), dir.join("Accounts.update"));
        fs::write(&exe, "old").unwrap();
        assert!(swap(&fresh, &exe).is_err());
        assert_eq!(fs::read_to_string(&exe).unwrap(), "old");
        fs::write(&fresh, "new").unwrap();
        assert!(swap(&fresh, &exe).is_ok());
        assert_eq!(fs::read_to_string(&exe).unwrap(), "new");
        assert_eq!(fs::read_to_string(spare(&exe, 0)).unwrap(), "old");
        fs::remove_dir_all(dir).unwrap();
    }
}
