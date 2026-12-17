use music_storage::port::{
    config::{self, MusicSyncConfig, Paths},
    history::{SOURCE_LOCAL, Track},
};
use serde::{Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    io::{self, Read},
    time::Duration,
};
pub use time::OffsetDateTime as Timestamp;
use time::format_description::well_known::Rfc3339;
const ZERO: Timestamp = time::macros::datetime!(0001-01-01 0:00 UTC);
#[derive(Debug)]
pub enum Error {
    Storage(music_storage::port::persist::Error),
    Entropy(String),
    Message(String),
    Json(String),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Storage(e) => e.fmt(f),
            Self::Entropy(e) | Self::Message(e) | Self::Json(e) => f.write_str(e),
        }
    }
}
impl std::error::Error for Error {}
impl From<music_storage::port::persist::Error> for Error {
    fn from(e: music_storage::port::persist::Error) -> Self {
        Self::Storage(e)
    }
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
pub fn random_token() -> Result<String, Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|e| Error::Entropy(e.to_string()))?;
    Ok(hex(&bytes))
}
fn timestamp<S: Serializer>(value: &Timestamp, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&value.format(&Rfc3339).map_err(serde::ser::Error::custom)?)
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicEvent {
    pub session_id: String,
    pub sequence: i64,
    #[serde(serialize_with = "timestamp")]
    pub observed_at: Timestamp,
    pub title: String,
    pub artist: String,
    pub cover: String,
    pub url: String,
    pub playing: bool,
    pub listened_seconds: f64,
}
impl Default for MusicEvent {
    fn default() -> Self {
        Self {
            session_id: String::new(),
            sequence: 0,
            observed_at: ZERO,
            title: String::new(),
            artist: String::new(),
            cover: String::new(),
            url: String::new(),
            playing: false,
            listened_seconds: 0.0,
        }
    }
}
impl MusicEvent {
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        if !self.listened_seconds.is_finite() {
            return Err(Error::Json(format!(
                "json: unsupported value: {}",
                if self.listened_seconds.is_nan() {
                    "NaN"
                } else if self.listened_seconds.is_sign_negative() {
                    "-Inf"
                } else {
                    "+Inf"
                }
            )));
        }
        serde_json::to_string(self)
            .map(|s| escape_html_json(s).into_bytes())
            .map_err(|e| Error::Json(e.to_string()))
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicState {
    pub event: MusicEvent,
    pub player_id: u64,
    #[serde(serialize_with = "timestamp")]
    pub last_poll: Timestamp,
    pub last_pos: f64,
    pub last_playing: bool,
    #[serde(serialize_with = "timestamp")]
    pub last_sent: Timestamp,
}
impl Default for MusicState {
    fn default() -> Self {
        Self {
            event: MusicEvent::default(),
            player_id: 0,
            last_poll: ZERO,
            last_pos: 0.0,
            last_playing: false,
            last_sent: ZERO,
        }
    }
}
#[derive(Clone, Copy)]
pub struct ActivePlayer<'a> {
    pub id: u64,
    pub track: &'a Track,
}
#[derive(Clone, Copy, Default)]
pub struct Playback<'a> {
    pub player: Option<ActivePlayer<'a>>,
    pub paused: bool,
    pub position: f64,
}
#[derive(Clone, Copy)]
pub enum UpdateKind {
    Other,
    Status { session_id: u64, failed: bool },
    SyncDone,
}
pub fn listened_delta(previous: f64, position: f64, elapsed: f64, playing: bool) -> f64 {
    let delta = position - previous;
    if !delta.is_finite()
        || !elapsed.is_finite()
        || !playing
        || elapsed <= 0.0
        || elapsed > 5.0
        || delta < 0.0
        || delta > elapsed + 1.0
    {
        return 0.0;
    }
    delta.min(elapsed)
}
fn seconds_between(now: Timestamp, previous: Timestamp) -> f64 {
    // Go Duration.Seconds splits seconds/remainder before conversion; nanoseconds/f64 can round differently.
    let nanos = (now - previous)
        .whole_nanoseconds()
        .clamp(i64::MIN as i128, i64::MAX as i128);
    (nanos / 1_000_000_000) as f64 + (nanos % 1_000_000_000) as f64 / 1_000_000_000.0
}
fn public_cover(cover: &str) -> String {
    if cover.bytes().any(|b| b.is_ascii_control()) {
        return String::new();
    }
    let bytes = cover.as_bytes();
    if bytes.iter().enumerate().any(|(i, &b)| {
        b == b'%'
            && (i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit())
    }) {
        return String::new();
    }
    let authority = cover
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default())
        .unwrap_or_default();
    if authority.is_empty() || authority.contains('\\') {
        return String::new();
    }
    match url::Url::parse(cover) {
        Ok(u)
            if u.scheme() == "https"
                && u.host_str().is_some()
                && cover
                    .get(..8)
                    .is_some_and(|p| p.eq_ignore_ascii_case("https://")) =>
        {
            cover.into()
        }
        _ => String::new(),
    }
}
impl MusicState {
    pub fn observe(
        &mut self,
        cfg: &MusicSyncConfig,
        playback: Playback<'_>,
        kind: UpdateKind,
        now: Timestamp,
    ) -> Result<Option<MusicEvent>, Error> {
        self.observe_with_token(cfg, playback, kind, now, random_token)
    }
    pub fn observe_with_token(
        &mut self,
        cfg: &MusicSyncConfig,
        playback: Playback<'_>,
        kind: UpdateKind,
        now: Timestamp,
        token: impl FnOnce() -> Result<String, Error>,
    ) -> Result<Option<MusicEvent>, Error> {
        if cfg.api_url.is_empty() || matches!(kind, UpdateKind::SyncDone) {
            return Ok(None);
        }
        if let Some(player) = playback.player
            && player.id != self.player_id
        {
            let id = token()
                .map_err(|_| Error::Message("não foi possível iniciar sincronização".into()))?;
            *self = Self {
                player_id: player.id,
                event: MusicEvent {
                    session_id: id,
                    title: player.track.title.clone(),
                    artist: player.track.artist.clone(),
                    cover: public_cover(&player.track.cover),
                    url: if player.track.source == SOURCE_LOCAL {
                        String::new()
                    } else {
                        player.track.url.clone()
                    },
                    ..MusicEvent::default()
                },
                last_poll: now,
                last_playing: true,
                ..Self::default()
            };
        }
        if self.event.session_id.is_empty() {
            return Ok(None);
        }
        let playing = playback.player.is_some() && !playback.paused;
        if let UpdateKind::Status {
            session_id,
            failed: false,
        } = kind
            && playback.player.is_some_and(|p| p.id == session_id)
        {
            self.event.listened_seconds += listened_delta(
                self.last_pos,
                playback.position,
                seconds_between(now, self.last_poll),
                self.last_playing && playing,
            );
            self.last_pos = playback.position;
            self.last_poll = now;
        }
        if playing != self.last_playing {
            self.last_poll = now;
            self.last_pos = playback.position;
        }
        let changed = playing != self.last_playing;
        self.last_playing = playing;
        if self.last_sent == ZERO
            || changed
            || (playback.player.is_some()
                && (now - self.last_sent).whole_nanoseconds() >= 15_000_000_000)
        {
            self.event.sequence = self.event.sequence.wrapping_add(1);
            self.event.playing = playing;
            self.event.observed_at = now;
            self.last_sent = now;
            return Ok(Some(self.event.clone()));
        }
        Ok(None)
    }
    pub fn shutdown_event(&mut self, now: Timestamp) -> Option<MusicEvent> {
        if self.event.session_id.is_empty() {
            return None;
        }
        self.event.sequence = self.event.sequence.wrapping_add(1);
        self.event.playing = false;
        self.event.observed_at = now;
        Some(self.event.clone())
    }
}
pub struct SetupResult {
    pub message: String,
    pub token_sha256: String,
}
pub fn configure(paths: &Paths, origin: &str) -> Result<SetupResult, Error> {
    configure_with_token(paths, origin, random_token)
}
pub fn configure_with_token(
    paths: &Paths,
    origin: &str,
    token: impl FnOnce() -> Result<String, Error>,
) -> Result<SetupResult, Error> {
    let mut cfg = config::load_config(paths)?;
    if cfg.music_sync.token.is_empty() {
        cfg.music_sync.token = token()?;
    }
    cfg.music_sync.api_url = origin.trim_end_matches('/').into();
    config::validate_music_sync(&cfg.music_sync)?;
    config::save_config(paths, &cfg)?;
    let digest = hex(&Sha256::digest(cfg.music_sync.token.as_bytes()));
    Ok(SetupResult {
        message: format!(
            "Token salvo em {} (permissão 0600).\nConfigure na Vercel da API e faça o redeploy:\nMUSIC_DEVICE_TOKEN_SHA256={digest}\n",
            paths.config.display()
        ),
        token_sha256: digest,
    })
}
/// Blocking request: invoke on a worker, like the original Bubble Tea command.
pub fn send_event(cfg: &MusicSyncConfig, event: &MusicEvent) -> Result<(), Error> {
    send_with_timeout(cfg, event, Duration::from_secs(9))
}
pub fn send_with_timeout(
    cfg: &MusicSyncConfig,
    event: &MusicEvent,
    timeout: Duration,
) -> Result<(), Error> {
    if cfg.api_url.is_empty() {
        return Ok(());
    }
    let data = event.encode()?;
    let endpoint = format!("{}/v1/music/events", cfg.api_url.trim_end_matches('/'));
    let unavailable = || Error::Message("API de música indisponível".into());
    let address = request_address(&endpoint)?;
    let proxy = super::proxy::Settings::from_env()
        .select(&endpoint)
        .map_err(Error::Message)?;
    let proxy = proxy.map(|p| {
        if let Some(rest) = p.strip_prefix("socks5://") {
            format!("socks5h://{rest}")
        } else {
            p
        }
    });
    let proxy = proxy
        .as_deref()
        .map(ureq::Proxy::new)
        .transpose()
        .map_err(|_| unavailable())?;
    let config = ureq::Agent::config_builder()
        .proxy(proxy)
        .timeout_global(Some(timeout))
        .max_redirects(0)
        .http_status_as_error(false)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build();
    let agent: ureq::Agent = config.into();
    let mut auth = ureq::http::HeaderValue::from_bytes(format!("Bearer {}", cfg.token).as_bytes())
        .map_err(|_| unavailable())?;
    auth.set_sensitive(true);
    let mut request = agent
        .post(address)
        .header("Content-Type", "application/json")
        .header("Authorization", auth);
    if !cfg.protection_bypass.is_empty() {
        let mut bypass = ureq::http::HeaderValue::from_bytes(cfg.protection_bypass.as_bytes())
            .map_err(|_| unavailable())?;
        bypass.set_sensitive(true);
        request = request.header("x-vercel-protection-bypass", bypass);
    }
    let mut response = request.send(data).map_err(|_| unavailable())?;
    let status = response.status().as_u16();
    // The Go client ignores errors while discarding the bounded response, including timeouts.
    let _ = io::copy(
        &mut response.body_mut().as_reader().take(8192),
        &mut io::sink(),
    );
    if status != 200 {
        return Err(Error::Message(format!(
            "sincronização de música: HTTP {status}"
        )));
    }
    Ok(())
}

pub(crate) fn escape_html_json(text: String) -> String {
    text.replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

fn request_address(endpoint: &str) -> Result<ureq::http::Uri, Error> {
    // Go's HTTP transport resolves international hostnames as IDNA; URI requires ASCII.
    let international = url::Url::parse(endpoint)
        .ok()
        .filter(|_| !endpoint.is_ascii());
    international
        .as_ref()
        .map_or(endpoint, |u| u.as_str())
        .parse()
        .map_err(|_| Error::Message("endereço de sincronização inválido".into()))
}
#[cfg(test)]
mod tests {
    #[test]
    fn international_origin_preserves_event_route() -> Result<(), Box<dyn std::error::Error>> {
        let uri = super::request_address("https://música.example/v1/music/events")?;
        assert_eq!(uri.host(), Some("xn--msica-7ua.example"));
        assert_eq!(uri.path(), "/v1/music/events");
        Ok(())
    }
}
