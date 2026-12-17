//! Storage modules preserve the Go files' responsibilities. StorageCase is an
//! isolated characterization adapter, not the application entry point.
#![forbid(unsafe_code)]

#[path = "port/config.rs"]
pub mod config;
#[path = "port/history.rs"]
pub mod history;
#[path = "port/persist.rs"]
pub mod persist;

use config::{Config, Paths};
use history::{PlayHistory, SearchHistory, Track};
use persist::Error;
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Scenario {
    op: String,
    data: String,
    legacy: Option<String>,
    mode: String,
    #[serde(deserialize_with = "search_memory")]
    memory: Vec<String>,
    queries: Vec<String>,
    #[serde(deserialize_with = "play_memory")]
    tracks: Vec<Track>,
    track: Track,
    #[serde(rename = "XDGConfig")]
    xdg_config: String,
    #[serde(rename = "XDGData")]
    xdg_data: String,
    limit: u64,
}
fn search_memory<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(SearchHistory::deserialize(d)?.0)
}
fn play_memory<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Track>, D::Error> {
    Ok(PlayHistory::deserialize(d)?.0)
}

fn error_value(error: Option<&Error>) -> Value {
    match error {
        None => Value::Null,
        Some(Error::InvalidConfig(inner)) => {
            let mut value = error_value(Some(inner));
            if let Some(message) = value.get_mut("message") {
                *message = json!(format!(
                    "arquivo inválido: {}",
                    message.as_str().unwrap_or_default()
                ));
            }
            value
        }
        Some(Error::Io(_)) => json!({"kind":"io"}),
        Some(Error::Json(_)) => json!({"kind":"json"}),
        Some(Error::Format(message)) => json!({"kind":"format","message":message}),
        Some(Error::Validation(message)) => json!({"kind":"validation","message":message}),
    }
}
fn snapshot(path: &Path) -> Value {
    match fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Null,
        Err(_) => json!("unreadable"),
        Ok(bytes) if bytes.len() > 4096 => json!({"bytes":bytes.len()}),
        Ok(bytes) => persist::parse_json::<Value>(&bytes)
            .unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes))),
    }
}

pub fn storage_case(input: String) -> Result<String, String> {
    let scenario = serde_json::from_str::<Option<Scenario>>(&input)
        .map_err(|_| "cenário inválido".to_string())?
        .unwrap_or_default();
    if !matches!(
        scenario.op.as_str(),
        "config-load"
            | "config-save"
            | "search-load"
            | "search-save"
            | "play-load"
            | "play-save"
            | "normalize-play"
            | "normalize-search"
            | "read-json"
            | "write-json"
            | "paths"
    ) {
        return Err("operação inválida".into());
    }
    run_scenario(scenario).map_err(|e| e.to_string())
}
fn run_scenario(mut input: Scenario) -> Result<String, Error> {
    let directory = tempfile::Builder::new()
        .prefix("music-storage-check-")
        .tempdir()?;
    let root = directory.path();
    let root_string = root.to_string_lossy();
    let expand = |s: &str| s.replace("$ROOT", &root_string);
    let paths = Paths {
        config: root.join("config/config.json"),
        search_history: root.join("data/search_history.json"),
        play_history: root.join("data/play_history.json"),
        legacy_search: root.join("legacy/history.json"),
        legacy_play: root.join("legacy/play_history.json"),
        read_legacy: input.xdg_data.trim().is_empty(),
    };
    fs::write(root.join("sample.mp3"), b"audio fixture")?;
    fs::create_dir(root.join("album"))?;
    for track in &mut input.tracks {
        track.url = expand(&track.url);
    }
    input.track.url = expand(&input.track.url);
    let path = if input.op.starts_with("config") {
        paths.config.clone()
    } else if input.op.contains("play") {
        paths.play_history.clone()
    } else if matches!(input.op.as_str(), "read-json" | "write-json") {
        root.join("raw/value.json")
    } else {
        paths.search_history.clone()
    };
    if input.op != "paths" {
        let parent = path
            .parent()
            .ok_or_else(|| Error::Validation("caminho inválido".into()))?;
        persist::private_directories(parent)?;
        match input.mode.as_str() {
            "blocked" => {
                fs::remove_dir_all(parent)?;
                fs::write(parent, b"block")?;
                fs::set_permissions(parent, fs::Permissions::from_mode(0o600))?;
            }
            "directory" => {
                fs::create_dir(&path)?;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
            }
            "oversized" => {
                let size = if input.op.contains("play") {
                    4 << 20
                } else {
                    1 << 20
                };
                fs::write(&path, vec![0; size + 1])?;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
            }
            "missing" => {}
            _ => {
                fs::write(&path, expand(&input.data))?;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
            }
        }
    }
    if let Some(data) = &input.legacy {
        let legacy = if input.op.contains("play") {
            &paths.legacy_play
        } else {
            &paths.legacy_search
        };
        persist::private_directories(legacy.parent().unwrap_or(root))?;
        fs::write(legacy, expand(data))?;
    }
    let mut out = serde_json::Map::new();
    let mut error = None;
    match input.op.as_str() {
        "paths" => {
            let paths = Paths::from_roots(
                &root.join("home"),
                Some(&expand(&input.xdg_config)),
                Some(&expand(&input.xdg_data)),
            );
            out.insert("config".into(), json!(paths.config));
            out.insert("search".into(), json!(paths.search_history));
            out.insert("play".into(), json!(paths.play_history));
            out.insert("legacy".into(), json!(paths.legacy_search));
            out.insert("read_legacy".into(), json!(paths.read_legacy));
        }
        "config-load" => {
            let value = match config::load_config(&paths) {
                Ok(v) => v,
                Err(e) => {
                    error = Some(e);
                    Config::default()
                }
            };
            out.insert("value".into(), serde_json::to_value(value)?);
        }
        "config-save" => match persist::parse_json::<Config>(expand(&input.data).as_bytes()) {
            Ok(value) => {
                error = config::save_config(&paths, &value).err();
                out.insert("value".into(), serde_json::to_value(value)?);
            }
            Err(e) => error = Some(e),
        },
        "search-load" => {
            let value = match history::load_history(&paths) {
                Ok(v) => v,
                Err(e) => {
                    error = Some(e);
                    Vec::new()
                }
            };
            out.insert("value".into(), json!(value));
        }
        "search-save" => {
            let mut value = input.memory;
            for query in input.queries {
                (value, error) = history::save_history(&paths, &value, &query);
                if error.is_some() {
                    break;
                }
            }
            out.insert("value".into(), json!(value));
        }
        "play-load" => {
            let value = match history::load_play_history(&paths) {
                Ok(v) => v,
                Err(e) => {
                    error = Some(e);
                    Vec::new()
                }
            };
            out.insert("value".into(), json!(value));
        }
        "play-save" => {
            let (value, e) = history::save_play_history(&paths, &input.tracks, input.track);
            error = e;
            out.insert("value".into(), json!(value));
        }
        "normalize-search" => {
            out.insert(
                "value".into(),
                json!(history::normalize_search_history(input.memory)?),
            );
        }
        "normalize-play" => {
            out.insert(
                "value".into(),
                json!(history::normalize_play_history(input.tracks)?),
            );
        }
        "read-json" => {
            let value = match persist::read_json_file::<Value>(&path, input.limit) {
                Ok(v) => v,
                Err(e) => {
                    error = Some(e);
                    Value::Null
                }
            };
            out.insert("value".into(), value);
        }
        "write-json" => match persist::parse_json::<Value>(expand(&input.data).as_bytes()) {
            Ok(value) => error = persist::write_json_atomic(&path, &value, 0o600).err(),
            Err(e) => error = Some(e),
        },
        _ => {}
    }
    out.insert("error".into(), error_value(error.as_ref()));
    if input.op != "paths" {
        out.insert("disk".into(), snapshot(&path));
        if let Ok(info) = fs::metadata(&path) {
            out.insert("mode".into(), json!(info.permissions().mode() & 0o777));
        }
        let mut lock = path.as_os_str().to_os_string();
        lock.push(".lock");
        if let Ok(info) = fs::metadata(lock) {
            out.insert("lock_mode".into(), json!(info.permissions().mode() & 0o777));
        }
    }
    let result = serde_json::to_string(&out)?
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    Ok(result.replace(root_string.as_ref(), "$ROOT"))
}
