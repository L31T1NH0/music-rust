use super::{
    Error,
    process::{self, Cancellation},
    util,
};
use music_storage::port::{
    history::{SOURCE_LOCAL, SOURCE_SC, SOURCE_YT, Track, sanitize_track},
    persist,
};
use serde_json::Value;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::SyncSender;

#[derive(Clone)]
pub struct Backend {
    pub program: PathBuf,
}
impl Default for Backend {
    fn default() -> Self {
        Self {
            program: "yt-dlp".into(),
        }
    }
}
impl Backend {
    fn command(&self) -> Result<Command, Error> {
        let path = resolve_program(
            &self.program,
            std::env::var_os("PATH").as_deref().unwrap_or_default(),
        )?;
        Ok(Command::new(path))
    }
    pub fn search(
        &self,
        query: &str,
        limit: usize,
        source: i64,
        cancel: &Cancellation,
    ) -> (Vec<Track>, Option<Error>) {
        if let Err(e) = cancel.check() {
            return (Vec::new(), Some(e));
        }
        let mut command = match self.command() {
            Ok(c) => c,
            Err(e) => return (Vec::new(), Some(e)),
        };
        command.args([
            format!(
                "{}search{limit}:{query}",
                if source == SOURCE_SC { "sc" } else { "yt" }
            ),
            "--dump-json".into(),
            "--flat-playlist".into(),
            "--no-warnings".into(),
            "--quiet".into(),
        ]);
        let mut stdout = Vec::new();
        let execution = match process::run(&mut command, cancel, |bytes| {
            stdout.extend_from_slice(bytes)
        }) {
            Ok(e) => e,
            Err(e) => return (Vec::new(), Some(e)),
        };
        let error = exit_error(&execution, true);
        match parse_remote(&stdout, limit, source) {
            Ok(tracks) => (tracks, error),
            Err(e) => (Vec::new(), Some(e)),
        }
    }
    pub fn download(
        &self,
        track: &Track,
        destination: &Path,
        format: &str,
        cancel: &Cancellation,
        progress: Option<SyncSender<String>>,
    ) -> DownloadResult {
        if track.source == SOURCE_LOCAL {
            return DownloadResult {
                path: track.url.clone(),
                error: None,
            };
        }
        if let Err(e) = fs::DirBuilder::new()
            .recursive(true)
            .mode(0o755)
            .create(destination)
        {
            return DownloadResult {
                path: String::new(),
                error: Some(Error::DownloadDir(e)),
            };
        }
        if let Err(e) = cancel.check() {
            return DownloadResult {
                path: String::new(),
                error: Some(e),
            };
        }
        let mut command = match self.command() {
            Ok(c) => c,
            Err(e) => {
                return DownloadResult {
                    path: String::new(),
                    error: Some(e),
                };
            }
        };
        command.args(download_arguments(track, destination, format));
        let mut output = DownloadOutput::new(progress);
        let execution = process::run(&mut command, cancel, |bytes| output.write(bytes));
        let (path, output_error) = output.finish(&util::path_text(destination));
        let error = match execution {
            Err(e) => Some(e),
            Ok(execution) => exit_error(&execution, false)
                .or_else(|| output_error.map(|e| Error::Execute(e.to_string()))),
        };
        DownloadResult {
            path: if error.is_none() { path } else { String::new() },
            error,
        }
    }
}
fn resolve_program(program: &Path, paths: &std::ffi::OsStr) -> Result<PathBuf, Error> {
    let executable = |p: &Path| {
        fs::metadata(p).is_ok_and(|m| !m.is_dir() && m.permissions().mode() & 0o111 != 0)
    };
    let path = if program.as_os_str().as_encoded_bytes().contains(&b'/') {
        if executable(program) {
            Some(program.to_path_buf())
        } else {
            None
        }
    } else {
        let found = std::env::split_paths(paths)
            .map(|dir| dir.join(program))
            .find(|p| executable(p));
        if found.as_ref().is_some_and(|p| !p.is_absolute()) {
            return Err(Error::Execute(format!(
                "exec: {:?}: cannot run executable found relative to current directory",
                program.as_os_str()
            )));
        }
        found
    };
    path.ok_or_else(|| Error::Message("yt-dlp não encontrado no PATH".into()))
}
fn exit_error(execution: &process::Execution, search: bool) -> Option<Error> {
    if execution.status.success() {
        return None;
    }
    let stderr = if search {
        execution.search_stderr()
    } else {
        execution.stderr.clone()
    };
    let detail = util::truncate(&util::line_bytes(&stderr), 180).unwrap_or_default();
    Some(Error::Message(if detail.is_empty() {
        format!(
            "yt-dlp encerrou com código {}",
            execution.status.code().unwrap_or(-1)
        )
    } else {
        format!("yt-dlp: {detail}")
    }))
}
pub fn parse_remote(output: &[u8], limit: usize, source: i64) -> Result<Vec<Track>, Error> {
    let mut tracks = Vec::new();
    for raw in output.split(|&b| b == b'\n') {
        let raw = util::valid_utf8(raw, "�", false);
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        let data = match persist::parse_json::<Value>(raw.as_bytes()) {
            Ok(Value::Object(value)) => value,
            _ => continue,
        };
        let text = |key: &str| data.get(key).and_then(Value::as_str).unwrap_or_default();
        let url = if !text("webpage_url").is_empty() {
            text("webpage_url").to_string()
        } else if source == SOURCE_YT && !text("id").is_empty() {
            format!("https://www.youtube.com/watch?v={}", text("id"))
        } else {
            continue;
        };
        let title = if util::line(text("title"))?.is_empty() {
            "Sem título"
        } else {
            text("title")
        };
        let mut channel = "?";
        for key in ["channel", "uploader"] {
            if !util::line(text(key))?.is_empty() {
                channel = text(key);
                break;
            }
        }
        let duration = match data.get("duration").and_then(Value::as_f64) {
            Some(seconds) => music_format::fmt_duration(seconds).map_err(Error::Message)?,
            None => "—".into(),
        };
        let cover = if !text("thumbnail").is_empty() {
            text("thumbnail")
        } else {
            data.get("thumbnails")
                .and_then(Value::as_array)
                .and_then(|items| items.last())
                .and_then(|last| last.get("url"))
                .and_then(Value::as_str)
                .unwrap_or_default()
        };
        tracks.push(
            sanitize_track(Track {
                title: title.into(),
                artist: text("artist").into(),
                cover: cover.into(),
                channel: channel.into(),
                duration,
                url,
                source,
                local_path: None,
            })
            .map_err(|e| Error::Message(e.to_string()))?,
        );
        if limit > 0 && tracks.len() == limit {
            break;
        }
    }
    Ok(tracks)
}
pub fn download_arguments(track: &Track, destination: &Path, format: &str) -> Vec<OsString> {
    let mut args: Vec<OsString> = if format == "original" {
        vec!["-f".into(), "bestaudio/best".into()]
    } else {
        ["-x", "--audio-format", "mp3", "--audio-quality", "0"]
            .map(OsString::from)
            .to_vec()
    };
    args.extend(["--no-playlist","--trim-filenames","180","--no-warnings","--no-colors","--progress","--newline","--progress-template","download:music-progress:%(progress._percent_str)s|%(progress._speed_str)s|ETA %(progress._eta_str)s","--print","after_move:filepath","-o"].map(OsString::from));
    args.push(
        destination
            .join("%(title)s [%(id)s].%(ext)s")
            .into_os_string(),
    );
    args.push("--".into());
    args.push(track.url.clone().into());
    args
}
pub struct DownloadResult {
    pub path: String,
    pub error: Option<Error>,
}
pub struct DownloadOutput {
    pending: Vec<u8>,
    saved: String,
    error: Option<Error>,
    progress: Option<SyncSender<String>>,
}
impl DownloadOutput {
    pub fn new(progress: Option<SyncSender<String>>) -> Self {
        Self {
            pending: Vec::new(),
            saved: String::new(),
            error: None,
            progress,
        }
    }
    pub fn write(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        while let Some(newline) = self.pending.iter().position(|&b| b == b'\n') {
            let line: Vec<_> = self.pending.drain(..=newline).collect();
            self.consume(&line[..line.len() - 1]);
        }
        if self.pending.len() > 256 << 10 {
            self.pending.clear();
            if self.error.is_none() {
                self.error = Some(Error::Message(
                    "linha de saída do yt-dlp excede o limite".into(),
                ));
            }
        }
    }
    fn consume(&mut self, bytes: &[u8]) {
        let line = util::line_bytes(bytes);
        if let Some(status) = line.strip_prefix("music-progress:") {
            let status = status
                .split('|')
                .map(str::trim)
                .collect::<Vec<_>>()
                .join(" · ");
            if let Ok(status) = util::truncate(&status, 80)
                && !status.is_empty()
                && let Some(progress) = &self.progress
            {
                let _ = progress.try_send(status);
            }
        } else if !line.is_empty() {
            self.saved = line;
        }
    }
    pub fn finish(mut self, fallback: &str) -> (String, Option<Error>) {
        if !self.pending.is_empty() {
            let pending = std::mem::take(&mut self.pending);
            self.consume(&pending);
        }
        if self.saved.is_empty() {
            self.saved = fallback.into();
        }
        (self.saved, self.error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn implicit_relative_path_is_rejected_like_go() -> Result<(), Box<dyn std::error::Error>> {
        let cwd = std::env::current_dir()?;
        let dir = tempfile::Builder::new()
            .prefix(".music-path-check-")
            .tempdir_in(&cwd)?;
        let file = dir.path().join("yt-dlp");
        fs::write(&file, b"#!/bin/sh\nexit 0\n")?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755))?;
        let relative = dir.path().strip_prefix(&cwd)?;
        assert!(matches!(
            resolve_program(Path::new("yt-dlp"), relative.as_os_str()),
            Err(Error::Execute(_))
        ));
        assert_eq!(
            resolve_program(&relative.join("yt-dlp"), std::ffi::OsStr::new(""))?,
            relative.join("yt-dlp")
        );
        Ok(())
    }
}
