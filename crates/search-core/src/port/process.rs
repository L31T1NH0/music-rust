use super::Error;
use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use std::io::{ErrorKind, Read};
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
pub struct Cancellation {
    state: Arc<AtomicU8>,
    deadline: Option<Instant>,
    parent: Option<Arc<Cancellation>>,
}
impl Cancellation {
    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            state: Arc::default(),
            deadline: Instant::now().checked_add(timeout),
            parent: None,
        }
    }
    /// A derived token observes its parent; cancelling it never cancels the parent.
    pub fn child(&self) -> Self {
        Self {
            parent: Some(Arc::new(self.clone())),
            ..Self::default()
        }
    }
    pub fn child_with_timeout(&self, timeout: Duration) -> Self {
        Self {
            parent: Some(Arc::new(self.clone())),
            ..Self::with_timeout(timeout)
        }
    }
    pub fn cancel(&self) {
        let _ = self.check();
        let state = if self.deadline.is_some_and(|d| Instant::now() >= d) {
            2
        } else {
            1
        };
        let _ = self
            .state
            .compare_exchange(0, state, Ordering::SeqCst, Ordering::SeqCst);
    }
    pub fn check(&self) -> Result<(), Error> {
        if let Some(parent) = &self.parent
            && let Err(error) = parent.check()
        {
            let state = if matches!(error, Error::Deadline) {
                2
            } else {
                1
            };
            let _ = self
                .state
                .compare_exchange(0, state, Ordering::SeqCst, Ordering::SeqCst);
        }
        if self.deadline.is_some_and(|d| Instant::now() >= d) {
            let _ = self
                .state
                .compare_exchange(0, 2, Ordering::SeqCst, Ordering::SeqCst);
        }
        match self.state.load(Ordering::SeqCst) {
            1 => Err(Error::Canceled),
            2 => Err(Error::Deadline),
            _ => Ok(()),
        }
    }
}
struct Group {
    child: Child,
    finished: bool,
}
impl Group {
    fn signal(&self, signal: Signal) {
        if let Ok(pid) = i32::try_from(self.child.id()) {
            let _ = killpg(Pid::from_raw(pid), signal);
        }
    }
}
impl Drop for Group {
    fn drop(&mut self) {
        if !self.finished {
            self.signal(Signal::SIGKILL);
            let _ = self.child.wait();
        }
    }
}

pub struct Execution {
    pub status: ExitStatus,
    pub stderr: Vec<u8>,
    tail: Vec<u8>,
    total: usize,
}
impl Execution {
    pub fn search_stderr(&self) -> Vec<u8> {
        if self.total <= 64 << 10 {
            return self.stderr.clone();
        }
        let mut out = self.stderr[..32 << 10].to_vec();
        out.extend_from_slice(
            format!("\n... omitting {} bytes ...\n", self.total - (64 << 10)).as_bytes(),
        );
        out.extend_from_slice(&self.tail);
        out
    }
}
fn nonblocking(pipe: &impl AsFd) -> Result<(), Error> {
    let flags =
        OFlag::from_bits_truncate(fcntl(pipe, FcntlArg::F_GETFL).map_err(std::io::Error::from)?);
    fcntl(pipe, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK)).map_err(std::io::Error::from)?;
    Ok(())
}
fn drain(
    pipe: &mut impl Read,
    eof: &mut bool,
    mut consume: impl FnMut(&[u8]),
) -> Result<(), Error> {
    let mut buffer = [0; 8192];
    // Bound each turn so a noisy process cannot starve cancellation/stderr.
    for _ in 0..32 {
        match pipe.read(&mut buffer) {
            Ok(0) => {
                *eof = true;
                break;
            }
            Ok(n) => consume(&buffer[..n]),
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
pub fn run(
    command: &mut Command,
    cancel: &Cancellation,
    mut stdout: impl FnMut(&[u8]),
) -> Result<Execution, Error> {
    cancel.check()?;
    command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = command
        .spawn()
        .map_err(|e| Error::Spawn(e.kind(), e.to_string()))?;
    let mut group = Group {
        child,
        finished: false,
    };
    let mut out = group
        .child
        .stdout
        .take()
        .ok_or_else(|| Error::Message("stdout indisponível".into()))?;
    let mut err = group
        .child
        .stderr
        .take()
        .ok_or_else(|| Error::Message("stderr indisponível".into()))?;
    nonblocking(&out)?;
    nonblocking(&err)?;
    let mut out_eof = false;
    let mut err_eof = false;
    let mut status = None;
    let mut exited = None;
    let mut stopped = None;
    let mut reason = None;
    let mut stderr = Vec::new();
    let mut tail = Vec::new();
    let mut total = 0usize;
    loop {
        if reason.is_none()
            && let Err(error) = cancel.check()
        {
            reason = Some(error);
            stopped = Some(Instant::now());
            group.signal(Signal::SIGTERM);
        }
        drain(&mut out, &mut out_eof, &mut stdout)?;
        drain(&mut err, &mut err_eof, |bytes| {
            total = total.saturating_add(bytes.len());
            tail.extend_from_slice(bytes);
            if tail.len() > 32 << 10 {
                tail.drain(..tail.len() - (32 << 10));
            }
            let remaining = (64usize << 10).saturating_sub(stderr.len());
            stderr.extend_from_slice(&bytes[..bytes.len().min(remaining)]);
        })?;
        if status.is_none()
            && let Some(value) = group.child.try_wait()?
        {
            status = Some(value);
            exited = Some(Instant::now());
        }
        if status.is_some() && out_eof && err_eof {
            break;
        }
        let expired = stopped
            .or(exited)
            .is_some_and(|at| at.elapsed() >= Duration::from_secs(2));
        if expired {
            group.signal(Signal::SIGKILL);
            if status.is_none() {
                status = Some(group.child.wait()?);
            }
            if reason.is_none() {
                reason = Some(Error::Execute(
                    "exec: WaitDelay expired before I/O complete".into(),
                ));
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    if let Some(error) = reason {
        // A descendant can close the pipes yet continue after its parent exits.
        group.signal(Signal::SIGKILL);
        group.finished = true;
        return Err(error);
    }
    group.finished = true;
    Ok(Execution {
        status: status.ok_or_else(|| Error::Message("processo sem estado de saída".into()))?,
        stderr,
        tail,
        total,
    })
}
