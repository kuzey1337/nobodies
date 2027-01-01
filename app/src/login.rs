use crate::{client, vault::Login};
use std::{
    collections::HashSet,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::{Interface, BOOL, BSTR},
    Win32::{
        Foundation::{HWND, LPARAM},
        System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED},
        UI::{
            Accessibility::*,
            WindowsAndMessaging::{
                EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
                SetForegroundWindow, ShowWindow, SW_RESTORE,
            },
        },
    },
};

const TESTING: bool = cfg!(feature = "offscreen");
const PROCESSES: &[&str] = if TESTING {
    &["FakeLogin.exe"]
} else {
    &["Riot Client.exe", "RiotClientUx.exe"]
};
const TITLE: &str = if TESTING { "Fake Riot" } else { "Riot Client" };
const FORM_LIMIT: Duration = Duration::from_secs(100);
const HAND_AFTER: Duration = Duration::from_secs(if TESTING { 6 } else { 20 });
const REJECTED_AFTER: Duration = Duration::from_secs(12);
const REJECTED: &str = "Riot did not accept this username or password";
const TOTAL_LIMIT: Duration = Duration::from_secs(360);
const BY_HAND_LIMIT: Duration = Duration::from_secs(900);
const WINDOW_GONE: Duration = Duration::from_secs(if TESTING { 4 } else { 12 });
const TICK: Duration = Duration::from_millis(300);

pub enum Outcome<T> {
    Done(T),
    Refused(String),
    Stopped,
    NoForm,
    Late,
}

struct Node {
    element: IUIAutomationElement,
    kind: UIA_CONTROLTYPE_ID,
    id: String,
    name: String,
    secret: bool,
    enabled: bool,
}

struct Screen(Vec<Node>);

struct Form<'a> {
    username: &'a Node,
    password: &'a Node,
    remember: Option<&'a Node>,
    submit: Option<&'a Node>,
}

impl Screen {
    fn form(&self) -> Option<Form<'_>> {
        let nodes = &self.0;
        let is_edit = |n: &&Node| n.kind == UIA_EditControlTypeId;
        let at = nodes.iter().position(|n| n.kind == UIA_EditControlTypeId && n.secret)?;
        let username = nodes[..at]
            .iter()
            .filter(is_edit)
            .find(|n| n.id == "username")
            .or_else(|| nodes[..at].iter().rev().find(is_edit))?;
        let after = &nodes[at + 1..];
        let box_at = after
            .iter()
            .position(|n| n.kind == UIA_CheckBoxControlTypeId && n.id == "remember-me")
            .or_else(|| after.iter().position(|n| n.kind == UIA_CheckBoxControlTypeId));
        let submit = after[box_at.map_or(0, |i| i + 1)..]
            .iter()
            .find(|n| n.kind == UIA_ButtonControlTypeId);
        Some(Form {
            username,
            password: &nodes[at],
            remember: box_at.map(|i| &after[i]),
            submit,
        })
    }

    fn asks_for_code(&self) -> bool {
        let edits = self.0.iter().filter(|n| n.kind == UIA_EditControlTypeId);
        self.0.iter().any(|n| n.id == "trust-device") || edits.count() >= 4
    }

    fn texts(&self) -> HashSet<String> {
        self.0
            .iter()
            .filter(|n| [UIA_TextControlTypeId, UIA_ToolTipControlTypeId].contains(&n.kind))
            .filter(|n| n.name.trim().len() > 3)
            .map(|n| n.name.trim().to_string())
            .collect()
    }

    fn has_new_tooltip(&self, before: &HashSet<String>) -> bool {
        self.0
            .iter()
            .any(|n| n.kind == UIA_ToolTipControlTypeId && !before.contains(n.name.trim()))
    }

    fn buttons(&self) -> HashSet<(String, String)> {
        self.0
            .iter()
            .filter(|n| n.kind == UIA_ButtonControlTypeId)
            .map(|n| (n.id.clone(), n.name.clone()))
            .collect()
    }
}

struct Reader {
    ui: IUIAutomation,
    cache: IUIAutomationCacheRequest,
}

impl Reader {
    fn new() -> windows::core::Result<Self> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let ui: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let cache = ui.CreateCacheRequest()?;
            for property in [
                UIA_ControlTypePropertyId,
                UIA_AutomationIdPropertyId,
                UIA_NamePropertyId,
                UIA_IsPasswordPropertyId,
                UIA_IsEnabledPropertyId,
            ] {
                cache.AddProperty(property)?;
            }
            Ok(Self { ui, cache })
        }
    }

    fn look(&self) -> Option<Screen> {
        let window = window()?;
        let read = || -> windows::core::Result<Vec<Node>> {
            unsafe {
                let all = self.ui.ElementFromHandle(window)?.FindAllBuildCache(
                    TreeScope_Descendants,
                    &self.ui.CreateTrueCondition()?,
                    &self.cache,
                )?;
                let mut nodes = Vec::new();
                for i in 0..all.Length()? {
                    let element = all.GetElement(i)?;
                    nodes.push(Node {
                        kind: element.CachedControlType()?,
                        id: element.CachedAutomationId().unwrap_or_default().to_string(),
                        name: element.CachedName().unwrap_or_default().to_string(),
                        secret: element.CachedIsPassword().unwrap_or_default().as_bool(),
                        enabled: element.CachedIsEnabled().unwrap_or_default().as_bool(),
                        element,
                    });
                }
                Ok(nodes)
            }
        };
        Some(Screen(read().unwrap_or_default()))
    }
}

fn pattern<T: Interface>(node: &Node, id: UIA_PATTERN_ID) -> windows::core::Result<T> {
    unsafe { node.element.GetCurrentPattern(id)?.cast() }
}

fn write(node: &Node, text: &str) -> windows::core::Result<()> {
    let value: IUIAutomationValuePattern = pattern(node, UIA_ValuePatternId)?;
    unsafe { value.SetValue(&BSTR::from(text)) }
}

fn write_login(form: &Form, login: &Login) -> windows::core::Result<()> {
    write(form.username, &login.username)?;
    write(form.password, &login.password)
}

fn press(node: &Node) -> windows::core::Result<()> {
    let button: IUIAutomationInvokePattern = pattern(node, UIA_InvokePatternId)?;
    unsafe { button.Invoke() }
}

fn ticked(node: &Node) -> Option<bool> {
    let toggle: IUIAutomationTogglePattern = pattern(node, UIA_TogglePatternId).ok()?;
    Some(unsafe { toggle.CurrentToggleState() }.ok()? == ToggleState_On)
}

fn tick(node: &Node) -> windows::core::Result<()> {
    let toggle: IUIAutomationTogglePattern = pattern(node, UIA_TogglePatternId)?;
    unsafe { toggle.Toggle() }
}

fn window() -> Option<HWND> {
    struct Search {
        owners: Vec<u32>,
        found: Option<HWND>,
    }
    unsafe extern "system" fn visit(window: HWND, search: LPARAM) -> BOOL {
        let search = &mut *(search.0 as *mut Search);
        let mut owner = 0;
        GetWindowThreadProcessId(window, Some(&mut owner));
        if search.owners.contains(&owner) && IsWindowVisible(window).as_bool() {
            let mut text = [0u16; 64];
            let length = GetWindowTextW(window, &mut text) as usize;
            if String::from_utf16_lossy(&text[..length]) == TITLE {
                search.found = Some(window);
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut search = Search {
        owners: client::running(PROCESSES),
        found: None,
    };
    if search.owners.is_empty() {
        return None;
    }
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&mut search as *mut Search as isize));
    }
    search.found
}

fn bring_forward() {
    if TESTING {
        return;
    }
    if let Some(window) = window() {
        unsafe {
            let _ = ShowWindow(window, SW_RESTORE);
            let _ = SetForegroundWindow(window);
        }
    }
}

pub struct Watcher(Option<Reader>);

impl Watcher {
    pub fn new() -> Self {
        Self(Reader::new().ok())
    }

    pub fn asks_to_sign_in(&self) -> bool {
        self.0
            .as_ref()
            .and_then(Reader::look)
            .is_some_and(|screen| screen.form().is_some())
    }
}

fn fill(reader: &Reader, login: &Login) -> Option<HashSet<String>> {
    for _ in 0..6 {
        let screen = reader.look()?;
        let Some(form) = screen.form() else {
            thread::sleep(TICK);
            continue;
        };
        if stay_signed_in(reader, &screen, &form) {
            continue;
        }
        if write_login(&form, login).is_err() {
            thread::sleep(TICK);
            continue;
        }
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(150));
            let screen = reader.look()?;
            let Some(form) = screen.form() else { break };
            if let Some(submit) = form.submit.filter(|node| node.enabled) {
                let texts = screen.texts();
                if write_login(&form, login).and_then(|_| press(submit)).is_ok() {
                    return Some(texts);
                }
            }
        }
    }
    None
}

fn stay_signed_in(reader: &Reader, screen: &Screen, form: &Form) -> bool {
    let Some(remember) = form.remember.filter(|node| ticked(node) == Some(false)) else {
        return false;
    };
    let before = screen.buttons();
    let _ = tick(remember);
    thread::sleep(Duration::from_millis(500));
    dismiss_note(reader, &before);
    true
}

fn dismiss_note(reader: &Reader, before: &HashSet<(String, String)>) {
    let Some(screen) = reader.look() else { return };
    let fresh = screen
        .0
        .iter()
        .filter(|n| n.kind == UIA_ButtonControlTypeId && n.enabled)
        .filter(|n| !before.contains(&(n.id.clone(), n.name.clone())))
        .last();
    if let Some(button) = fresh {
        let _ = press(button);
        thread::sleep(Duration::from_millis(400));
    }
}

pub fn by_hand<T>(
    stop: &AtomicBool,
    mut signed_in: impl FnMut() -> Option<T>,
    mut say: impl FnMut(&'static str, bool),
) -> Outcome<T> {
    let Ok(reader) = Reader::new() else {
        return Outcome::NoForm;
    };
    let start = Instant::now();
    let mut ticks = 0;
    let mut handed = false;
    let mut gone: Option<Instant> = None;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Outcome::Stopped;
        }
        if let Some(who) = signed_in() {
            return Outcome::Done(who);
        }
        if start.elapsed() > BY_HAND_LIMIT {
            return Outcome::Late;
        }
        if handed {
            gone = window().is_none().then(|| gone.unwrap_or_else(Instant::now));
            if gone.is_some_and(|since| since.elapsed() > WINDOW_GONE) {
                return Outcome::Late;
            }
        } else if let Some(screen) = reader.look() {
            if let Some(form) = screen.form() {
                ticks += 1;
                if ticks > 4 || !stay_signed_in(&reader, &screen, &form) {
                    handed = true;
                    say("Use the Riot window to sign in", true);
                    bring_forward();
                }
            }
        }
        if !handed && start.elapsed() > FORM_LIMIT {
            return Outcome::NoForm;
        }
        thread::sleep(TICK);
    }
}

pub fn run<T>(
    login: &Login,
    stop: &AtomicBool,
    mut signed_in: impl FnMut() -> Option<T>,
    mut say: impl FnMut(&'static str, bool),
) -> Outcome<T> {
    let Ok(reader) = Reader::new() else {
        return Outcome::NoForm;
    };
    let start = Instant::now();
    let texts = loop {
        if stop.load(Ordering::Relaxed) {
            return Outcome::Stopped;
        }
        if let Some(who) = signed_in() {
            return Outcome::Done(who);
        }
        if start.elapsed() > FORM_LIMIT {
            return Outcome::NoForm;
        }
        if reader.look().is_some_and(|screen| screen.form().is_some()) {
            say("Signing in", false);
            if let Some(texts) = fill(&reader, login) {
                break texts;
            }
        }
        thread::sleep(TICK);
    };

    let sent = Instant::now();
    let mut complaint: Option<(String, u8)> = None;
    let mut asked = false;
    let mut closed: Option<Instant> = None;
    loop {
        thread::sleep(TICK);
        if stop.load(Ordering::Relaxed) {
            return Outcome::Stopped;
        }
        if let Some(who) = signed_in() {
            return Outcome::Done(who);
        }
        if sent.elapsed() > TOTAL_LIMIT {
            return Outcome::Late;
        }
        let Some(screen) = reader.look() else {
            if client::running(PROCESSES).is_empty() && sent.elapsed() > HAND_AFTER {
                return Outcome::Late;
            }
            continue;
        };
        let form = screen.form();
        closed = form
            .as_ref()
            .and_then(|form| form.submit)
            .filter(|submit| !submit.enabled)
            .map(|_| closed.unwrap_or_else(Instant::now));
        if closed.is_some_and(|since| since.elapsed() > REJECTED_AFTER) {
            return Outcome::Refused(REJECTED.into());
        }
        if form.is_some() {
            let mut fresh: Vec<_> = screen
                .texts()
                .into_iter()
                .filter(|text| !texts.contains(text) && *text != login.username)
                .collect();
            fresh.sort();
            let text = fresh.join(" ");
            complaint = match complaint {
                _ if text.is_empty() => None,
                Some((old, seen)) if old == text => Some((old, seen + 1)),
                _ => Some((text, 1)),
            };
            if let Some((text, 4..)) = &complaint {
                let hidden = screen.has_new_tooltip(&texts) && text.split_whitespace().count() < 4;
                return Outcome::Refused(if hidden { REJECTED.into() } else { text.clone() });
            }
        } else if !asked && screen.asks_for_code() {
            asked = true;
            say("Enter the code in the Riot window", true);
            bring_forward();
        }
        if !asked && sent.elapsed() > HAND_AFTER {
            asked = true;
            say("Finish the sign in in the Riot window", true);
            bring_forward();
        }
    }
}
