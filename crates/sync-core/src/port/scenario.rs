use super::music_sync::{
    self as sync, ActivePlayer, Error, MusicEvent, MusicState, Playback, Timestamp, UpdateKind,
};
use music_storage::port::{
    config::{self, MusicSyncConfig, Paths},
    history::Track,
    persist,
};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use time::format_description::well_known::Rfc3339;
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Step {
    at: i64,
    #[serde(rename = "PlayerID")]
    player_id: u64,
    track: Track,
    paused: bool,
    pos: f64,
    kind: String,
    #[serde(rename = "PollID")]
    poll_id: u64,
    poll_error: bool,
    token_error: bool,
    disabled: bool,
    shutdown: bool,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Scenario {
    op: String,
    target: String,
    #[serde(rename = "HTTPProxy")]
    http_proxy: String,
    #[serde(rename = "HTTPSProxy")]
    https_proxy: String,
    no_proxy: String,
    #[serde(rename = "CGI")]
    cgi: bool,
    before: String,
    after: String,
    elapsed: String,
    playing: bool,
    steps: Vec<Step>,
    status: u16,
    bypass: String,
    #[serde(rename = "APIURL")]
    api_url: String,
    token: String,
    event: Value,
    #[serde(deserialize_with = "present")]
    config: Option<Value>,
    setup: Vec<String>,
    token_error: bool,
}
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}
fn error_value(error: Option<&Error>) -> Value {
    match error {
        None => Value::Null,
        Some(Error::Entropy(_)) => json!("entropy"),
        Some(Error::Storage(persist::Error::InvalidConfig(_))) => json!("invalid config"),
        Some(Error::Storage(persist::Error::Io(_))) => json!("io"),
        Some(e) => json!(e.to_string()),
    }
}
fn event_value(input: &Value) -> Result<MusicEvent, String> {
    let mut event = MusicEvent::default();
    let text = |name: &str| input[name].as_str().unwrap_or_default().to_owned();
    event.session_id = text("sessionId");
    event.sequence = input["sequence"].as_i64().unwrap_or_default();
    event.title = text("title");
    event.artist = text("artist");
    event.cover = text("cover");
    event.url = text("url");
    event.playing = input["playing"].as_bool().unwrap_or_default();
    event.listened_seconds = input["listenedSeconds"].as_f64().unwrap_or_default();
    if let Some(t) = input["observedAt"].as_str() {
        event.observed_at = Timestamp::parse(t, &Rfc3339).map_err(|_| "entrada inválida")?;
    }
    Ok(event)
}
fn float(text: &str) -> f64 {
    match text {
        "nan" => f64::NAN,
        "inf" => f64::INFINITY,
        "-inf" => f64::NEG_INFINITY,
        _ => text.parse().unwrap_or(0.0),
    }
}
pub(super) fn run(input: &str) -> Result<String, String> {
    let s: Scenario = serde_json::from_str(input).map_err(|_| "entrada inválida")?;
    let value = match s.op.as_str() {
        "proxy" => {
            let settings = super::proxy::Settings {
                http: s.http_proxy,
                https: s.https_proxy,
                no_proxy: s.no_proxy,
                cgi: s.cgi,
            };
            match settings.select(&s.target) {
                Ok(p) => json!({"used":p.is_some(),"error":null}),
                Err(e) => json!({"used":false,"error":e}),
            }
        }
        "delta" => json!(sync::listened_delta(
            float(&s.before),
            float(&s.after),
            float(&s.elapsed),
            s.playing
        )),
        "validate" => {
            let cfg = MusicSyncConfig {
                api_url: s.api_url,
                token: s.token,
                protection_bypass: s.bypass,
            };
            error_value(
                config::validate_music_sync(&cfg)
                    .err()
                    .map(Error::Storage)
                    .as_ref(),
            )
        }
        "token" => {
            let token = sync::random_token().map_err(|e| e.to_string())?;
            json!({"length":token.len(),"hex":token.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)),"error":null})
        }
        "disabled" => error_value(
            sync::send_event(&MusicSyncConfig::default(), &event_value(&s.event)?)
                .err()
                .as_ref(),
        ),
        "state" => {
            let mut state = MusicState::default();
            let mut out = Vec::new();
            let mut last_player = 0;
            let mut session = 0_u64;
            let mut status = String::new();
            let mut status_error = false;
            for step in s.steps {
                let now = Timestamp::from_unix_timestamp(1700000000).map_err(|e| e.to_string())?
                    + time::Duration::nanoseconds(step.at);
                if step.player_id != 0 && last_player != step.player_id {
                    session += 1;
                }
                last_player = step.player_id;
                let cfg = MusicSyncConfig {
                    api_url: if step.disabled {
                        String::new()
                    } else {
                        "https://example.com".into()
                    },
                    ..MusicSyncConfig::default()
                };
                let player = (step.player_id != 0).then_some(ActivePlayer {
                    id: step.player_id,
                    track: &step.track,
                });
                let kind = match step.kind.as_str() {
                    "status" => UpdateKind::Status {
                        session_id: step.poll_id,
                        failed: step.poll_error,
                    },
                    "done" => UpdateKind::SyncDone,
                    _ => UpdateKind::Other,
                };
                if step.kind == "done" {
                    status = "API de música indisponível".into();
                    status_error = true;
                }
                let result = if step.shutdown {
                    Ok(state.shutdown_event(now))
                } else {
                    state.observe_with_token(
                        &cfg,
                        Playback {
                            player,
                            paused: step.paused,
                            position: step.pos,
                        },
                        kind,
                        now,
                        || {
                            if step.token_error {
                                Err(Error::Entropy("entropy unavailable".into()))
                            } else {
                                Ok(format!("{session:064x}"))
                            }
                        },
                    )
                };
                let sent = match result {
                    Ok(event) => event.is_some(),
                    Err(e) => {
                        status = e.to_string();
                        status_error = true;
                        false
                    }
                };
                out.push(
                    json!({"state":state,"sent":sent,"status":status,"statusError":status_error}),
                );
            }
            json!(out)
        }
        "http" => http_case(s.status, &s.bypass, &event_value(&s.event)?)?,
        "setup" => {
            let root = tempfile::tempdir().map_err(|e| e.to_string())?;
            let mut paths = Paths::from_roots(root.path(), None, None);
            paths.config = root.path().join("config.json");
            if let Some(cfg) = s.config {
                fs::write(
                    &paths.config,
                    serde_json::to_vec(&cfg).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?;
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&paths.config, fs::Permissions::from_mode(0o600))
                    .map_err(|e| e.to_string())?;
            }
            let mut out = Vec::new();
            for origin in s.setup {
                let result = sync::configure_with_token(&paths, &origin, || {
                    if s.token_error {
                        Err(Error::Entropy("entropy unavailable".into()))
                    } else {
                        Ok("b".repeat(64))
                    }
                });
                let output = result
                    .as_ref()
                    .map(|r| {
                        r.message
                            .replace(&paths.config.to_string_lossy().to_string(), "$CONFIG")
                    })
                    .unwrap_or_default();
                let cfg = fs::read(&paths.config)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                    .unwrap_or(Value::Null);
                use std::os::unix::fs::PermissionsExt;
                let permission = fs::metadata(&paths.config)
                    .map(|m| m.permissions().mode() & 0o777)
                    .unwrap_or(0);
                out.push(json!({"error":error_value(result.err().as_ref()),"config":cfg,"permission":permission,"output":output}));
            }
            json!(out)
        }
        _ => return Err("operação desconhecida".into()),
    };
    canonical(value)
}
fn canonical(mut value: Value) -> Result<String, String> {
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
    numbers(&mut value);
    serde_json::to_string(&value)
        .map(sync::escape_html_json)
        .map_err(|e| e.to_string())
}
fn http_case(code: u16, bypass: &str, event: &MusicEvent) -> Result<Value, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let address = listener.local_addr().map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let halt = stop.clone();
    let worker = thread::spawn(move || -> Result<(Vec<Value>, u64), String> {
        let mut requests = Vec::new();
        let mut redirected = 0;
        while !halt.load(Ordering::SeqCst) {
            let (conn, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(1));
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            };
            conn.set_read_timeout(Some(Duration::from_secs(2)))
                .map_err(|e| e.to_string())?;
            let mut reader = BufReader::new(conn);
            let mut line = String::new();
            reader.read_line(&mut line).map_err(|e| e.to_string())?;
            let mut words = line.split_whitespace();
            let method = words.next().unwrap_or("").to_owned();
            let path = words.next().unwrap_or("").to_owned();
            let mut headers = std::collections::HashMap::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).map_err(|e| e.to_string())?;
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some((key, value)) = line.split_once(':') {
                    headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
                }
            }
            let size = headers
                .get("content-length")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            if size > 1 << 20 {
                return Err("fixture request too big".into());
            }
            let mut body = vec![0; size];
            reader.read_exact(&mut body).map_err(|e| e.to_string())?;
            let data = serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null);
            let status = if path == "/redirected" {
                redirected += 1;
                200
            } else {
                requests.push(json!({"method":method,"path":path,"auth":headers.get("authorization").cloned().unwrap_or_default(),"bypass":headers.get("x-vercel-protection-bypass").cloned().unwrap_or_default(),"contentType":headers.get("content-type").cloned().unwrap_or_default(),"event":data}));
                if code == 0 { 200 } else { code }
            };
            let location = if (300..400).contains(&status) {
                format!("Location: http://{address}/redirected\r\n")
            } else {
                String::new()
            };
            let response = format!(
                "HTTP/1.1 {status} Result\r\n{location}Content-Length: 9000\r\nConnection: close\r\n\r\n{}",
                "x".repeat(9000)
            );
            let _ = reader.get_mut().write_all(response.as_bytes());
        }
        Ok((requests, redirected))
    });
    let cfg = MusicSyncConfig {
        api_url: format!("http://{address}///"),
        token: "a".repeat(64),
        protection_bypass: bypass.into(),
    };
    let error = sync::send_event(&cfg, event).err();
    stop.store(true, Ordering::SeqCst);
    let (requests, redirected) = worker.join().map_err(|_| "fixture thread failed")??;
    Ok(json!({"error":error_value(error.as_ref()),"requests":requests,"redirected":redirected}))
}
