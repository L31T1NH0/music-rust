use serde::de::{DeserializeOwned, DeserializeSeed, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Json(String),
    Format(String),
    Validation(String),
    InvalidConfig(Box<Error>),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => e.fmt(f),
            Self::Json(e) | Self::Format(e) | Self::Validation(e) => f.write_str(e),
            Self::InvalidConfig(e) => write!(f, "arquivo inválido: {e}"),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e.to_string())
    }
}

pub fn private_directories(path: &Path) -> Result<(), Error> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    Ok(())
}
fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

pub fn with_file_lock<T>(
    path: &Path,
    operation: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    private_directories(parent(path))?;
    let mut lock_path = path.as_os_str().to_os_string();
    lock_path.push(".lock");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(lock_path)?;
    lock.lock()?;
    // The handle remains live across the entire read/merge/replace transaction.
    let result = operation();
    drop(lock);
    result
}

pub fn write_json_atomic<T: Serialize + ?Sized>(
    path: &Path,
    value: &T,
    mode: u32,
) -> Result<(), Error> {
    let dir = parent(path);
    private_directories(dir)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut temp = tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .suffix(".tmp")
        .tempfile_in(dir)?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    serde_json::to_writer_pretty(&mut temp, value)?;
    temp.write_all(b"\n")?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| Error::Io(e.error))?;
    if let Ok(directory) = File::open(dir) {
        let _ = directory.sync_all();
    }
    Ok(())
}

// Go JSON repairs each invalid UTF-8 byte and isolated UTF-16 surrogate.
// Keep valid surrogate pairs and escaped backslashes intact.
fn compatible_json(bytes: &[u8]) -> String {
    let mut repaired = String::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                repaired.push_str(text);
                break;
            }
            Err(e) => {
                let (valid, invalid) = rest.split_at(e.valid_up_to());
                if let Ok(text) = std::str::from_utf8(valid) {
                    repaired.push_str(text);
                }
                let bad = e.error_len().unwrap_or(invalid.len());
                repaired.extend(std::iter::repeat_n('\u{fffd}', bad));
                rest = &invalid[bad..];
            }
        }
    }
    let bytes = repaired.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut inside = false;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            inside = !inside;
        }
        if inside && bytes[i] == b'\\' {
            let code = bytes
                .get(i + 2..i + 6)
                .filter(|_| bytes.get(i + 1) == Some(&b'u'))
                .and_then(|b| std::str::from_utf8(b).ok())
                .and_then(|s| u16::from_str_radix(s, 16).ok());
            if let Some(code) = code {
                if (0xd800..=0xdbff).contains(&code) {
                    let low = bytes
                        .get(i + 8..i + 12)
                        .filter(|_| bytes.get(i + 6..i + 8) == Some(b"\\u"))
                        .and_then(|b| std::str::from_utf8(b).ok())
                        .and_then(|s| u16::from_str_radix(s, 16).ok());
                    if low.is_some_and(|c| (0xdc00..=0xdfff).contains(&c)) {
                        out.extend_from_slice(&bytes[i..i + 12]);
                        i += 12;
                        continue;
                    }
                }
                if (0xd800..=0xdfff).contains(&code) {
                    out.extend_from_slice(b"\\ufffd");
                    i += 6;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
            if i < bytes.len() {
                out.push(bytes[i]);
                i += 1;
            }
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    // Only ASCII escape sequences changed; UTF-8 validity is preserved.
    String::from_utf8_lossy(&out).into_owned()
}

pub fn parse_json<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    Ok(serde_json::from_str(&compatible_json(bytes))?)
}

pub fn read_json_file<T: DeserializeOwned>(path: &Path, max_bytes: u64) -> Result<T, Error> {
    let file = File::open(path)?;
    if file.metadata()?.len() > max_bytes {
        return Err(Error::Format(format!(
            "arquivo excede o limite de {max_bytes} bytes"
        )));
    }
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    let text = compatible_json(&bytes);
    let mut stream = serde_json::Deserializer::from_str(&text).into_iter::<T>();
    let value = stream.next().ok_or_else(|| Error::Json("EOF".into()))??;
    let remaining = &text[stream.byte_offset()..];
    if remaining
        .bytes()
        .all(|b| matches!(b, b' ' | b'\n' | b'\r' | b'\t'))
    {
        return Ok(value);
    }
    let mut second = serde_json::Deserializer::from_str(remaining);
    serde_json::Value::deserialize(&mut second)?;
    Err(Error::Format("dados extras após o JSON".into()))
}

// Go struct decoding accepts null, case-folded names and repeated nested structs.
// Deserialize directly from the stream so duplicate keys are never discarded.
pub(crate) trait GoObject: Default {
    fn read_field<'de, A: MapAccess<'de>>(
        &mut self,
        key: &str,
        map: &mut A,
    ) -> Result<(), A::Error>;
}
pub(crate) struct GoSeed<'a, T>(pub &'a mut T);
impl<'de, T: GoObject> DeserializeSeed<'de> for GoSeed<'_, T> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        struct ObjectVisitor<'a, T>(&'a mut T);
        impl<'de, T: GoObject> Visitor<'de> for ObjectVisitor<'_, T> {
            type Value = ();
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("um objeto JSON")
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<(), E> {
                Ok(())
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
                while let Some(key) = map.next_key::<String>()? {
                    let key: String = key
                        .chars()
                        .map(|c| match c {
                            '\u{212a}' => 'k',
                            '\u{017f}' => 's',
                            c => c.to_ascii_lowercase(),
                        })
                        .collect();
                    self.0.read_field(&key, &mut map)?;
                }
                Ok(())
            }
        }
        d.deserialize_any(ObjectVisitor(self.0))
    }
}
macro_rules! go_deserialize {
    ($type:ty) => {
        impl<'de> serde::Deserialize<'de> for $type {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let mut value = Self::default();
                serde::de::DeserializeSeed::deserialize(
                    crate::port::persist::GoSeed(&mut value),
                    d,
                )?;
                Ok(value)
            }
        }
    };
}
pub(crate) use go_deserialize;
