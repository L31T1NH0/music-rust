use super::config::Paths;
use super::persist::{self, Error, GoObject};
use serde::de::{IgnoredAny, MapAccess};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

pub const SOURCE_YT: i64 = 0;
pub const SOURCE_SC: i64 = 1;
pub const SOURCE_LOCAL: i64 = 2;
pub const MAX_HISTORY: usize = 50;
pub const MAX_PLAY_HISTORY: usize = 100;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Track {
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub artist: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cover: String,
    pub channel: String,
    pub duration: String,
    #[serde(rename = "URL")]
    pub url: String,
    pub source: i64,
    // Unix filenames may contain non-UTF-8 bytes; JSON retains the Go schema.
    #[serde(skip)]
    pub local_path: Option<std::path::PathBuf>,
}
impl GoObject for Track {
    fn read_field<'de, A: MapAccess<'de>>(
        &mut self,
        key: &str,
        map: &mut A,
    ) -> Result<(), A::Error> {
        if key == "source" {
            if let Some(value) = map.next_value::<Option<i64>>()? {
                self.source = value;
            }
            return Ok(());
        }
        let field = match key {
            "title" => &mut self.title,
            "artist" => &mut self.artist,
            "cover" => &mut self.cover,
            "channel" => &mut self.channel,
            "duration" => &mut self.duration,
            "url" => &mut self.url,
            _ => {
                let _ = map.next_value::<IgnoredAny>()?;
                return Ok(());
            }
        };
        if let Some(value) = map.next_value::<Option<String>>()? {
            *field = value;
        }
        Ok(())
    }
}
persist::go_deserialize!(Track);

#[derive(Default)]
pub struct SearchHistory(pub Vec<String>);
impl<'de> Deserialize<'de> for SearchHistory {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let values = Option::<Vec<Option<String>>>::deserialize(d)?.unwrap_or_default();
        Ok(Self(
            values.into_iter().map(Option::unwrap_or_default).collect(),
        ))
    }
}
#[derive(Default)]
pub struct PlayHistory(pub Vec<Track>);
impl<'de> Deserialize<'de> for PlayHistory {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self(
            Option::<Vec<Track>>::deserialize(d)?.unwrap_or_default(),
        ))
    }
}
fn line(text: String) -> Result<String, Error> {
    music_format::one_line(text).map_err(Error::Validation)
}
pub fn sanitize_track(mut track: Track) -> Result<Track, Error> {
    if let Some(path) = track.local_path.take() {
        let mut bytes = path.as_os_str().as_encoded_bytes();
        let mut url = String::new();
        while !bytes.is_empty() {
            match std::str::from_utf8(bytes) {
                Ok(text) => {
                    url.push_str(text);
                    break;
                }
                Err(e) => {
                    if let Ok(text) = std::str::from_utf8(&bytes[..e.valid_up_to()]) {
                        url.push_str(text);
                    }
                    bytes = &bytes[e.valid_up_to()
                        + e.error_len().unwrap_or(bytes.len() - e.valid_up_to())..];
                }
            }
        }
        track.url = url;
    }
    track.title = line(track.title)?;
    track.artist = line(track.artist)?;
    track.channel = line(track.channel)?;
    track.duration = line(track.duration)?;
    track.cover = track.cover.trim().into();
    track.url = track.url.trim().into();
    Ok(track)
}
pub fn normalize_search_history(
    history: impl IntoIterator<Item = String>,
) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for query in history {
        let query = line(query)?;
        let key: String = query
            .chars()
            .flat_map(|c| c.to_lowercase().take(1))
            .collect();
        if query.is_empty() || !seen.insert(key) {
            continue;
        }
        out.push(query);
        if out.len() == MAX_HISTORY {
            break;
        }
    }
    Ok(out)
}
pub fn normalize_play_history(
    history: impl IntoIterator<Item = Track>,
) -> Result<Vec<Track>, Error> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for track in history {
        let track = sanitize_track(track)?;
        if track.url.is_empty()
            || track.title.is_empty()
            || !matches!(track.source, SOURCE_YT | SOURCE_SC | SOURCE_LOCAL)
        {
            continue;
        }
        if track.source == SOURCE_LOCAL
            && std::fs::metadata(&track.url).map_or(true, |info| info.is_dir())
        {
            continue;
        }
        if !seen.insert(track.url.clone()) {
            continue;
        }
        out.push(track);
        if out.len() == MAX_PLAY_HISTORY {
            break;
        }
    }
    Ok(out)
}
fn load_with_legacy<T: serde::de::DeserializeOwned + Default>(
    path: &Path,
    legacy: &Path,
    allow_legacy: bool,
    limit: u64,
) -> Result<T, Error> {
    match persist::read_json_file(path, limit) {
        Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            if !allow_legacy {
                return Ok(T::default());
            }
            match persist::read_json_file(legacy, limit) {
                Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
                result => result,
            }
        }
        result => result,
    }
}
pub fn load_history(paths: &Paths) -> Result<Vec<String>, Error> {
    normalize_search_history(
        load_with_legacy::<SearchHistory>(
            &paths.search_history,
            &paths.legacy_search,
            paths.read_legacy,
            1 << 20,
        )?
        .0,
    )
}
pub fn load_play_history(paths: &Paths) -> Result<Vec<Track>, Error> {
    normalize_play_history(
        load_with_legacy::<PlayHistory>(
            &paths.play_history,
            &paths.legacy_play,
            paths.read_legacy,
            4 << 20,
        )?
        .0,
    )
}
pub fn save_history(paths: &Paths, memory: &[String], query: &str) -> (Vec<String>, Option<Error>) {
    let query = match line(query.into()) {
        Ok(q) => q,
        Err(e) => return (memory.to_vec(), Some(e)),
    };
    if query.is_empty() {
        return result_pair(normalize_search_history(memory.to_vec()));
    }
    let result = persist::with_file_lock(&paths.search_history, || {
        let disk = match persist::read_json_file::<SearchHistory>(&paths.search_history, 1 << 20) {
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                SearchHistory::default()
            }
            result => result?,
        };
        let saved = normalize_search_history(
            std::iter::once(query.clone())
                .chain(disk.0)
                .chain(memory.to_vec()),
        )?;
        persist::write_json_atomic(&paths.search_history, &saved, 0o600)?;
        Ok(saved)
    });
    match result {
        Ok(saved) => (saved, None),
        Err(e) => {
            let (fallback, _) = result_pair(normalize_search_history(
                std::iter::once(query).chain(memory.to_vec()),
            ));
            (fallback, Some(e))
        }
    }
}
pub fn save_play_history(
    paths: &Paths,
    memory: &[Track],
    track: Track,
) -> (Vec<Track>, Option<Error>) {
    let track = match sanitize_track(track) {
        Ok(t) => t,
        Err(e) => return (memory.to_vec(), Some(e)),
    };
    if track.url.is_empty() || track.title.is_empty() {
        return result_pair(normalize_play_history(memory.to_vec()));
    }
    let result = persist::with_file_lock(&paths.play_history, || {
        let disk = match persist::read_json_file::<PlayHistory>(&paths.play_history, 4 << 20) {
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => PlayHistory::default(),
            result => result?,
        };
        let saved = normalize_play_history(
            std::iter::once(track.clone())
                .chain(disk.0)
                .chain(memory.to_vec()),
        )?;
        persist::write_json_atomic(&paths.play_history, &saved, 0o600)?;
        Ok(saved)
    });
    match result {
        Ok(saved) => (saved, None),
        Err(e) => {
            let (fallback, _) = result_pair(normalize_play_history(
                std::iter::once(track).chain(memory.to_vec()),
            ));
            (fallback, Some(e))
        }
    }
}
fn result_pair<T: Default>(result: Result<T, Error>) -> (T, Option<Error>) {
    match result {
        Ok(value) => (value, None),
        Err(e) => (T::default(), Some(e)),
    }
}
