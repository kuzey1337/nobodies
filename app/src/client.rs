use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, OnceLock},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE},
    },
};

const TESTING: bool = cfg!(feature = "offscreen");
const CLIENTS: &[&str] = if TESTING {
    &["FakeRiot.exe", "FakeDeceive*"]
} else {
    &[
        "Deceive*",
        "LeagueClient.exe",
        "LeagueClientUx.exe",
        "LeagueClientUxRender.exe",
        "LeagueCrashHandler64.exe",
        "Riot Client.exe",
        "RiotClientServices.exe",
        "RiotClientCrashHandler.exe",
    ]
};
const LEAGUE: &str = if TESTING { "FakeRiot.exe" } else { "LeagueClient.exe" };
const GAMES: &[&str] = if TESTING {
    &["FakeGame.exe"]
} else {
    &[
        "League of Legends.exe",
        "TFTClient.exe",
        "VALORANT-Win64-Shipping.exe",
        "LoR.exe",
    ]
};
const BUSY_PHASES: [&str; 5] = [
    "ReadyCheck",
    "ChampSelect",
    "GameStart",
    "InProgress",
    "Reconnect",
];

#[derive(Clone)]
pub struct Paths {
    pub riot: PathBuf,
    pub league_lock: PathBuf,
    pub exe: PathBuf,
}

impl Paths {
    pub fn find() -> Option<Self> {
        if TESTING {
            let root = PathBuf::from(std::env::var_os("ACCOUNTS_TEST")?);
            return Some(Self {
                riot: root.join("client"),
                league_lock: root.join("league").join("lockfile"),
                exe: root.join("FakeRiot.exe"),
            });
        }
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        let shared = PathBuf::from(std::env::var_os("ProgramData")?);
        let installs: Value = fs::read(shared.join("Riot Games").join("RiotClientInstalls.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let exe = ["rc_live", "rc_default"]
            .iter()
            .filter_map(|key| installs.get(key)?.as_str())
            .map(PathBuf::from)
            .chain([PathBuf::from(r"C:\Riot Games\Riot Client\RiotClientServices.exe")])
            .find(|path| path.is_file())?;
        let league = installs
            .get("associated_client")
            .and_then(Value::as_object)
            .and_then(|all| all.keys().find(|key| key.contains("League of Legends")))
            .map_or_else(|| PathBuf::from(r"C:\Riot Games\League of Legends"), PathBuf::from);
        Some(Self {
            riot: local.join("Riot Games").join("Riot Client"),
            league_lock: league.join("lockfile"),
            exe,
        })
    }
}

pub struct Local {
    base: String,
    key: String,
}

fn local_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let mut builder = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(5))
            .redirects(0);
        if let Ok(tls) = native_tls::TlsConnector::builder()
            .danger_accept_invalid_certs(true)
            .danger_accept_invalid_hostnames(true)
            .build()
        {
            builder = builder.tls_connector(Arc::new(tls));
        }
        builder.build()
    })
}

impl Local {
    pub fn from_lock(lockfile: &Path) -> Option<Self> {
        let text = fs::read_to_string(lockfile).ok()?;
        let parts: Vec<_> = text.trim().split(':').collect();
        let [_, _, port, password, protocol] = parts[..] else {
            return None;
        };
        let port: u16 = port.parse().ok()?;
        if !matches!(protocol, "https" | "http") {
            return None;
        }
        Some(Self {
            base: format!("{protocol}://127.0.0.1:{port}"),
            key: format!("Basic {}", STANDARD.encode(format!("riot:{password}"))),
        })
    }

    pub fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, Option<u16>> {
        let mut request = local_agent()
            .get(&format!("{}{path}", self.base))
            .set("Authorization", &self.key);
        for (name, value) in query {
            request = request.query(name, value);
        }
        match request.call() {
            Ok(answer) => answer.into_json().map_err(|_| None),
            Err(ureq::Error::Status(code, _)) => Err(Some(code)),
            Err(_) => Err(None),
        }
    }

    pub fn bytes(&self, path: &str) -> Option<Vec<u8>> {
        let answer = local_agent()
            .get(&format!("{}{path}", self.base))
            .set("Authorization", &self.key)
            .call()
            .ok()?;
        read_body(answer)
    }

    pub fn post(&self, path: &str) -> bool {
        local_agent()
            .post(&format!("{}{path}", self.base))
            .set("Authorization", &self.key)
            .send_bytes(&[])
            .is_ok()
    }

    pub fn phase(&self) -> Option<String> {
        let phase = self.get("/lol-gameflow/v1/gameflow-phase", &[]).ok()?;
        phase.as_str().map(Into::into)
    }
}

pub fn read_body(answer: ureq::Response) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    answer
        .into_reader()
        .take(2 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    (!bytes.is_empty()).then_some(bytes)
}

fn processes() -> Vec<(u32, String)> {
    let mut found = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            let end = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(260);
            found.push((
                entry.th32ProcessID,
                String::from_utf16_lossy(&entry.szExeFile[..end]),
            ));
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    found
}

fn matches(name: &str, wanted: &str) -> bool {
    let name = name.to_ascii_lowercase();
    match wanted.to_ascii_lowercase().strip_suffix('*') {
        Some(start) => name.starts_with(start) && name.ends_with(".exe"),
        None => name == wanted.to_ascii_lowercase(),
    }
}

pub fn running(names: &[&str]) -> Vec<u32> {
    processes()
        .into_iter()
        .filter(|(_, name)| names.iter().any(|wanted| matches(name, wanted)))
        .map(|(pid, _)| pid)
        .collect()
}

fn wait_until_gone(names: &[&str], limit: Duration) -> bool {
    let start = Instant::now();
    loop {
        if running(names).is_empty() {
            return true;
        }
        if start.elapsed() > limit {
            return false;
        }
        thread::sleep(Duration::from_millis(150));
    }
}

pub fn league_open() -> bool {
    !running(&[LEAGUE]).is_empty()
}

pub fn league(paths: &Paths) -> Option<Local> {
    league_open()
        .then(|| Local::from_lock(&paths.league_lock))
        .flatten()
}

pub fn in_game(paths: &Paths) -> bool {
    if !running(GAMES).is_empty() {
        return true;
    }
    league(paths)
        .and_then(|lcu| lcu.phase())
        .is_some_and(|phase| BUSY_PHASES.contains(&phase.as_str()))
}

pub fn close_all(paths: &Paths) -> bool {
    if let Some(lcu) = league(paths) {
        lcu.post("/process-control/v1/process/quit");
        wait_until_gone(&[LEAGUE], Duration::from_secs(6));
    }
    for _ in 0..4 {
        for pid in running(CLIENTS) {
            unsafe {
                let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
                if !handle.is_null() {
                    TerminateProcess(handle, 0);
                    CloseHandle(handle);
                }
            }
        }
        if wait_until_gone(CLIENTS, Duration::from_millis(1500)) {
            thread::sleep(Duration::from_millis(300));
            return true;
        }
    }
    false
}

fn deceive_in(folder: &Path) -> Option<PathBuf> {
    let start = if TESTING { "fakedeceive" } else { "deceive" };
    let mut found: Vec<_> = fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            name.starts_with(start) && name.ends_with(".exe")
        })
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    found.sort();
    found.pop().map(|(_, path)| path)
}

pub fn deceive() -> Option<PathBuf> {
    if TESTING {
        return deceive_in(Path::new(&std::env::var_os("ACCOUNTS_TEST")?));
    }
    let folder = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let user = folder("USERPROFILE")?;
    let beside = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.to_path_buf()));
    beside
        .into_iter()
        .chain(["Downloads", "Desktop", "Documents", "OneDrive\\Desktop"].map(|name| user.join(name)))
        .chain(folder("LOCALAPPDATA").map(|dir| dir.join("Programs\\Deceive")))
        .chain(folder("ProgramFiles").map(|dir| dir.join("Deceive")))
        .find_map(|dir| deceive_in(&dir))
}

pub fn stay_offline() {
    let root = if TESTING { "ACCOUNTS_TEST" } else { "APPDATA" };
    let Some(dir) = std::env::var_os(root).map(|dir| PathBuf::from(dir).join("Deceive")) else {
        return;
    };
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(dir.join("status"), "offline");
    let startup = dir.join("startupStatus");
    if fs::read_to_string(&startup).is_ok_and(|text| text == "chat" || text == "mobile") {
        let _ = fs::write(startup, "offline");
    }
}

pub fn launch(paths: &Paths, tool: Option<&Path>, league: bool) -> bool {
    let exe = tool.unwrap_or(&paths.exe);
    let args: &[&str] = match (tool.is_some(), league) {
        (true, true) => &["LoL"],
        (true, false) => &["RiotClient"],
        (false, true) => &["--launch-product=league_of_legends", "--launch-patchline=live"],
        (false, false) => &[],
    };
    let mut command = Command::new(exe);
    if let Some(dir) = exe.parent() {
        command.current_dir(dir);
    }
    command
        .args(args)
        .env_remove("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS")
        .spawn()
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lockfile_is_checked_before_use() {
        let file = std::env::temp_dir().join(format!("accounts-lock-{}", crate::store::now()));
        fs::write(&file, "LeagueClient:12:51000:secret:https").unwrap();
        let local = Local::from_lock(&file).unwrap();
        assert_eq!(local.base, "https://127.0.0.1:51000");
        for broken in ["", "a:b:c", "x:1:99999999:pw:https", "x:1:80:pw:ftp"] {
            fs::write(&file, broken).unwrap();
            assert!(Local::from_lock(&file).is_none());
        }
        fs::remove_file(file).unwrap();
    }

    #[test]
    fn renamed_downloads_of_deceive_are_recognised() {
        assert!(matches("Deceive (1).exe", "Deceive*"));
        assert!(matches("deceive.EXE", "Deceive*"));
        assert!(!matches("Deceive.txt", "Deceive*"));
        assert!(matches("Riot Client.exe", "riot client.exe"));
        assert!(!matches("Riot Client.exe.bak", "Riot Client.exe"));
    }

    #[test]
    #[ignore = "needs a running Riot client"]
    fn running_riot_client_answers_over_tls() {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        let lock = local.join("Riot Games/Riot Client/Config/lockfile");
        let answer = Local::from_lock(&lock).unwrap().get("/help", &[]).unwrap();
        assert!(answer.get("functions").is_some());
    }
}
