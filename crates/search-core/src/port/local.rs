use super::{Error, process::Cancellation, util};
use music_storage::port::config::clean_path;
use music_storage::port::history::{SOURCE_LOCAL, Track};
use serde::Serialize;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
pub struct FolderItem {
    #[serde(rename = "Name", serialize_with = "util::serialize_name")]
    pub name: OsString,
    #[serde(rename = "Path", serialize_with = "util::serialize_path")]
    pub path: PathBuf,
}
fn sorted_entries(path: &Path) -> Result<Vec<fs::DirEntry>, Error> {
    let mut entries = fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    Ok(entries)
}
pub fn is_audio_file(path: &Path) -> bool {
    let name = path
        .as_os_str()
        .as_encoded_bytes()
        .rsplit(|&b| b == b'/')
        .next()
        .unwrap_or_default();
    let ext = name
        .iter()
        .rposition(|&b| b == b'.')
        .map(|i| &name[i..])
        .unwrap_or_default();
    matches!(
        ext.to_ascii_lowercase().as_slice(),
        b".mp3" | b".flac" | b".m4a" | b".aac" | b".ogg" | b".opus" | b".wav" | b".wma" | b".alac"
    )
}
fn relative_path(root: &Path, path: &Path) -> Option<PathBuf> {
    let root = clean_path(root.into());
    let path = clean_path(path.into());
    if root.is_absolute() != path.is_absolute() {
        return None;
    }
    let a: Vec<_> = root
        .components()
        .filter(|c| *c != std::path::Component::CurDir)
        .collect();
    let b: Vec<_> = path
        .components()
        .filter(|c| *c != std::path::Component::CurDir)
        .collect();
    let same = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    if a[same..].contains(&std::path::Component::ParentDir) {
        return None;
    }
    let mut relative = PathBuf::new();
    for _ in same..a.len() {
        relative.push("..");
    }
    for c in &b[same..] {
        relative.push(c.as_os_str());
    }
    if relative.as_os_str().is_empty() {
        relative.push(".");
    }
    Some(relative)
}
pub fn is_inside_dir(root: &Path, path: &Path) -> bool {
    relative_path(root, path).is_some_and(|p| p != Path::new("..") && !p.starts_with(".."))
}
pub fn format_local_path(root: &Path, current: &Path) -> PathBuf {
    let root = clean_path(root.into());
    let name = root.file_name().unwrap_or(root.as_os_str());
    match relative_path(&root, current) {
        Some(relative) if relative != Path::new(".") => {
            clean_path(PathBuf::from(name).join(relative))
        }
        _ => PathBuf::from(name),
    }
}
pub fn read_local_folders(root: &Path, current: &Path) -> Result<Vec<FolderItem>, Error> {
    let root = clean_path(root.into());
    let current = clean_path(current.into());
    if !is_inside_dir(&root, &current) {
        return Err(Error::Message("pasta fora da biblioteca".into()));
    }
    let entries = sorted_entries(&current)?;
    let mut folders = Vec::new();
    if current != root
        && let Some(parent) = current.parent()
        && is_inside_dir(&root, parent)
    {
        folders.push(FolderItem {
            name: "..".into(),
            path: clean_path(parent.into()),
        });
    }
    for entry in entries {
        if entry.file_type()?.is_dir() && !entry.file_name().as_encoded_bytes().starts_with(b".") {
            folders.push(FolderItem {
                name: entry.file_name(),
                path: entry.path(),
            });
        }
    }
    folders.sort_by_key(|f| {
        if f.name == ".." {
            (false, String::new())
        } else {
            (
                true,
                util::lower(&util::valid_utf8(f.name.as_encoded_bytes(), "�", false)),
            )
        }
    });
    Ok(folders)
}
fn track(path: &Path, channel: String, sanitize: bool) -> Result<Track, Error> {
    let filename = path.file_name().unwrap_or_default().as_encoded_bytes();
    let end = filename
        .iter()
        .rposition(|&b| b == b'.')
        .unwrap_or(filename.len());
    let title = util::line_bytes(&filename[..end]);
    let url = if sanitize {
        util::valid_utf8(path.as_os_str().as_encoded_bytes(), "", true)
            .trim()
            .into()
    } else {
        util::path_text(path)
    };
    Ok(Track {
        title,
        channel: if sanitize {
            util::line(&channel)?
        } else {
            channel
        },
        duration: "local".into(),
        url,
        source: SOURCE_LOCAL,
        local_path: if !sanitize && path.to_str().is_none() {
            Some(path.into())
        } else {
            None
        },
        ..Track::default()
    })
}
pub fn read_local_tracks(dir: &Path) -> Result<Vec<Track>, Error> {
    let mut paths = Vec::new();
    for entry in sorted_entries(dir)? {
        if !entry.file_type()?.is_dir() && is_audio_file(&entry.path()) {
            paths.push(clean_path(entry.path()));
        }
    }
    paths.sort_by_key(|p| util::lower(&util::path_text(p)));
    paths
        .into_iter()
        .map(|p| track(&p, "Local".into(), false))
        .collect()
}
pub fn load_local_listing(
    root: &Path,
    current: &Path,
) -> Result<(Vec<FolderItem>, Vec<Track>), Error> {
    let folders = read_local_folders(root, current)?;
    let tracks = read_local_tracks(current)?;
    Ok((folders, tracks))
}
pub fn search_local(
    query: &str,
    dir: &Path,
    limit: usize,
    cancel: &Cancellation,
) -> (Vec<Track>, Option<Error>) {
    let query = match util::line(query) {
        Ok(q) => util::lower(&q),
        Err(e) => return (Vec::new(), Some(e)),
    };
    let terms: Vec<_> = query.split_whitespace().collect();
    if terms.is_empty() {
        return (Vec::new(), Some(Error::Message("busca local vazia".into())));
    }
    let root = clean_path(dir.into());
    let mut paths = Vec::new();
    let mut error = None;
    let mut walker = walkdir::WalkDir::new(&root)
        .follow_links(false)
        .follow_root_links(false)
        .sort_by_file_name()
        .into_iter();
    while let Some(entry) = walker.next() {
        if let Err(e) = cancel.check() {
            return (Vec::new(), Some(e));
        }
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                if error.is_none() {
                    error = Some(Error::Io(std::io::Error::other(e.to_string())));
                }
                continue;
            }
        };
        let name = entry.file_name().as_encoded_bytes();
        if entry.path() != root && entry.file_type().is_dir() && name.starts_with(b".") {
            walker.skip_current_dir();
            continue;
        }
        if entry.file_type().is_dir() || name.starts_with(b".") || !is_audio_file(entry.path()) {
            continue;
        }
        let haystack = util::lower(&util::path_text(entry.path()));
        if !terms.iter().all(|term| haystack.contains(term)) {
            continue;
        }
        paths.push(entry.into_path());
        if limit > 0 && paths.len() == limit {
            break;
        }
    }
    let mut tracks = Vec::new();
    for path in paths {
        let parent = path.parent().unwrap_or(Path::new("."));
        let relative = relative_path(&root, parent)
            .filter(|p| p != Path::new("."))
            .map(|p| util::path_text(&p))
            .unwrap_or_else(|| "Local".into());
        match track(&path, relative, true) {
            Ok(t) => tracks.push(t),
            Err(e) => return (tracks, Some(e)),
        }
    }
    (tracks, error)
}
pub fn normalize_dir(input: &str, home: &Path) -> Result<PathBuf, Error> {
    let input = input.trim();
    if input.is_empty() {
        return Err(Error::Message("invalid argument".into()));
    }
    let path = if input == "~" {
        home.into()
    } else if let Some(rest) = input.strip_prefix("~/") {
        home.join(rest)
    } else if input.starts_with('~') {
        return Err(Error::Message("use ~ apenas como ~/caminho".into()));
    } else {
        PathBuf::from(input)
    };
    let path = clean_path(if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    });
    if !fs::metadata(&path).is_ok_and(|m| m.is_dir()) {
        return Err(Error::Message("invalid argument".into()));
    }
    Ok(clean_path(fs::canonicalize(path)?))
}
pub fn default_music_dir(home: &Path, config: &Path) -> PathBuf {
    if let Ok(data) = fs::read(config.join("user-dirs.dirs"))
        && data.len() <= 64 << 10
    {
        let text = util::valid_utf8(&data, "�", false);
        for line in text.split('\n') {
            if let Some(value) = line.trim().strip_prefix("XDG_MUSIC_DIR=") {
                let value = value
                    .trim_matches(['\'', '"'])
                    .replace("${HOME}", &util::path_text(home))
                    .replace("$HOME", &util::path_text(home));
                if let Ok(path) = normalize_dir(&value, home) {
                    return path;
                }
            }
        }
    }
    for name in ["Músicas", "Music"] {
        let path = home.join(name);
        if fs::metadata(&path).is_ok_and(|m| m.is_dir()) {
            return clean_path(path);
        }
    }
    clean_path(home.join("Music"))
}
pub fn parse_music_dir_input(input: &str, source: i64) -> Option<String> {
    let lower = util::lower(input);
    for prefix in [":pasta ", ":local ", ":dir ", ":set "] {
        if lower.starts_with(prefix) {
            return Some(input[prefix.len()..].trim().into());
        }
    }
    if source == SOURCE_LOCAL && input.starts_with(['/', '~', '.']) {
        return Some(input.into());
    }
    None
}
pub fn parse_local_folder_choice(input: &str) -> (i64, bool) {
    let input = util::lower(input.trim());
    if input.len() < 2 || !input.starts_with(['p', 'f']) {
        return (0, false);
    }
    util::int(&input[1..])
}
pub fn next_source(source: i64) -> i64 {
    match source {
        0 => 1,
        1 => 2,
        _ => 0,
    }
}
pub fn local_range(total: usize, page: usize, height: i64) -> (usize, usize) {
    let size = if height <= 0 {
        10
    } else {
        (height - 13).clamp(1, 10) as usize
    };
    let mut start = page.saturating_mul(size);
    if start >= total {
        start = total.saturating_sub(1) / size * size;
    }
    (start, (start + size).min(total))
}
