use super::persist::{self, Error, GoObject, GoSeed};
use serde::Serialize;
use serde::de::{IgnoredAny, MapAccess};
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct MusicSyncConfig {
    pub api_url: String,
    pub token: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub protection_bypass: String,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Config {
    pub music_sync: MusicSyncConfig,
    pub local_dir: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<i64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub download_format: String,
}
impl GoObject for MusicSyncConfig {
    fn read_field<'de, A: MapAccess<'de>>(
        &mut self,
        key: &str,
        map: &mut A,
    ) -> Result<(), A::Error> {
        let field = match key {
            "api_url" => &mut self.api_url,
            "token" => &mut self.token,
            "protection_bypass" => &mut self.protection_bypass,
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
impl GoObject for Config {
    fn read_field<'de, A: MapAccess<'de>>(
        &mut self,
        key: &str,
        map: &mut A,
    ) -> Result<(), A::Error> {
        match key {
            "music_sync" => map.next_value_seed(GoSeed(&mut self.music_sync))?,
            "volume" => self.volume = map.next_value()?,
            "local_dir" | "download_format" => {
                let field = if key == "local_dir" {
                    &mut self.local_dir
                } else {
                    &mut self.download_format
                };
                if let Some(value) = map.next_value::<Option<String>>()? {
                    *field = value;
                }
            }
            _ => {
                let _ = map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}
persist::go_deserialize!(Config);
persist::go_deserialize!(MusicSyncConfig);

#[derive(Clone, Debug)]
pub struct Paths {
    pub config: PathBuf,
    pub search_history: PathBuf,
    pub play_history: PathBuf,
    pub legacy_search: PathBuf,
    pub legacy_play: PathBuf,
    pub read_legacy: bool,
}

// filepath.Join cleans dots lexically before accessing any symlinks.
pub fn clean_path(path: PathBuf) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir if out.file_name().is_some_and(|name| name != "..") => {
                out.pop();
            }
            Component::ParentDir if out.has_root() => {}
            component => out.push(component.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}
impl Paths {
    pub fn from_roots(home: &Path, xdg_config: Option<&str>, xdg_data: Option<&str>) -> Self {
        let config = xdg_config
            .filter(|p| Path::new(p).is_absolute())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        let data_value = xdg_data.unwrap_or_default().trim();
        let data = if Path::new(data_value).is_absolute() {
            PathBuf::from(data_value)
        } else {
            home.join(".local/share")
        };
        Self {
            config: clean_path(config.join("music/config.json")),
            search_history: clean_path(data.join("music/search_history.json")),
            play_history: clean_path(data.join("music/play_history.json")),
            legacy_search: clean_path(home.join(".local/share/ytmusic/history.json")),
            legacy_play: clean_path(home.join(".local/share/ytmusic/play_history.json")),
            read_legacy: data_value.is_empty(),
        }
    }
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| !p.to_string_lossy().trim().is_empty())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        Self::from_roots(
            &home,
            std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
            std::env::var("XDG_DATA_HOME").ok().as_deref(),
        )
    }
}

pub fn validate_music_sync(cfg: &MusicSyncConfig) -> Result<(), Error> {
    if cfg.protection_bypass.contains(['\r', '\n']) || cfg.protection_bypass.len() > 4096 {
        return Err(Error::Validation(
            "credencial da proteção Vercel inválida".into(),
        ));
    }
    if cfg.api_url.is_empty() && cfg.token.is_empty() {
        return Ok(());
    }
    let invalid = || Error::Validation("music_sync.api_url deve ser a origem HTTPS da API".into());
    if cfg
        .api_url
        .bytes()
        .any(|b| b.is_ascii_control() || b == b' ')
    {
        return Err(invalid());
    }
    let url = url::Url::parse(&cfg.api_url).map_err(|_| invalid())?;
    let authority = cfg
        .api_url
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default())
        .unwrap_or_default();
    let raw_host = authority.split(':').next().unwrap_or_default();
    let path = percent_encoding::percent_decode_str(
        cfg.api_url
            .split_once("://")
            .map(|(_, rest)| &rest[authority.len()..])
            .unwrap_or_default()
            .split(['?', '#'])
            .next()
            .unwrap_or_default(),
    )
    .decode_utf8()
    .map_err(|_| invalid())?;
    if authority.is_empty()
        || url.host_str().is_none()
        || authority.contains('@')
        || url.query().is_some_and(|q| !q.is_empty())
        || url.fragment().is_some_and(|f| !f.is_empty())
        || (!path.is_empty() && path != "/")
        || (url.scheme() != "https"
            && !(url.scheme() == "http" && matches!(raw_host, "localhost" | "127.0.0.1")))
    {
        return Err(invalid());
    }
    if cfg.token.len() != 64 || !cfg.token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Validation("token de sincronização inválido".into()));
    }
    Ok(())
}

pub fn load_config(paths: &Paths) -> Result<Config, Error> {
    let mut cfg = match persist::read_json_file::<Config>(&paths.config, 1 << 20) {
        Ok(cfg) => cfg,
        Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Config::default());
        }
        Err(e) => return Err(Error::InvalidConfig(Box::new(e))),
    };
    cfg.local_dir = cfg.local_dir.trim().into();
    if cfg.volume.is_some_and(|v| !(0..=150).contains(&v)) {
        return Err(Error::Validation("volume fora do intervalo 0–150".into()));
    }
    if !matches!(cfg.download_format.as_str(), "" | "mp3" | "original") {
        return Err(Error::Validation(
            "formato de download deve ser mp3 ou original".into(),
        ));
    }
    validate_music_sync(&cfg.music_sync)?;
    Ok(cfg)
}
pub fn save_config(paths: &Paths, cfg: &Config) -> Result<(), Error> {
    let mut cfg = cfg.clone();
    cfg.local_dir = cfg.local_dir.trim().into();
    persist::with_file_lock(&paths.config, || {
        persist::write_json_atomic(&paths.config, &cfg, 0o600)
    })
}
