use crate::{show, update, words::Words, App, TESTING};
use std::{fs, path::Path, sync::Mutex};
use tauri::{AppHandle, Manager};
use windows::{
    core::{IInspectable, Interface, Result, HSTRING},
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ},
    UI::Notifications::{ToastActivatedEventArgs, ToastNotification, ToastNotificationManager},
};

const ID: &str = if TESTING {
    "kuzey1337.Accounts.Test"
} else {
    "kuzey1337.Accounts"
};
const ICON: &[u8] = include_bytes!("../icons/icon.png");

static LAST: Mutex<Option<ToastNotification>> = Mutex::new(None);

fn register(dir: &Path) -> Result<()> {
    let icon = dir.join("icon.png");
    if !icon.exists() {
        let _ = fs::write(&icon, ICON);
    }
    let key = HSTRING::from(format!("Software\\Classes\\AppUserModelId\\{ID}"));
    for (name, value) in [
        ("DisplayName", HSTRING::from("Accounts")),
        ("IconUri", HSTRING::from(icon.as_path())),
    ] {
        let bytes = (value.len() + 1) * 2;
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &key,
                &HSTRING::from(name),
                REG_SZ.0,
                Some(value.as_ptr().cast()),
                bytes as u32,
            )
            .ok()?;
        }
    }
    Ok(())
}

pub fn new_version(app: &AppHandle, version: &str) -> Result<()> {
    register(&app.state::<App>().dir)?;
    let words = Words::of(app);
    let (title, button) = (words.fill("Version {0} is out", &[version]), words.say("Update"));
    let page = XmlDocument::new()?;
    page.LoadXml(&HSTRING::from(format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{title}</text></binding></visual><actions><action content="{button}" arguments="update"/></actions></toast>"#
    )))?;
    let toast = ToastNotification::CreateToastNotification(&page)?;
    toast.SetTag(&HSTRING::from("update"))?;
    toast.SetExpiresOnReboot(true)?;
    toast.SetSuppressPopup(TESTING)?;
    let app = app.clone();
    toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
        move |_, args| {
            let pressed = args.ok()?.cast::<ToastActivatedEventArgs>()?.Arguments()?;
            if pressed == "update" {
                update::install_from_outside(&app);
            } else {
                show(&app);
            }
            Ok(())
        },
    ))?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(ID))?.Show(&toast)?;
    *LAST.lock().unwrap() = Some(toast);
    Ok(())
}

pub fn clear() {
    LAST.lock().unwrap().take();
    if let Ok(history) = ToastNotificationManager::History() {
        let _ = history.ClearWithId(&HSTRING::from(ID));
    }
}
