//! Read folder previews outside the terminal loop; never read the filesystem while drawing.
use super::model::{Model, Panel};
use music_player::port::task::TaskControl;
use music_search::port::local;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    thread,
};
type Entries = Vec<(PathBuf, bool)>;
struct Pending {
    dir: PathBuf,
    task: TaskControl,
    rx: Receiver<Result<Entries, String>>,
}
#[derive(Default)]
pub struct Preview {
    pending: Option<Pending>,
}
impl Preview {
    pub fn update(&mut self, m: &mut Model, tasks: &mut Vec<TaskControl>) {
        if let Some(pending) = &self.pending {
            match pending.rx.try_recv() {
                Ok(result) => {
                    if m.preview_dir.as_ref() == Some(&pending.dir) {
                        m.preview_error = result.is_err();
                        m.preview_entries = result.unwrap_or_default();
                        m.preview_loading = false;
                    }
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    m.preview_loading = false;
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if m.source != 2 || !m.local_configured || m.panel != Panel::Main {
            return;
        }
        let dir = if m.show_folders {
            m.local_selected_path()
        } else {
            Some(m.browse_dir.clone())
        };
        let Some(dir) = dir else {
            if let Some(old) = self.pending.take() {
                old.task.cancel_only();
            }
            m.preview_dir = None;
            m.preview_entries.clear();
            m.preview_loading = false;
            return;
        };
        if m.preview_dir.as_ref() == Some(&dir) {
            return;
        }
        if let Some(old) = self.pending.take() {
            old.task.cancel_only();
        }
        m.preview_dir = Some(dir.clone());
        m.preview_entries.clear();
        m.preview_error = false;
        m.preview_loading = true;
        let root = m.local_dir.clone();
        let task = m.task(None);
        let worker = task.clone();
        tasks.push(task.clone());
        let target = dir.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let cancel = worker.cancellation();
            let result = cancel.check().map_err(|e| e.to_string()).and_then(|_| {
                local::load_local_listing(&root, &target)
                    .map_err(|e| e.to_string())
                    .map(|(folders, tracks)| {
                        folders
                            .into_iter()
                            .filter(|f| f.name != "..")
                            .map(|f| (f.path, true))
                            .chain(
                                tracks
                                    .into_iter()
                                    .map(|t| (t.local_path.unwrap_or_else(|| t.url.into()), false)),
                            )
                            .take(200)
                            .collect()
                    })
            });
            if cancel.check().is_ok() {
                let _ = tx.try_send(result);
            }
            worker.finish();
        });
        self.pending = Some(Pending { dir, task, rx });
    }
}
