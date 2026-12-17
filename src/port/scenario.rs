use super::model::*;
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers as M};
use music_storage::port::{config::Paths, history::Track};
use serde::Deserialize;
use serde_json::{Value, json};
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Scenario {
    state: usize,
    source: i64,
    count: usize,
    queue: usize,
    page: usize,
    height: u16,
    width: u16,
    current: bool,
    bass: bool,
    pending: bool,
    paused: bool,
    local: bool,
    history: Vec<String>,
    input: String,
    actions: Vec<Action>,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Action {
    op: String,
    value: String,
    error: String,
    #[serde(rename = "ID")]
    id: u64,
    track: Track,
    tracks: Vec<Track>,
    canceled: bool,
    closed: bool,
    enabled: bool,
    changed: bool,
    paused: bool,
    pos: f64,
    duration: f64,
    volume: i64,
}
pub fn test_tracks(count: usize, source: i64) -> Vec<Track> {
    (1..=count)
        .map(|i| Track {
            title: format!("faixa {i}"),
            channel: "artista".into(),
            duration: "3:00".into(),
            url: format!("https://example.invalid/{i}"),
            source,
            ..Track::default()
        })
        .collect()
}
pub fn key(value: &str) -> KeyEvent {
    let (code, mods) = match value {
        "enter" => (K::Enter, M::NONE),
        "esc" => (K::Esc, M::NONE),
        "up" => (K::Up, M::NONE),
        "down" => (K::Down, M::NONE),
        "left" => (K::Left, M::NONE),
        "right" => (K::Right, M::NONE),
        "space" => (K::Char(' '), M::NONE),
        "tab" => (K::Tab, M::NONE),
        "ctrl+s" => (K::Char('s'), M::CONTROL),
        "ctrl+f" => (K::Char('f'), M::CONTROL),
        "ctrl+c" => (K::Char('c'), M::CONTROL),
        _ => (K::Char(value.chars().next().unwrap_or('\0')), M::NONE),
    };
    KeyEvent::new(code, mods)
}
pub(super) fn run(input: &str) -> Result<String, String> {
    let s: Scenario = serde_json::from_str(input).map_err(|_| "entrada inválida")?;
    let root = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut paths = Paths::from_roots(root.path(), None, None);
    paths.config = root.path().join("config.json");
    paths.search_history = root.path().join("history.json");
    paths.play_history = root.path().join("play.json");
    let mut m = Model::empty(paths, root.path().into());
    m.state = match s.state {
        1 => State::Searching,
        2 => State::Results,
        3 => State::Loading,
        4 => State::Playing,
        _ => State::Search,
    };
    m.source = s.source;
    m.tracks = test_tracks(s.count, s.source);
    m.local_tracks = test_tracks(s.count, 2);
    m.queue = test_tracks(s.queue, 0);
    m.result_page = s.page;
    m.height = s.height;
    m.width = s.width;
    m.bass = s.bass;
    m.bass_pending = s.pending;
    m.paused = s.paused;
    m.local_configured = s.local;
    m.local_dir = root.path().into();
    m.browse_dir = root.path().into();
    m.history = s.history;
    set_input(&mut m.search, s.input);
    m.search_id = 2;
    m.player_req = 7;
    if s.current {
        m.current = test_tracks(1, 0).into_iter().next();
        m.player_id = Some(9);
    }
    let mut out = Vec::new();
    for a in s.actions {
        let error = (!a.error.is_empty()).then_some(a.error.clone());
        let effects = match a.op.as_str() {
            "submit" => {
                set_input(&mut m.search, a.value);
                m.submit()
            }
            "select" => m.select(&a.value),
            "queue" => {
                m.queue_command(&a.value);
                vec![]
            }
            "enqueue" => m.enqueue(a.tracks),
            "begin" => m.begin(a.track),
            "key" => m.key(key(&a.value)),
            "search" => m.update(Message::Search {
                id: a.id,
                tracks: a.tracks,
                query: a.value,
                error,
                canceled: a.canceled,
            }),
            "player_error" => m.update(Message::PlayerError {
                id: a.id,
                track: a.track,
                error: a.error,
                canceled: a.canceled,
            }),
            "ended" => m.update(Message::Ended { id: a.id, error }),
            "status" => m.update(Message::Status {
                id: a.id,
                pos: a.pos,
                duration: a.duration,
                paused: a.paused,
                volume: a.volume,
                error,
            }),
            "control" => m.update(Message::Control {
                id: a.id,
                action: a.value,
                error,
                bass: a.changed.then_some(a.enabled),
            }),
            "progress" => m.update(Message::Progress {
                id: a.id,
                status: a.value,
                closed: a.closed,
            }),
            "download_done" => m.update(Message::Download {
                id: a.id,
                track: a.track,
                path: a.value,
                error,
                canceled: a.canceled,
            }),
            "download" => m.start_download(a.track),
            _ => vec![],
        };
        drop(effects);
        let titles = |tracks: &[Track]| tracks.iter().map(|t| t.title.clone()).collect::<Vec<_>>();
        let downloads = m
            .downloads
            .iter()
            .map(|(id, d)| {
                (
                    id.to_string(),
                    json!({"status":d.status,"done":d.done,"path":d.path}),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        out.push(json!({"state":match m.state{State::Search=>0,State::Searching=>1,State::Results=>2,State::Loading=>3,State::Playing=>4},"source":m.source,"current":m.current.as_ref().map(|t|t.title.as_str()).unwrap_or(""),"queue":titles(&m.queue),"tracks":titles(&m.tracks),"lastQuery":m.last_query,"resultPage":m.result_page,"localPage":m.local_page,"folders":m.show_folders,"searchInput":m.search.value(),"selectionInput":m.selection.value(),"historyPos":m.history_pos,"history":m.history,"status":m.status,"statusError":m.status_error,"paused":m.paused,"volume":m.volume,"bass":m.bass,"pending":m.bass_pending,"searchID":m.search_id,"playerID":m.player_req,"searchTask":m.search_task.is_some(),"playerTask":m.player_task.is_some(),"pos":m.pos,"duration":m.duration,"downloads":downloads}));
    }
    m.cancel_operations();
    m.root.cancel();
    fn numbers(v: &mut Value) {
        match v {
            Value::Number(n) => {
                if n.is_f64()
                    && let Some(f) = n.as_f64()
                    && f.fract() == 0.0
                    && f.abs() < 9007199254740992.0
                {
                    *v = json!(f as i64);
                }
            }
            Value::Array(a) => a.iter_mut().for_each(numbers),
            Value::Object(m) => m.values_mut().for_each(numbers),
            _ => {}
        }
    }
    let mut value = json!(out);
    numbers(&mut value);
    serde_json::to_string(&value)
        .map(|s| {
            s.replace('&', "\\u0026")
                .replace('<', "\\u003c")
                .replace('>', "\\u003e")
                .replace('\u{2028}', "\\u2028")
                .replace('\u{2029}', "\\u2029")
        })
        .map_err(|e| e.to_string())
}
