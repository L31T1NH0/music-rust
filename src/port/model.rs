use music_player::port::{player::Session, task::TaskControl};
use music_search::port::{local, process::Cancellation};
use music_storage::port::{
    config::{self, Config, MusicSyncConfig, Paths},
    history::{self, Track},
};
use music_sync::port::music_sync::MusicState;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};
use tui_input::Input;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Search,
    Searching,
    Results,
    Loading,
    Playing,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Main,
    History,
    Queue,
    Downloads,
}
pub struct Download {
    pub track: Track,
    pub status: String,
    pub path: String,
    pub done: bool,
    pub error: Option<String>,
    pub control: Option<TaskControl>,
}
pub enum Message {
    Search {
        id: u64,
        tracks: Vec<Track>,
        query: String,
        error: Option<String>,
        canceled: bool,
    },
    Ready {
        id: u64,
        session: Session,
        control: TaskControl,
    },
    PlayerError {
        id: u64,
        track: Track,
        error: String,
        canceled: bool,
    },
    Ended {
        id: u64,
        error: Option<String>,
    },
    Status {
        id: u64,
        pos: f64,
        duration: f64,
        paused: bool,
        volume: i64,
        error: Option<String>,
    },
    Control {
        id: u64,
        action: String,
        error: Option<String>,
        bass: Option<bool>,
    },
    Download {
        id: u64,
        track: Track,
        path: String,
        error: Option<String>,
        canceled: bool,
    },
    Progress {
        id: u64,
        status: String,
        closed: bool,
    },
    SyncDone(Option<String>),
}
pub enum Effect {
    Search {
        id: u64,
        query: String,
        source: i64,
        dir: PathBuf,
        control: TaskControl,
    },
    Start {
        id: u64,
        track: Track,
        old: Option<Session>,
        volume: i64,
        bass: bool,
        control: TaskControl,
    },
    Poll(u64),
    SchedulePoll(u64),
    Control {
        id: u64,
        action: String,
        command: Vec<serde_json::Value>,
        bass: Option<bool>,
    },
    Stop(Session),
    Download {
        id: u64,
        track: Track,
        destination: PathBuf,
        format: String,
        control: TaskControl,
    },
}
pub struct Model {
    pub paths: Paths,
    pub home: PathBuf,
    pub config_base: PathBuf,
    pub root: Cancellation,
    pub state: State,
    pub panel: Panel,
    pub width: u16,
    pub height: u16,
    pub source: i64,
    pub local_dir: PathBuf,
    pub browse_dir: PathBuf,
    pub local_configured: bool,
    pub folders: Vec<local::FolderItem>,
    pub local_tracks: Vec<Track>,
    pub local_page: usize,
    pub local_cursor: Option<usize>,
    pub show_folders: bool,
    pub local_positions: BTreeMap<(PathBuf, bool), (Option<PathBuf>, usize)>,
    pub local_modes: BTreeMap<PathBuf, bool>,
    pub preview_dir: Option<PathBuf>,
    pub preview_entries: Vec<(PathBuf, bool)>,
    pub preview_error: bool,
    pub preview_loading: bool,
    pub player_fullscreen: bool,
    pub search: Input,
    pub selection: Input,
    pub history: Vec<String>,
    pub history_pos: i64,
    pub play_history: Vec<Track>,
    pub tracks: Vec<Track>,
    pub last_query: String,
    pub result_page: usize,
    pub result_cursor: Option<usize>,
    pub search_id: u64,
    pub search_task: Option<TaskControl>,
    pub queue: Vec<Track>,
    pub current: Option<Track>,
    pub player: Option<Session>,
    pub player_id: Option<u64>,
    pub player_task: Option<TaskControl>,
    pub player_req: u64,
    pub browse_after_start: Option<(State, Panel)>,
    pub pos: f64,
    pub duration: f64,
    pub paused: bool,
    pub volume: i64,
    pub bass: bool,
    pub bass_pending: bool,
    pub status: String,
    pub status_error: bool,
    pub download_id: u64,
    pub downloads: BTreeMap<u64, Download>,
    pub download_urls: BTreeMap<String, u64>,
    pub download_format: String,
    pub sync_config: MusicSyncConfig,
    pub music: MusicState,
    pub quit: bool,
    pub help: bool,
}
impl Model {
    pub fn empty(paths: Paths, home: PathBuf) -> Self {
        let config_base = paths
            .config
            .parent()
            .and_then(|p| p.parent())
            .unwrap_or(&home)
            .to_path_buf();
        let dir = local::default_music_dir(&home, &config_base);
        Self {
            paths,
            home,
            config_base,
            root: Cancellation::default(),
            state: State::Search,
            panel: Panel::Main,
            width: 80,
            height: 24,
            source: 0,
            local_dir: dir.clone(),
            browse_dir: dir,
            local_configured: false,
            folders: Vec::new(),
            local_tracks: Vec::new(),
            local_page: 0,
            local_cursor: None,
            show_folders: false,
            local_positions: BTreeMap::new(),
            local_modes: BTreeMap::new(),
            preview_dir: None,
            preview_entries: Vec::new(),
            preview_error: false,
            preview_loading: false,
            player_fullscreen: false,
            search: Input::default(),
            selection: Input::default(),
            history: Vec::new(),
            history_pos: -1,
            play_history: Vec::new(),
            tracks: Vec::new(),
            last_query: String::new(),
            result_page: 0,
            result_cursor: None,
            search_id: 0,
            search_task: None,
            queue: Vec::new(),
            current: None,
            player: None,
            player_id: None,
            player_task: None,
            player_req: 0,
            browse_after_start: None,
            pos: 0.0,
            duration: 0.0,
            paused: false,
            volume: 80,
            bass: false,
            bass_pending: false,
            status: String::new(),
            status_error: false,
            download_id: 0,
            downloads: BTreeMap::new(),
            download_urls: BTreeMap::new(),
            download_format: "mp3".into(),
            sync_config: MusicSyncConfig::default(),
            music: MusicState::default(),
            quit: false,
            help: false,
        }
    }
    pub fn load(paths: Paths, home: PathBuf) -> Self {
        let mut m = Self::empty(paths, home);
        let mut warnings = Vec::new();
        let cfg = match config::load_config(&m.paths) {
            Ok(c) => c,
            Err(e) => {
                warnings.push(format!("configuração ignorada: {e}"));
                Config::default()
            }
        };
        m.history = history::load_history(&m.paths).unwrap_or_else(|e| {
            warnings.push(format!("histórico de buscas ignorado: {e}"));
            Vec::new()
        });
        m.play_history = history::load_play_history(&m.paths).unwrap_or_else(|e| {
            warnings.push(format!("histórico de reprodução ignorado: {e}"));
            Vec::new()
        });
        m.sync_config = cfg.music_sync;
        if let Some(v) = cfg.volume {
            m.volume = v;
        }
        if !cfg.download_format.is_empty() {
            m.download_format = cfg.download_format;
        }
        if !cfg.local_dir.is_empty() {
            match local::normalize_dir(&cfg.local_dir, &m.home) {
                Ok(dir) => {
                    m.local_dir = dir.clone();
                    m.browse_dir = dir;
                    m.local_configured = true;
                    m.show_folders = true;
                }
                Err(_) => warnings.push(format!(
                    "pasta configurada não está disponível: {}",
                    cfg.local_dir
                )),
            }
        }
        if let Err(e) = m.refresh_local()
            && m.local_configured
        {
            warnings.push(format!("biblioteca local não pôde ser lida: {}", line(&e)));
        }
        m.status = warnings.join("; ");
        m.status_error = !warnings.is_empty();
        m
    }
    pub fn config(&self) -> Config {
        Config {
            music_sync: self.sync_config.clone(),
            local_dir: if self.local_configured {
                self.local_dir.to_string_lossy().into_owned()
            } else {
                String::new()
            },
            volume: Some(self.volume),
            download_format: self.download_format.clone(),
        }
    }
    pub fn set_status(&mut self, text: impl Into<String>, error: bool) {
        self.status = text.into();
        self.status_error = error;
    }
    pub fn cancel_operations(&self) {
        if let Some(t) = &self.search_task {
            t.cancel_only();
        }
        if let Some(t) = &self.player_task {
            t.cancel_only();
        }
        for d in self.downloads.values() {
            if !d.done
                && let Some(t) = &d.control
            {
                t.cancel_only();
            }
        }
    }
    pub fn task(&self, timeout: Option<Duration>) -> TaskControl {
        match timeout {
            Some(t) => TaskControl::timed_child(&self.root, t),
            None => TaskControl::child(&self.root),
        }
    }
    pub fn side_player(&self) -> bool {
        self.width >= 96 && self.height >= 14
    }
    pub fn result_size(&self) -> usize {
        if self.height == 0 {
            10
        } else {
            // Body minus borders, table header, input and player/status rows.
            usize::from(
                self.height
                    .saturating_sub(if self.side_player() {
                        5
                    } else if self.height >= 10 {
                        9
                    } else {
                        6
                    })
                    .saturating_sub(u16::from(!self.status.is_empty())),
            )
            .max(1)
        }
    }
    pub fn result_range(&self) -> (usize, usize) {
        let size = self.result_size();
        range(
            self.tracks.len(),
            self.result_cursor
                .map(|i| i / size)
                .unwrap_or(self.result_page),
            size,
        )
    }
    pub fn local_size(&self) -> usize {
        self.result_size()
    }
    pub fn selected(&self, local: bool) -> Option<usize> {
        let count = if local {
            self.local_count()
        } else {
            self.tracks.len()
        };
        if count == 0 {
            return None;
        }
        let cursor = if local {
            self.local_cursor
        } else {
            self.result_cursor
        };
        Some(
            cursor
                .unwrap_or_else(|| {
                    if local {
                        self.local_range().0
                    } else {
                        self.result_range().0
                    }
                })
                .min(count - 1),
        )
    }
    pub fn set_cursor(&mut self, local: bool, index: usize) {
        let count = if local {
            self.local_count()
        } else {
            self.tracks.len()
        };
        let size = if local {
            self.local_size()
        } else {
            self.result_size()
        };
        let index = index.min(count.saturating_sub(1));
        if local {
            self.local_page = index / size;
            self.local_cursor = Some(index);
        } else {
            self.result_page = index / size;
            self.result_cursor = Some(index);
        }
    }
    pub fn move_cursor(&mut self, local: bool, delta: isize) {
        self.set_cursor(
            local,
            self.selected(local)
                .unwrap_or(0)
                .saturating_add_signed(delta),
        );
    }
    pub fn resize(&mut self, width: u16, height: u16) {
        let result = self.selected(false).unwrap_or(0);
        let local = self.selected(true).unwrap_or(0);
        self.width = width;
        self.height = height;
        self.set_cursor(false, result);
        self.set_cursor(true, local);
    }
    pub fn local_count(&self) -> usize {
        if self.show_folders {
            self.folders.len()
        } else {
            self.local_tracks.len()
        }
    }
    pub fn local_range(&self) -> (usize, usize) {
        let size = self.local_size();
        range(
            self.local_count(),
            self.local_cursor
                .map(|i| i / size)
                .unwrap_or(self.local_page),
            size,
        )
    }
}
pub fn range(total: usize, page: usize, size: usize) -> (usize, usize) {
    let start = page
        .saturating_mul(size)
        .min(total.saturating_sub(1) / size * size);
    (start, (start + size).min(total))
}
pub fn line(s: &str) -> String {
    music_format::one_line(s.into()).unwrap_or_default()
}
pub fn truncate(s: &str, n: usize) -> String {
    music_format::truncate(s.into(), n as i64).unwrap_or_default()
}
pub fn duration(n: f64) -> String {
    music_format::fmt_duration(n).unwrap_or_default()
}
pub fn set_input(input: &mut Input, value: impl Into<String>) {
    *input = Input::new(value.into());
}
