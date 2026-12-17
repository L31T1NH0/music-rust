//! Search, local library and download backend. SearchCase is a private-fixture
//! characterization adapter; application callers use the modules directly.
#![forbid(unsafe_code)]
#[path = "port/local.rs"]
pub mod local;
#[path = "port/process.rs"]
pub mod process;
#[path = "port/search.rs"]
pub mod search;
#[path = "port/util.rs"]
pub mod util;

use music_storage::port::history::Track;
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Spawn(std::io::ErrorKind, String),
    DownloadDir(std::io::Error),
    Execute(String),
    Message(String),
    Canceled,
    Deadline,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => e.fmt(f),
            Self::Spawn(_, e) | Self::Execute(e) => {
                write!(f, "não foi possível executar yt-dlp: {e}")
            }
            Self::DownloadDir(e) => write!(f, "criar pasta de download: {e}"),
            Self::Message(m) => f.write_str(m),
            Self::Canceled => f.write_str("context canceled"),
            Self::Deadline => f.write_str("context deadline exceeded"),
        }
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
fn error_value(error: Option<&Error>) -> Value {
    match error {
        None => Value::Null,
        Some(Error::Canceled) => json!({"kind":"canceled"}),
        Some(Error::Deadline) => json!({"kind":"deadline"}),
        Some(Error::Io(_) | Error::DownloadDir(_)) => json!({"kind":"io"}),
        Some(Error::Spawn(_, _) | Error::Execute(_)) => json!({"kind":"execute"}),
        Some(Error::Message(message)) => json!({"kind":"message","message":message}),
    }
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Scenario {
    op: String,
    query: String,
    current: String,
    path: String,
    format: String,
    hex: String,
    stdout_hex: String,
    stderr_hex: String,
    mode: String,
    user_dirs: String,
    source: i64,
    limit: i64,
    exit: i32,
    page: usize,
    height: i64,
    total: usize,
    chunks: Vec<String>,
    cancel: bool,
}
fn unhex(text: &str) -> Result<Vec<u8>, String> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("hex inválido".into());
    }
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|s| u8::from_str_radix(s, 16).ok())
                .ok_or_else(|| "hex inválido".into())
        })
        .collect()
}
fn shell_quote(path: &std::path::Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}
fn encoded(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("\\0{b:03o}")).collect()
}
fn io_string(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub fn search_case(input: String) -> Result<String, String> {
    let input = serde_json::from_str::<Option<Scenario>>(&input)
        .map_err(|_| "cenário inválido".to_string())?
        .unwrap_or_default();
    if input.limit < 0 {
        return Err("limite inválido".into());
    }
    if !matches!(
        input.op.as_str(),
        "search"
            | "download"
            | "listing"
            | "local-search"
            | "normalize-dir"
            | "default-dir"
            | "helpers"
            | "bytes"
            | "output"
    ) {
        return Err("operação inválida".into());
    }
    scenario(input)
}
fn scenario(input: Scenario) -> Result<String, String> {
    let directory = tempfile::Builder::new()
        .prefix("music-search-check-")
        .tempdir()
        .map_err(io_string)?;
    let root = directory.path();
    let home = root.join("home");
    let library = root.join("library");
    let expand = |s: &str| s.replace("$ROOT", &root.to_string_lossy());
    for name in [
        "home",
        "config",
        "bin",
        "library",
        "library/Album",
        "library/album",
        "library/Zed",
        "library/zED",
        "library/.private",
    ] {
        fs::create_dir_all(root.join(name)).map_err(io_string)?;
    }
    for name in [
        "A.mp3",
        "b.FLAC",
        ".hidden.mp3",
        ".mp3",
        "Notes.txt",
        "album/Song.ogg",
        ".private/secret.mp3",
    ] {
        fs::write(library.join(name), []).map_err(io_string)?;
    }
    for (link, target) in [
        ("alias.mp3", "A.mp3"),
        ("linked.mp3", "album"),
        ("broken.mp3", "missing"),
    ] {
        symlink(library.join(target), library.join(link)).map_err(io_string)?;
    }
    if input.mode == "invalid-names" {
        use std::os::unix::ffi::OsStringExt;
        fs::write(
            library.join(std::ffi::OsString::from_vec(b"caf\xe9.mp3".to_vec())),
            [],
        )
        .map_err(io_string)?;
        fs::create_dir(library.join(std::ffi::OsString::from_vec(b"dir\xff".to_vec())))
            .map_err(io_string)?;
    }
    if !input.user_dirs.is_empty() {
        fs::write(root.join("config/user-dirs.dirs"), &input.user_dirs).map_err(io_string)?;
    }
    if input.mode == "music-home" {
        fs::create_dir(home.join("Music")).map_err(io_string)?;
    }
    if input.mode == "musicas-home" {
        fs::create_dir(home.join("Músicas")).map_err(io_string)?;
    }
    let cancel = process::Cancellation::default();
    if input.cancel {
        cancel.cancel();
    }
    let mut out = serde_json::Map::new();
    let mut error = None;
    match input.op.as_str() {
        "bytes" => {
            let bytes = unhex(&input.hex)?;
            out.insert("safe".into(), json!(util::safe_bytes(&bytes)));
            out.insert("line".into(), json!(util::line_bytes(&bytes)));
        }
        "output" => {
            let (tx, rx) = std::sync::mpsc::sync_channel(128);
            let mut output = search::DownloadOutput::new(Some(tx));
            for chunk in input.chunks {
                output.write(&unhex(&chunk)?);
            }
            let (path, e) = output.finish(&expand(&input.path));
            error = e;
            out.insert("path".into(), json!(path));
            out.insert("progress".into(), json!(rx.into_iter().collect::<Vec<_>>()));
        }
        "helpers" => {
            let path = local::parse_music_dir_input(&input.query, input.source);
            let (n, choice) = local::parse_local_folder_choice(&input.query);
            out.insert(
                "directory".into(),
                json!(path.as_deref().unwrap_or_default()),
            );
            out.insert("directory_command".into(), json!(path.is_some()));
            out.insert("folder".into(), json!(n));
            out.insert("folder_choice".into(), json!(choice));
            out.insert(
                "audio".into(),
                json!(local::is_audio_file(std::path::Path::new(&input.path))),
            );
            out.insert(
                "next_source".into(),
                json!(local::next_source(input.source)),
            );
            let (first, last) = local::local_range(input.total, input.page, input.height);
            out.insert("range".into(), json!([first, last]));
        }
        "normalize-dir" => {
            let path = match local::normalize_dir(&expand(&input.path), &home) {
                Ok(p) => p,
                Err(e) => {
                    error = Some(e);
                    PathBuf::new()
                }
            };
            out.insert("path".into(), json!(path));
        }
        "default-dir" => {
            out.insert(
                "path".into(),
                json!(local::default_music_dir(&home, &root.join("config"))),
            );
        }
        "listing" => {
            let current = if input.current.is_empty() {
                library.clone()
            } else {
                PathBuf::from(expand(&input.current))
            };
            let (folders, tracks) = match local::load_local_listing(&library, &current) {
                Ok(v) => v,
                Err(e) => {
                    error = Some(e);
                    (Vec::new(), Vec::new())
                }
            };
            out.insert(
                "folders".into(),
                serde_json::to_value(folders).map_err(io_string)?,
            );
            out.insert("tracks".into(), json!(tracks));
            out.insert(
                "display".into(),
                json!(local::format_local_path(&library, &current)),
            );
        }
        "local-search" => {
            let current = if input.current.is_empty() {
                library.clone()
            } else {
                PathBuf::from(expand(&input.current))
            };
            let (tracks, e) =
                local::search_local(&input.query, &current, input.limit as usize, &cancel);
            error = e;
            out.insert("tracks".into(), json!(tracks));
        }
        "search" | "download" => {
            let stdout = unhex(&input.stdout_hex)?;
            let stderr = unhex(&input.stderr_hex)?;
            let program = root.join("bin/yt-dlp");
            if input.mode != "missing" {
                let script = format!(
                    "#!/bin/sh\nprintf '%s\\000' \"$@\" > {}\nprintf '%b' '{}'\nprintf '%b' '{}' >&2\nexit {}\n",
                    shell_quote(&root.join("args")),
                    encoded(&stdout),
                    encoded(&stderr),
                    input.exit
                );
                fs::write(&program, script).map_err(io_string)?;
                fs::set_permissions(
                    &program,
                    fs::Permissions::from_mode(if input.mode == "permission" {
                        0o644
                    } else {
                        0o755
                    }),
                )
                .map_err(io_string)?;
            }
            let backend = search::Backend { program };
            if input.op == "search" {
                let (tracks, e) =
                    backend.search(&input.query, input.limit as usize, input.source, &cancel);
                error = e;
                out.insert("tracks".into(), json!(tracks));
            } else {
                let destination = root.join("downloads");
                if input.mode == "blocked" {
                    fs::write(&destination, b"block").map_err(io_string)?;
                }
                let track = Track {
                    title: "Song".into(),
                    url: input.query,
                    source: input.source,
                    ..Track::default()
                };
                let (tx, rx) = std::sync::mpsc::sync_channel(128);
                let result =
                    backend.download(&track, &destination, &input.format, &cancel, Some(tx));
                out.insert("path".into(), json!(result.path));
                out.insert(
                    "canceled".into(),
                    json!(matches!(result.error, Some(Error::Canceled))),
                );
                error = result.error;
                out.insert("progress".into(), json!(rx.into_iter().collect::<Vec<_>>()));
            }
            let args = fs::read(root.join("args")).unwrap_or_default();
            let args: Vec<_> = args
                .split(|&b| b == 0)
                .filter(|a| !a.is_empty())
                .map(|a| util::valid_utf8(a, "�", false))
                .collect();
            out.insert("args".into(), json!(args));
        }
        _ => {}
    }
    out.insert("error".into(), error_value(error.as_ref()));
    let text = serde_json::to_string(&out)
        .map_err(io_string)?
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    Ok(text.replace(root.to_string_lossy().as_ref(), "$ROOT"))
}
