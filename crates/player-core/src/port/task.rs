use super::Cancellation;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

type Cleanup = Box<dyn FnOnce() + Send>;
#[derive(Default)]
struct State {
    done: bool,
    cleaning: bool,
    adopted: bool,
    cleanup: Option<Cleanup>,
}
struct Inner {
    cancel: Cancellation,
    state: Mutex<State>,
    done: Condvar,
}
impl Drop for Inner {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(cleanup) = self
            .state
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .cleanup
            .take()
        {
            cleanup();
        }
    }
}
#[derive(Clone)]
pub struct TaskControl(Arc<Inner>);
impl TaskControl {
    pub fn new(cancel: Cancellation) -> Self {
        Self(Arc::new(Inner {
            cancel,
            state: Mutex::default(),
            done: Condvar::new(),
        }))
    }
    pub fn child(parent: &Cancellation) -> Self {
        Self::new(parent.child())
    }
    pub fn timed_child(parent: &Cancellation, timeout: Duration) -> Self {
        Self::new(parent.child_with_timeout(timeout))
    }
    pub fn cancellation(&self) -> Cancellation {
        self.0.cancel.clone()
    }
    pub fn finish(&self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        state.done = true;
        if state.adopted || state.cleanup.is_none() {
            self.0.cancel.cancel();
        }
        self.0.done.notify_all();
    }
    pub fn is_finished(&self) -> bool {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner()).done
    }
    pub fn cancel_only(&self) {
        self.0.cancel.cancel();
    }
    pub fn set_resource_cleanup(&self, cleanup: impl FnOnce() + Send + 'static) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.adopted {
            state.cleanup = Some(Box::new(cleanup));
        }
    }
    pub fn adopt_resource(&self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        state.adopted = true;
        state.cleanup = None;
        self.0.cancel.cancel();
    }
    pub fn cleanup_unadopted_resource(&self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        while state.cleaning {
            state = self.0.done.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        let Some(cleanup) = state.cleanup.take() else {
            return;
        };
        state.cleaning = true;
        drop(state);
        let _finished = CleanupFinished(&self.0);
        cleanup();
    }
    pub fn cancel_and_wait(&self, timeout: Duration) {
        self.cancel_only();
        let state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        let _guard = self
            .0
            .done
            .wait_timeout_while(state, timeout, |s| !s.done)
            .unwrap_or_else(|e| e.into_inner());
        drop(_guard);
        self.cleanup_unadopted_resource();
    }
}
impl TaskControl {
    pub(crate) fn watch_cancellation(&self) {
        let weak = Arc::downgrade(&self.0);
        std::thread::spawn(move || {
            loop {
                let Some(inner) = weak.upgrade() else { return };
                let task = TaskControl(inner);
                if task.cancellation().check().is_err() {
                    task.cleanup_unadopted_resource();
                    return;
                }
                if task.is_finished()
                    && task
                        .0
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .cleanup
                        .is_none()
                {
                    return;
                }
                drop(task);
                std::thread::sleep(Duration::from_millis(10));
            }
        });
    }
}

// A concurrent shutdown must wait even when the cancellation watcher owns cleanup.
struct CleanupFinished<'a>(&'a Inner);
impl Drop for CleanupFinished<'_> {
    fn drop(&mut self) {
        self.0
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cleaning = false;
        self.0.done.notify_all();
    }
}
