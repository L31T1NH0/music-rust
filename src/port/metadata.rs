//! Local duration enrichment belongs to the UI; the recorded search contract stays intact.
use super::model::{Model, Panel, State, duration};
use music_player::port::task::TaskControl;
use music_search::port::process::{self, Cancellation};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, SystemTime},
};

type FileKey = (PathBuf, u64, Option<SystemTime>);
#[derive(Default)]
pub struct Metadata {
    cache: HashMap<FileKey, String>,
    pending: Option<(TaskControl, Receiver<(FileKey, String)>)>,
}
fn probe(path: &Path, cancel: &Cancellation) -> Option<String> {
    let mut out = Vec::new();
    let result = process::run(
        Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "format=duration",
                "-of",
                "default=noprint_wrappers=1:nokey=1",
                "-i",
            ])
            .arg(path),
        cancel,
        |chunk| {
            if out.len() + chunk.len() <= 1024 {
                out.extend_from_slice(chunk);
            }
        },
    )
    .ok()?;
    if !result.status.success() {
        return None;
    }
    let seconds: f64 = std::str::from_utf8(&out).ok()?.trim().parse().ok()?;
    (seconds.is_finite() && seconds > 0.0).then(|| duration(seconds))
}
impl Metadata {
    pub fn update(&mut self, m: &mut Model) {
        if let Some((_, rx)) = &self.pending {
            match rx.try_recv() {
                Ok((key, value)) => {
                    self.cache.insert(key, value);
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let (start, end) = if m.state == State::Results {
            m.result_range()
        } else if m.state == State::Search
            && m.panel == Panel::Main
            && m.source == 2
            && !m.show_folders
        {
            m.local_range()
        } else {
            return;
        };
        let root = m.root.clone();
        let tracks = if m.state == State::Results {
            &mut m.tracks
        } else {
            &mut m.local_tracks
        };
        for track in tracks
            .iter_mut()
            .take(end)
            .skip(start)
            .filter(|t| t.source == 2)
        {
            let path = track
                .local_path
                .clone()
                .unwrap_or_else(|| PathBuf::from(&track.url));
            let Ok(info) = fs::metadata(&path) else {
                track.duration = "—".into();
                continue;
            };
            let key = (path, info.len(), info.modified().ok());
            if let Some(value) = self.cache.get(&key) {
                track.duration.clone_from(value);
                continue;
            }
            track.duration = "—".into();
            if self.pending.is_some() {
                continue;
            }
            let task = TaskControl::child(&root);
            let worker = task.clone();
            let (tx, rx) = mpsc::sync_channel(1);
            self.pending = Some((task, rx));
            thread::spawn(move || {
                let cancel = worker
                    .cancellation()
                    .child_with_timeout(Duration::from_secs(3));
                let value = probe(&key.0, &cancel).unwrap_or_else(|| "—".into());
                let _ = tx.send((key, value));
                worker.finish();
            });
        }
    }
    pub fn shutdown(&mut self) {
        if let Some((task, _)) = self.pending.take() {
            task.cancel_and_wait(Duration::from_secs(3));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use music_storage::port::{config::Paths, history::Track};
    fn wav(path: &Path, seconds: u32) {
        let bytes = seconds * 8000 * 2;
        let mut data = Vec::new();
        data.extend(b"RIFF");
        data.extend((36 + bytes).to_le_bytes());
        data.extend(b"WAVEfmt ");
        data.extend(16u32.to_le_bytes());
        data.extend(1u16.to_le_bytes());
        data.extend(1u16.to_le_bytes());
        data.extend(8000u32.to_le_bytes());
        data.extend(16000u32.to_le_bytes());
        data.extend(2u16.to_le_bytes());
        data.extend(16u16.to_le_bytes());
        data.extend(b"data");
        data.extend(bytes.to_le_bytes());
        data.resize(44 + bytes as usize, 0);
        fs::write(path, data).unwrap();
    }
    #[test]
    fn local_duration_worker_cache_and_changed_or_invalid_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("á faixa.wav");
        wav(&path, 65);
        let mut model = Model::empty(Paths::from_roots(dir.path(), None, None), dir.path().into());
        model.source = 2;
        model.local_configured = true;
        model.local_tracks = vec![Track {
            source: 2,
            url: path.to_string_lossy().into_owned(),
            duration: "local".into(),
            ..Track::default()
        }];
        let mut metadata = Metadata::default();
        for (seconds, expected) in [(Some(65), "1:05"), (Some(125), "2:05"), (None, "—")] {
            if let Some(seconds) = seconds {
                wav(&path, seconds);
            } else {
                fs::write(&path, "invalid audio").unwrap();
            }
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                metadata.update(&mut model);
                if metadata.pending.is_none() && model.local_tracks[0].duration == expected {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "duration: {}",
                    model.local_tracks[0].duration
                );
                thread::sleep(Duration::from_millis(10));
            }
            metadata.update(&mut model);
            assert!(
                metadata.pending.is_none(),
                "cached files must not start another probe"
            );
        }
        fs::remove_file(path).unwrap();
        metadata.update(&mut model);
        assert_eq!(model.local_tracks[0].duration, "—");
        metadata.shutdown();
    }
}
