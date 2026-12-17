use super::{metadata::Metadata, model::*, preview::Preview, view};
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, MouseButton, MouseEventKind,
    },
    execute,
};
use music_player::port::player;
use music_search::port::{self as search, process::Cancellation};
use music_storage::port::config::{self, Paths};
use music_sync::port::music_sync::{self as sync, ActivePlayer, Playback, Timestamp, UpdateKind};
use std::{
    io,
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::{Duration, Instant},
};
pub struct Runtime {
    pub model: Model,
    tx: SyncSender<Message>,
    rx: Option<Receiver<Message>>,
    poll: Option<(u64, Instant)>,
    pub search_backend: search::search::Backend,
    pub player_backend: player::Backend,
    metadata: Metadata,
    preview: Preview,
    closed: bool,
    save_on_shutdown: bool,
    tasks: Vec<music_player::port::task::TaskControl>,
}
impl Runtime {
    pub fn new(model: Model) -> Self {
        let (tx, rx) = mpsc::sync_channel(256);
        Self {
            model,
            tx,
            rx: Some(rx),
            poll: None,
            search_backend: search::search::Backend::default(),
            player_backend: player::Backend::default(),
            metadata: Metadata::default(),
            preview: Preview::default(),
            closed: false,
            save_on_shutdown: true,
            tasks: Vec::new(),
        }
    }
    pub fn dispatch(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            let tx = self.tx.clone();
            match effect {
                Effect::Search {
                    id,
                    query,
                    source,
                    dir,
                    control,
                } => {
                    self.tasks.push(control.clone());
                    let backend = self.search_backend.clone();
                    thread::spawn(move || {
                        let cancel = control.cancellation();
                        let (tracks, error) = if source == 2 {
                            search::local::search_local(&query, &dir, 30, &cancel)
                        } else {
                            backend.search(&query, 30, source, &cancel)
                        };
                        let canceled = matches!(error, Some(search::Error::Canceled));
                        let error = error.map(|e| e.to_string());
                        control.finish();
                        let _ = tx.send(Message::Search {
                            id,
                            tracks,
                            query,
                            error,
                            canceled,
                        });
                    });
                }
                Effect::Start {
                    id,
                    track,
                    old,
                    volume,
                    bass,
                    control,
                } => {
                    self.tasks.push(control.clone());
                    let backend = self.player_backend.clone();
                    thread::spawn(move || {
                        let result =
                            backend.start(&control, old.as_ref(), id, track.clone(), volume, bass);
                        let message = match result {
                            Ok(session) => Message::Ready {
                                id,
                                session,
                                control,
                            },
                            Err(error) => {
                                let canceled = matches!(
                                    error.as_str(),
                                    "context canceled" | "context deadline exceeded"
                                );
                                Message::PlayerError {
                                    id,
                                    track,
                                    error,
                                    canceled,
                                }
                            }
                        };
                        let _ = tx.send(message);
                    });
                }
                Effect::Poll(id) => {
                    if let Some(session) =
                        self.model.player.as_ref().filter(|s| s.id() == id).cloned()
                    {
                        thread::spawn(move || {
                            let message = match session.poll() {
                                Ok(status) => Message::Status {
                                    id,
                                    pos: status.position,
                                    duration: status.duration,
                                    paused: status.paused,
                                    volume: status.volume,
                                    error: None,
                                },
                                Err(error) => Message::Status {
                                    id,
                                    pos: 0.0,
                                    duration: 0.0,
                                    paused: false,
                                    volume: 0,
                                    error: Some(error),
                                },
                            };
                            let _ = tx.send(message);
                        });
                    }
                }
                Effect::SchedulePoll(id) => {
                    self.poll = Some((id, Instant::now() + Duration::from_millis(250)))
                }
                Effect::Control {
                    id,
                    action,
                    command,
                    bass,
                } => {
                    if let Some(session) =
                        self.model.player.as_ref().filter(|s| s.id() == id).cloned()
                    {
                        thread::spawn(move || {
                            let error = session.call(&command).err();
                            let _ = tx.send(Message::Control {
                                id,
                                action,
                                error,
                                bass,
                            });
                        });
                    }
                }
                Effect::Stop(session) => {
                    let task = self.model.task(None);
                    self.tasks.push(task.clone());
                    thread::spawn(move || {
                        session.stop_process(Duration::from_secs(3));
                        task.finish();
                    });
                }
                Effect::Download {
                    id,
                    track,
                    destination,
                    format,
                    control,
                } => {
                    self.tasks.push(control.clone());
                    let backend = self.search_backend.clone();
                    let (ptx, prx) = mpsc::sync_channel(16);
                    let progress_tx = tx.clone();
                    thread::spawn(move || {
                        while let Ok(status) = prx.recv() {
                            let _ = progress_tx.try_send(Message::Progress {
                                id,
                                status,
                                closed: false,
                            });
                        }
                    });
                    thread::spawn(move || {
                        let result = backend.download(
                            &track,
                            &destination,
                            &format,
                            &control.cancellation(),
                            Some(ptx),
                        );
                        let canceled = matches!(result.error, Some(search::Error::Canceled));
                        let error = result.error.map(|e| e.to_string());
                        control.finish();
                        let _ = tx.send(Message::Download {
                            id,
                            track,
                            path: result.path,
                            error,
                            canceled,
                        });
                    });
                }
            }
        }
    }
    pub fn sync(&mut self, kind: UpdateKind) {
        let playback = Playback {
            player: self
                .model
                .player_id
                .zip(self.model.current.as_ref())
                .map(|(id, track)| ActivePlayer { id, track }),
            paused: self.model.paused,
            position: self.model.pos,
        };
        match self.model.music.observe(
            &self.model.sync_config,
            playback,
            kind,
            Timestamp::now_utc(),
        ) {
            Ok(Some(event)) => {
                let cfg = self.model.sync_config.clone();
                let tx = self.tx.clone();
                thread::spawn(move || {
                    let error = sync::send_event(&cfg, &event).err().map(|e| e.to_string());
                    let _ = tx.send(Message::SyncDone(error));
                });
            }
            Err(e) => self.model.set_status(e.to_string(), true),
            _ => {}
        }
    }
    pub fn key(&mut self, key: event::KeyEvent) {
        let effects = self.model.key(key);
        self.dispatch(effects);
        self.sync(UpdateKind::Other);
    }
    pub fn drain(&mut self) {
        self.metadata.update(&mut self.model);
        self.preview.update(&mut self.model, &mut self.tasks);
        for _ in 0..256 {
            let Some(message) = self.rx.as_ref().and_then(|rx| rx.try_recv().ok()) else {
                break;
            };
            let kind = match &message {
                Message::Status { id, error, .. } => UpdateKind::Status {
                    session_id: *id,
                    failed: error.is_some(),
                },
                Message::SyncDone(_) => UpdateKind::SyncDone,
                _ => UpdateKind::Other,
            };
            if let Message::Ready { id, session, .. } = &message
                && *id == self.model.player_req
            {
                let s = session.clone();
                let tx = self.tx.clone();
                thread::spawn(move || {
                    let error = s.wait().err();
                    let _ = tx.send(Message::Ended { id: s.id(), error });
                });
            }
            let effects = self.model.update(message);
            self.dispatch(effects);
            self.sync(kind);
        }
        if let Some((id, time)) = self.poll
            && Instant::now() >= time
        {
            self.poll = None;
            if self.model.player_id == Some(id) {
                self.dispatch(vec![Effect::Poll(id)]);
            }
        }
    }
    pub fn shutdown(&mut self) -> Result<(), String> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        self.rx.take();
        self.model.root.cancel();
        self.metadata.shutdown();
        self.model.cancel_operations();
        if let Some(t) = &self.model.search_task {
            t.cancel_and_wait(Duration::from_secs(2));
        }
        if let Some(t) = &self.model.player_task {
            t.cancel_and_wait(Duration::from_secs(3));
        }
        for d in self.model.downloads.values() {
            if !d.done
                && let Some(t) = &d.control
            {
                t.cancel_and_wait(Duration::from_secs(3));
            }
        }
        for task in &self.tasks {
            task.cancel_and_wait(Duration::from_secs(3));
        }
        if let Some(s) = self.model.player.take() {
            s.stop_process(Duration::from_secs(3));
        }
        if let Some(event) = self.model.music.shutdown_event(Timestamp::now_utc())
            && let Err(e) = sync::send_event(&self.model.sync_config, &event)
        {
            eprintln!("{e}");
        }
        if !self.save_on_shutdown {
            return Ok(());
        }
        config::save_config(&self.model.paths, &self.model.config())
            .map_err(|e| format!("erro ao salvar configuração: {e}"))
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}
struct TerminalModes;
impl Drop for TerminalModes {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste);
        let _ = ratatui::try_restore();
    }
}
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let paths = Paths::from_env();
    if args.len() == 2 && args[0] == "--sync-setup" {
        let result = sync::configure(&paths, &args[1].to_string_lossy())?;
        print!("{}", result.message);
        return Ok(());
    }
    if args.len() == 1 {
        match args[0].to_str() {
            Some("-h" | "--help") => {
                println!(
                    "uso: music [termos da busca] | music --sync-setup https://sua-api.vercel.app\nabre a interface e inicia a busca quando termos são informados"
                );
                return Ok(());
            }
            Some("-v" | "--version") => {
                println!("music {}", option_env!("MUSIC_VERSION").unwrap_or("devel"));
                return Ok(());
            }
            _ => {}
        }
    }
    let home = std::env::var_os("HOME")
        .map(Into::into)
        .unwrap_or(std::env::current_dir()?);
    let mut app = Runtime::new(Model::load(paths, home));
    let signal = Cancellation::default();
    let interrupt = signal.clone();
    ctrlc::set_handler(move || interrupt.cancel())?;
    let initial = args
        .iter()
        .map(|a| a.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ");
    app.save_on_shutdown = false;
    let result = (|| -> io::Result<()> {
        let _modes = TerminalModes;
        let mut terminal = ratatui::try_init()?;
        execute!(io::stdout(), EnableMouseCapture, EnableBracketedPaste)?;
        app.save_on_shutdown = true;
        if !initial.trim().is_empty() {
            set_input(&mut app.model.search, line(&initial));
            let effects = app.model.start_search(&initial);
            app.dispatch(effects);
        }
        while !app.model.quit && signal.check().is_ok() {
            app.drain();
            let size = terminal.size()?;
            app.model.resize(size.width, size.height);
            let mut hits = Vec::new();
            terminal.draw(|frame| {
                hits = view::render(frame, &app.model);
            })?;
            if event::poll(Duration::from_millis(40))? {
                match event::read()? {
                    Event::Key(key) => app.key(key),
                    Event::Paste(text) => {
                        app.model.paste(&text);
                        app.sync(UpdateKind::Other);
                    }
                    Event::Resize(w, h) => {
                        app.model.resize(w, h);
                    }
                    Event::Mouse(mouse) => {
                        if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                            if let Some((_, action)) = hits
                                .iter()
                                .find(|(area, _)| area.contains((mouse.column, mouse.row).into()))
                            {
                                match action {
                                    view::Hit::Navigate(src, panel) => {
                                        app.model.navigate(*src, *panel);
                                        if *panel == Panel::History {
                                            app.model.show_history();
                                        }
                                        app.sync(UpdateKind::Other);
                                    }
                                    view::Hit::Key(key) => app.key(*key),
                                    view::Hit::Player(key) => {
                                        let effects = app.model.media_key(*key);
                                        app.dispatch(effects);
                                        app.sync(UpdateKind::Other);
                                    }
                                    view::Hit::Select(index, folder) => {
                                        if *folder {
                                            app.model.navigate(2, Panel::Main);
                                            app.model.open_folder(*index as i64 + 1);
                                        } else {
                                            let effects = if app.model.state == State::Results {
                                                app.model.select(&(index + 1).to_string())
                                            } else {
                                                app.model.local_select(&(index + 1).to_string())
                                            };
                                            app.dispatch(effects);
                                            app.sync(UpdateKind::Other);
                                        }
                                    }
                                }
                            }
                        } else if matches!(
                            mouse.kind,
                            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                        ) {
                            let key = event::KeyEvent::new(
                                if mouse.kind == MouseEventKind::ScrollUp {
                                    event::KeyCode::Up
                                } else {
                                    event::KeyCode::Down
                                },
                                event::KeyModifiers::NONE,
                            );
                            if app.model.player_fullscreen
                                || (app.model.side_player()
                                    && mouse.column >= app.model.width.saturating_sub(30)
                                    && mouse.row < 13)
                            {
                                let effects = app.model.media_key(key);
                                app.dispatch(effects);
                                app.sync(UpdateKind::Other);
                            } else {
                                app.key(key);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    })();
    let shutdown = app.shutdown();
    result?;
    shutdown?;
    Ok(())
}
