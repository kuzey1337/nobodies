use base64::{engine::general_purpose::URL_SAFE_NO_PAD, engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_yaml_ng::Value as Yaml;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

pub const PRIVATE: &str = "Data/RiotGamesPrivateSettings.yaml";
const LOGIN_FILES: [&str; 2] = [PRIVATE, "Data/RiotClientPrivateSettings.yaml"];
const LOGIN_FOLDERS: [&str; 2] = ["Data/Cookies", "Data/Sessions"];
const SHARED_FILE: &str = "Config/RiotClientSettings.yaml";
const LARGEST: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Identity {
    pub puuid: String,
    pub name: String,
    pub tag: String,
    pub region: Option<String>,
    pub until: Option<u64>,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Snapshot(BTreeMap<String, String>);

impl Snapshot {
    pub fn take(root: &Path) -> io::Result<Self> {
        let mut files = BTreeMap::new();
        for name in LOGIN_FILES.iter().chain([&SHARED_FILE]) {
            let path = root.join(name);
            if path.is_file() {
                files.insert(name.to_string(), STANDARD.encode(fs::read(path)?));
            }
        }
        for name in LOGIN_FOLDERS {
            collect(root, Path::new(name), &mut files);
        }
        Ok(Self(files))
    }

    pub fn put_back(&self, root: &Path) -> io::Result<()> {
        remove_login(root);
        for (name, body) in &self.0 {
            if name.contains("..") || Path::new(name).is_absolute() {
                continue;
            }
            let bytes = STANDARD
                .decode(body)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let path = root.join(name);
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir)?;
            }
            fs::write(path, bytes)?;
        }
        Ok(())
    }
}

fn collect(root: &Path, folder: &Path, files: &mut BTreeMap<String, String>) {
    let Ok(entries) = fs::read_dir(root.join(folder)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = folder.join(entry.file_name());
        match entry.metadata() {
            Ok(meta) if meta.is_dir() => collect(root, &name, files),
            Ok(meta) if meta.len() <= LARGEST => {
                if let Ok(bytes) = fs::read(entry.path()) {
                    files.insert(
                        name.to_string_lossy().replace('\\', "/"),
                        STANDARD.encode(bytes),
                    );
                }
            }
            _ => {}
        }
    }
}

fn remove_login(root: &Path) {
    for name in LOGIN_FILES {
        let _ = fs::remove_file(root.join(name));
    }
    for name in LOGIN_FOLDERS {
        let _ = fs::remove_dir_all(root.join(name));
    }
}

pub fn forget(root: &Path) -> io::Result<()> {
    let device = read_yaml(&root.join(PRIVATE))
        .and_then(|y| y.get("rso-authenticator")?.get("tdid").cloned());
    remove_login(root);
    if let Some(device) = device {
        let kept = BTreeMap::from([("rso-authenticator", BTreeMap::from([("tdid", device)]))]);
        if let Ok(text) = serde_yaml_ng::to_string(&kept) {
            fs::write(root.join(PRIVATE), text)?;
        }
    }
    Ok(())
}

fn read_yaml(path: &Path) -> Option<Yaml> {
    serde_yaml_ng::from_slice(&fs::read(path).ok()?).ok()
}

pub fn identity(root: &Path) -> Option<Identity> {
    LOGIN_FILES
        .iter()
        .find_map(|name| identity_in(&read_yaml(&root.join(name))?))
}

fn identity_in(yaml: &Yaml) -> Option<Identity> {
    let login = yaml.get("psl")?.get("authorization")?.get("riot-client")?;
    let token = match login {
        Yaml::String(text) => serde_json::from_str::<Value>(text)
            .ok()?
            .get("id_token")?
            .as_str()?
            .to_string(),
        other => other.get("id_token")?.as_str()?.to_string(),
    };
    let claims = claims(&token)?;
    let account = claims.get("acct")?;
    let until = yaml
        .get("rso-authenticator")
        .and_then(|r| r.get("ssid")?.get("expiryTime")?.as_u64())
        .map(|seconds| seconds * 1000);
    Some(Identity {
        puuid: claims.get("sub")?.as_str()?.to_string(),
        name: account.get("game_name")?.as_str()?.to_string(),
        tag: account.get("tag_line")?.as_str()?.to_string(),
        region: region_in(&claims),
        until,
    })
}

fn claims(token: &str) -> Option<Value> {
    let body = token.split('.').nth(1)?.trim_end_matches('=');
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(body).ok()?).ok()
}

fn region_in(claims: &Value) -> Option<String> {
    let first = |key: &str| {
        let value = claims.get(key)?;
        let list = value.as_array().map_or(std::slice::from_ref(value), |v| v);
        list.iter()
            .find(|v| v.get("active").and_then(Value::as_bool).unwrap_or(true))
            .and_then(|v| v.get("cpid")?.as_str().and_then(region_slug))
    };
    first("lol_region").or_else(|| first("lol"))
}

pub fn region_slug(platform: &str) -> Option<String> {
    let slug = match platform.to_ascii_uppercase().as_str() {
        "EUW" | "EUW1" => "euw",
        "EUNE" | "EUN1" => "eune",
        "TR" | "TR1" => "tr",
        "NA" | "NA1" => "na",
        "KR" => "kr",
        "BR" | "BR1" => "br",
        "LAN" | "LA1" => "lan",
        "LAS" | "LA2" => "las",
        "OCE" | "OC1" => "oce",
        "JP" | "JP1" => "jp",
        "RU" | "RU1" => "ru",
        "SG" | "SG2" => "sg",
        "TW" | "TW2" => "tw",
        "VN" | "VN2" => "vn",
        "ME" | "ME1" => "me",
        _ => return None,
    };
    Some(slug.into())
}

pub fn configured_region(root: &Path) -> Option<String> {
    let yaml = read_yaml(&root.join(SHARED_FILE))?;
    region_slug(yaml.get("install")?.get("globals")?.get("region")?.as_str()?)
}

pub fn stamp(root: &Path) -> Vec<Option<(std::time::SystemTime, u64)>> {
    LOGIN_FILES
        .iter()
        .map(|name| {
            let meta = fs::metadata(root.join(name)).ok()?;
            Some((meta.modified().ok()?, meta.len()))
        })
        .collect()
}

pub fn file_for(dir: &Path, id: &str) -> PathBuf {
    dir.join("sessions").join(format!("{id}.bin"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("accounts-{name}-{}", crate::store::now()));
        fs::create_dir_all(dir.join("Data/Cookies/deep")).unwrap();
        fs::create_dir_all(dir.join("Config")).unwrap();
        dir
    }

    fn login(puuid: &str, name: &str) -> String {
        let claims = format!(
            r#"{{"sub":"{puuid}","acct":{{"game_name":"{name}","tag_line":"TR1"}},"lol":[{{"cpid":"TR1"}}]}}"#
        );
        let token = format!("aaa.{}.bbb", URL_SAFE_NO_PAD.encode(claims));
        format!(
            "psl:\n    authorization:\n        riot-client:\n            id_token: \"{token}\"\nrso-authenticator:\n    ssid:\n        expiryTime: 1830000000\n        value: \"s-{puuid}\"\n    tdid:\n        name: \"tdid\"\n        value: \"device\"\n"
        )
    }

    #[test]
    fn identity_comes_from_the_token() {
        let dir = root("identity");
        fs::write(dir.join(PRIVATE), login("p-1", "Zoë Ågren")).unwrap();
        let found = identity(&dir).unwrap();
        assert_eq!((found.puuid.as_str(), found.name.as_str()), ("p-1", "Zoë Ågren"));
        assert_eq!(found.region.as_deref(), Some("tr"));
        assert_eq!(found.until, Some(1_830_000_000_000));
    }

    #[test]
    fn signed_out_client_has_no_identity() {
        let dir = root("out");
        fs::write(
            dir.join(PRIVATE),
            "psl:\n    authorization:\n        riot-client: null\n",
        )
        .unwrap();
        assert_eq!(identity(&dir), None);
        fs::write(dir.join(PRIVATE), "{{{ broken").unwrap();
        assert_eq!(identity(&dir), None);
    }

    #[test]
    fn swapping_leaves_nothing_of_the_other_account() {
        let dir = root("swap");
        fs::write(dir.join(PRIVATE), login("p-1", "One")).unwrap();
        fs::write(dir.join("Data/Cookies/deep/one"), "1").unwrap();
        fs::write(dir.join(SHARED_FILE), "one").unwrap();
        let one = Snapshot::take(&dir).unwrap();

        forget(&dir).unwrap();
        assert_eq!(identity(&dir), None);
        let left = fs::read_to_string(dir.join(PRIVATE)).unwrap();
        assert!(left.contains("device") && !left.contains("s-p-1"));
        assert!(!dir.join("Data/Cookies").exists());

        fs::create_dir_all(dir.join("Data/Cookies")).unwrap();
        fs::write(dir.join(PRIVATE), login("p-2", "Two")).unwrap();
        fs::write(dir.join("Data/Cookies/two"), "2").unwrap();
        one.put_back(&dir).unwrap();
        assert_eq!(identity(&dir).unwrap().puuid, "p-1");
        assert!(!dir.join("Data/Cookies/two").exists());
        assert_eq!(fs::read_to_string(dir.join("Data/Cookies/deep/one")).unwrap(), "1");
    }
}
