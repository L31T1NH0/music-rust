use super::{Track, task::TaskControl};
use nix::{
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs,
    io::{self, BufRead, BufReader, Write},
    os::unix::{net::UnixStream, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
pub const BASS_FILTER: &str = "@music-bass:lavfi=[bass=g=5:f=110:t=q:w=0.7]";
pub const POLL_INTERVAL: Duration = Duration::from_millis(250);
pub fn bass_command(enabled: bool) -> Vec<Value> {
    if enabled {
        vec![json!("af"), json!("add"), json!(BASS_FILTER)]
    } else {
        vec![json!("af"), json!("remove"), json!("@music-bass")]
    }
}
#[derive(Debug, Default, Deserialize)]
pub struct Response {
    #[serde(default)]
    #[serde(deserialize_with = "present")]
    pub data: Option<Value>,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub request_id: u64,
}
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}
type Exit = Result<ExitStatus, String>;
struct Shared {
    ipc: Mutex<Option<BufReader<UnixStream>>>,
    exit: Mutex<Option<Exit>>,
    done: Condvar,
    request_id: AtomicU64,
}
/// Clones share one IPC connection and one reaper. Last session owner stops mpv.
#[derive(Clone)]
pub struct Session(Arc<SessionInner>);
struct SessionInner {
    id: u64,
    track: Track,
    pid: i32,
    socket_path: PathBuf,
    shared: Arc<Shared>,
    stop: Mutex<()>,
}
impl Drop for SessionInner {
    fn drop(&mut self) {
        self.stop_process(Duration::from_secs(2));
    }
}
impl SessionInner {
    fn signal(&self, signal: Signal) {
        let _ = killpg(Pid::from_raw(self.pid), signal);
    }
    fn stop_process(&self, timeout: Duration) {
        let _stop = self.stop.lock().unwrap_or_else(|e| e.into_inner());
        let exit = self.shared.exit.lock().unwrap_or_else(|e| e.into_inner());
        if exit.is_some() {
            return;
        }
        // Holding exit through signal prevents the reaper from publishing/releasing this pid.
        self.signal(Signal::SIGINT);
        let (exit, _) = self
            .shared
            .done
            .wait_timeout_while(exit, timeout, |s| s.is_none())
            .unwrap_or_else(|e| e.into_inner());
        if exit.is_none() {
            self.signal(Signal::SIGKILL);
        }
        drop(
            self.shared
                .done
                .wait_while(exit, |s| s.is_none())
                .unwrap_or_else(|e| e.into_inner()),
        );
    }
}
impl Session {
    /// Child must already be leader of its own process group.
    pub fn from_child(
        id: u64,
        track: Track,
        mut child: Child,
        socket_dir: tempfile::TempDir,
    ) -> io::Result<Self> {
        let pid = match i32::try_from(child.id()) {
            Ok(pid) => pid,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::other("pid inválido"));
            }
        };
        let socket_path = socket_dir.path().join("ipc.sock");
        let shared = Arc::new(Shared {
            ipc: Mutex::new(None),
            exit: Mutex::new(None),
            done: Condvar::new(),
            request_id: AtomicU64::new(0),
        });
        let worker = shared.clone();
        // The thread is the only owner of Child::wait. It doesn't own SessionInner.
        thread::spawn(move || {
            let result = child.wait().map_err(|e| e.to_string());
            *worker.ipc.lock().unwrap_or_else(|e| e.into_inner()) = None;
            drop(socket_dir);
            *worker.exit.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
            worker.done.notify_all();
        });
        Ok(Self(Arc::new(SessionInner {
            id,
            track,
            pid,
            socket_path,
            shared,
            stop: Mutex::new(()),
        })))
    }
    pub fn id(&self) -> u64 {
        self.0.id
    }
    pub fn track(&self) -> &Track {
        &self.0.track
    }
    pub fn socket_path(&self) -> &Path {
        &self.0.socket_path
    }
    pub fn request_count(&self) -> u64 {
        self.0.shared.request_id.load(Ordering::SeqCst)
    }
    pub fn is_done(&self) -> bool {
        self.0
            .shared
            .exit
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }
    pub fn wait(&self) -> Result<(), String> {
        let exit = self.0.shared.exit.lock().unwrap_or_else(|e| e.into_inner());
        let exit = self
            .0
            .shared
            .done
            .wait_while(exit, |s| s.is_none())
            .unwrap_or_else(|e| e.into_inner());
        match exit.as_ref() {
            Some(Ok(status)) if status.success() => Ok(()),
            Some(Ok(status)) => Err(format!("{status}")),
            Some(Err(e)) => Err(e.clone()),
            None => Err("processo ainda ativo".into()),
        }
    }
    pub fn stop_process(&self, timeout: Duration) {
        self.0.stop_process(timeout);
    }
    pub fn call(&self, command: &[Value]) -> Result<Response, String> {
        if self.is_done() {
            return Err("player já terminou".into());
        }
        let mut ipc = self.0.shared.ipc.lock().unwrap_or_else(|e| e.into_inner());
        if self.is_done() {
            return Err("player já terminou".into());
        }
        let mut error = String::new();
        for _ in 0..2 {
            if ipc.is_none() {
                match connect(&self.0.socket_path) {
                    Ok(stream) => *ipc = Some(BufReader::new(stream)),
                    Err(e) => {
                        error = e.to_string();
                        continue;
                    }
                }
            }
            let Some(reader) = ipc.as_mut() else { continue };
            let id = self.0.shared.request_id.fetch_add(1, Ordering::SeqCst) + 1;
            let mut encoded = serde_json::to_vec(&json!({"command":command,"request_id":id}))
                .map_err(|e| e.to_string())?;
            encoded.push(b'\n');
            let deadline = Instant::now() + Duration::from_millis(700);
            let result = (|| -> io::Result<Response> {
                reader.get_ref().set_write_timeout(Some(
                    deadline
                        .saturating_duration_since(Instant::now())
                        .max(Duration::from_nanos(1)),
                ))?;
                reader.get_mut().write_all(&encoded)?;
                loop {
                    let line = read_line(reader, deadline)?;
                    if let Ok(response) = serde_json::from_slice::<Response>(&line)
                        && response.request_id == id
                    {
                        return Ok(response);
                    }
                }
            })();
            match result {
                Ok(response) if response.error == "success" => return Ok(response),
                Ok(response) => {
                    return Err(format!("mpv: {}", music_format::one_line(response.error)?));
                }
                Err(e) => {
                    error = e.to_string();
                    *ipc = None;
                }
            }
        }
        Err(error)
    }
    pub fn get_float(&self, property: &str) -> Result<f64, String> {
        let data = self
            .call(&[json!("get_property"), json!(property)])?
            .data
            .ok_or_else(|| format!("propriedade {property} inválida: sem dados"))?;
        if data.is_null() {
            return Ok(0.0);
        }
        data.as_f64()
            .ok_or_else(|| format!("propriedade {property} inválida: esperado número"))
    }
    pub fn get_bool(&self, property: &str) -> Result<bool, String> {
        let data = self
            .call(&[json!("get_property"), json!(property)])?
            .data
            .ok_or_else(|| format!("propriedade {property} inválida: sem dados"))?;
        if data.is_null() {
            return Ok(false);
        }
        data.as_bool()
            .ok_or_else(|| format!("propriedade {property} inválida: esperado booleano"))
    }
    pub fn poll(&self) -> Result<Status, String> {
        let optional = |name| match self.get_float(name) {
            Err(e) if e.contains("property unavailable") => Ok(0.0),
            result => result,
        };
        Ok(Status {
            id: self.id(),
            position: optional("playback-time")?.max(0.0),
            duration: optional("duration")?.max(0.0),
            paused: self.get_bool("pause")?,
            volume: ((self.get_float("volume")? + 0.5) as i64).clamp(0, 150),
        })
    }
    pub fn control(&self, action: &str, command: &[Value]) -> ControlDone {
        ControlDone {
            id: self.id(),
            action: action.into(),
            error: self.call(command).err(),
            bass_change: None,
        }
    }
    pub fn set_bass(&self, enabled: bool) -> ControlDone {
        let mut result = self.control("alterar reforço de graves", &bass_command(enabled));
        result.bass_change = Some(enabled);
        result
    }
}
fn connect(path: &Path) -> io::Result<UnixStream> {
    let socket = socket2::Socket::new(socket2::Domain::UNIX, socket2::Type::STREAM, None)?;
    socket.connect_timeout(&socket2::SockAddr::unix(path)?, Duration::from_millis(500))?;
    let fd: std::os::fd::OwnedFd = socket.into();
    Ok(UnixStream::from(fd))
}
fn read_line(reader: &mut BufReader<UnixStream>, deadline: Instant) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "mpv IPC timeout"))?;
        reader.get_ref().set_read_timeout(Some(remaining))?;
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if line.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "mpv encerrou a conexão sem responder",
                ));
            }
            return Ok(line);
        }
        let end = available.iter().position(|&b| b == b'\n');
        let n = end.map_or(available.len(), |i| i + 1);
        if line.len() + n > 65536 || (line.len() + n == 65536 && end.is_none()) {
            return Err(io::Error::other("line limit"));
        }
        line.extend_from_slice(&available[..n]);
        reader.consume(n);
        if end.is_some() {
            return Ok(line);
        }
    }
}
#[derive(Debug, Serialize)]
pub struct Status {
    pub id: u64,
    pub position: f64,
    pub duration: f64,
    pub paused: bool,
    pub volume: i64,
}
#[derive(Debug)]
pub struct ControlDone {
    pub id: u64,
    pub action: String,
    pub error: Option<String>,
    pub bass_change: Option<bool>,
}
#[derive(Clone)]
pub struct Backend {
    pub program: PathBuf,
}
impl Default for Backend {
    fn default() -> Self {
        Self {
            program: "mpv".into(),
        }
    }
}
pub fn arguments(track: &Track, socket: &Path, volume: i64, bass: bool) -> Vec<OsString> {
    let mut ipc_arg = OsString::from("--input-ipc-server=");
    ipc_arg.push(socket.as_os_str());
    let mut args: Vec<OsString> = vec![
        "--no-video".into(),
        "--no-terminal".into(),
        "--really-quiet".into(),
        "--audio-display=no".into(),
        ipc_arg,
        format!("--volume={volume}").into(),
    ];
    if bass {
        args.push(format!("--af={BASS_FILTER}").into());
    }
    args.push("--".into());
    args.push(
        track
            .local_path
            .as_ref()
            .map_or_else(|| OsString::from(&track.url), |p| p.as_os_str().to_owned()),
    );
    args
}
impl Backend {
    /// Returns a pending session. Caller adopts control before presenting it as active.
    pub fn start(
        &self,
        control: &TaskControl,
        old: Option<&Session>,
        id: u64,
        track: Track,
        volume: i64,
        bass: bool,
    ) -> Result<Session, String> {
        let result = self.start_inner(control, old, id, track, volume, bass);
        if result.is_err() {
            control.cleanup_unadopted_resource();
        }
        control.finish();
        result
    }
    fn start_inner(
        &self,
        control: &TaskControl,
        old: Option<&Session>,
        id: u64,
        track: Track,
        volume: i64,
        bass: bool,
    ) -> Result<Session, String> {
        if let Some(old) = old {
            old.stop_process(Duration::from_secs(3));
        }
        let cancel = control.cancellation();
        cancel.check().map_err(|e| e.to_string())?;
        let dir = tempfile::Builder::new()
            .prefix(&format!("music-mpv-{}-", std::process::id()))
            .tempdir()
            .map_err(|e| format!("criar socket: {e}"))?;
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("proteger socket: {e}"))?;
        let mut command = Command::new(resolve_program(
            &self.program,
            std::env::var_os("PATH").as_deref().unwrap_or_default(),
        )?);
        command
            .args(arguments(
                &track,
                &dir.path().join("ipc.sock"),
                volume,
                bass,
            ))
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = command
            .spawn()
            .map_err(|e| friendly_executable_error(&self.program, &e))?;
        let session = Session::from_child(id, track, child, dir).map_err(|e| e.to_string())?;
        let pending = session.clone();
        control.set_resource_cleanup(move || pending.stop_process(Duration::from_secs(2)));
        // Weak ownership: a forgotten handoff cannot keep either task or session alive forever.
        control.watch_cancellation();
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            cancel.check().map_err(|e| e.to_string())?;
            if session.is_done() {
                return Err(format!(
                    "mpv encerrou antes de iniciar: {}",
                    session
                        .wait()
                        .err()
                        .unwrap_or_else(|| "processo terminou sem iniciar a reprodução".into())
                ));
            }
            if Instant::now() >= deadline {
                return Err("timeout ao conectar ao mpv".into());
            }
            thread::sleep(Duration::from_millis(75));
            if fs::metadata(session.socket_path()).is_ok() && session.get_float("pid").is_ok() {
                return Ok(session);
            }
        }
    }
}
pub fn friendly_executable_error(program: &Path, error: &io::Error) -> String {
    if error.kind() == io::ErrorKind::NotFound && program.components().count() == 1 {
        return "mpv não encontrado no PATH".into();
    }
    let message = error.to_string();
    format!(
        "não foi possível executar mpv: {}",
        message
            .strip_suffix(&format!(
                " (os error {})",
                error.raw_os_error().unwrap_or(0)
            ))
            .unwrap_or(&message)
    )
}

// Match Go's ErrDot: PATH must never implicitly execute a relative binary.
pub fn resolve_program(program: &Path, paths: &std::ffi::OsStr) -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    if program.as_os_str().as_encoded_bytes().contains(&b'/') {
        return Ok(program.to_owned());
    }
    let mut permission = false;
    for dir in std::env::split_paths(paths) {
        let path = dir.join(program);
        if let Ok(meta) = fs::metadata(&path)
            && !meta.is_dir()
        {
            if meta.permissions().mode() & 0o111 == 0 {
                permission = true;
                continue;
            }
            if !path.is_absolute() {
                return Err(format!(
                    "não foi possível executar mpv: exec: {:?}: cannot run executable found relative to current directory",
                    program.as_os_str()
                ));
            }
            return Ok(path);
        }
    }
    Err(if permission {
        "não foi possível executar mpv: permission denied"
    } else {
        "mpv não encontrado no PATH"
    }
    .into())
}
