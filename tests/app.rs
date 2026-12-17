use crossterm::event::{KeyCode as K, KeyEvent, KeyEventKind, KeyModifiers as M};
use music_app::port::{model::*, runtime::Runtime, view};
use music_storage::port::{
    config::{self, Paths},
    history::{self, Track},
};
use ratatui::{Terminal, backend::TestBackend};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    thread,
    time::{Duration, Instant},
};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
fn setup() -> Result<(tempfile::TempDir, Model)> {
    let root = tempfile::tempdir()?;
    let paths = Paths::from_roots(root.path(), None, None);
    let model = Model::empty(paths, root.path().into());
    Ok((root, model))
}
fn track(i: usize) -> Track {
    Track {
        title: format!("Faixa {i}"),
        channel: "Artista".into(),
        url: format!("https://example.invalid/{i}"),
        duration: "3:00".into(),
        ..Track::default()
    }
}
fn key(code: K) -> KeyEvent {
    KeyEvent::new(code, M::NONE)
}
#[test]
fn selection_page_queue_and_bass_effects() -> Result {
    let (_root, mut m) = setup()?;
    m.height = 0;
    m.state = State::Results;
    m.result_page = 1;
    m.tracks = (1..=20).map(track).collect();
    let effects = m.key(key(K::Enter));
    assert_eq!(m.current.as_ref().ok_or("track")?.title, "Faixa 11");
    assert!(matches!(effects.as_slice(), [Effect::Start { .. }]));
    assert_eq!(m.state, State::Loading);
    m.player_id = Some(9);
    m.state = State::Playing;
    m.player_task = None;
    m.paused = true;
    let effects = m.key(key(K::Char('S')));
    assert!(m.bass);
    assert!(m.bass_pending);
    assert!(matches!(
        effects.as_slice(),
        [Effect::Control {
            bass: Some(true),
            ..
        }]
    ));
    assert!(m.key(key(K::Char('S'))).is_empty());
    m.update(Message::Control {
        id: 9,
        action: String::new(),
        error: Some("filter failed".into()),
        bass: Some(true),
    });
    assert!(!m.bass);
    assert!(!m.bass_pending);
    m.bass = true;
    m.begin(track(2));
    assert!(m.bass);
    assert!(!m.paused);
    m.queue = (1..=500).map(track).collect();
    m.enqueue(vec![track(501)]);
    assert_eq!(m.queue.len(), 500);
    assert!(m.status_error);
    assert!(!m.queue_command("::fila limpar"));
    assert_eq!(m.queue.len(), 500);
    Ok(())
}
#[test]
fn editing_unicode_release_repeat_and_paste_are_safe() -> Result {
    let (_root, mut m) = setup()?;
    let mut release = key(K::Char('x'));
    release.kind = KeyEventKind::Release;
    m.key(release);
    assert_eq!(m.search.value(), "");
    m.paste("água 音楽 👩‍💻\u{1b}]52;c;secret\u{7}");
    assert_eq!(m.search.value(), "água 音楽 👩‍💻");
    assert_eq!(m.state, State::Search);
    assert!(!m.search.value().contains("secret"));
    m.paste(&"ç".repeat(300));
    assert_eq!(m.search.value().chars().count(), 200);
    m.state = State::Playing;
    m.player_id = Some(9);
    let mut repeat = key(K::Char('S'));
    repeat.kind = KeyEventKind::Repeat;
    assert!(m.key(repeat).is_empty());
    assert!(!m.bass);
    m.width = 80;
    m.height = 24;
    m.state = State::Search;
    let mut terminal = Terminal::new(TestBackend::new(80, 24))?;
    terminal.draw(|f| {
        view::render(f, &m);
    })?;
    let cursor = terminal.get_cursor_position()?;
    assert!(cursor.x < 80 && cursor.y < 24);
    Ok(())
}
#[test]
fn rendering_all_sizes_states_and_untrusted_metadata() -> Result {
    let (_root, mut m) = setup()?;
    m.tracks = vec![Track {
        title: "á 音楽 👩‍💻\u{1b}]52;c;HACK\u{7} normal".into(),
        channel: "\u{1b}[31mArtista\u{1b}[0m".into(),
        ..track(1)
    }];
    m.current = Some(m.tracks[0].clone());
    m.queue = m.tracks.clone();
    m.bass = true;
    m.duration = 180.0;
    m.pos = 30.0;
    m.status = "\u{1b}[2JStatus".into();
    for width in [1, 10, 20, 24, 40, 80, 120] {
        for height in [1, 6, 10, 16, 30] {
            for state in [
                State::Search,
                State::Searching,
                State::Results,
                State::Loading,
                State::Playing,
            ] {
                m.width = width;
                m.height = height;
                m.state = state;
                let mut term = Terminal::new(TestBackend::new(width, height))?;
                term.draw(|f| {
                    view::render(f, &m);
                })?;
                let buffer = term.backend().buffer();
                let text = buffer
                    .content()
                    .iter()
                    .map(|c| c.symbol())
                    .collect::<String>();
                assert!(!text.contains('\u{1b}'));
                assert!(!text.contains("HACK"));
                if width == 120 && height == 30 {
                    assert!(text.contains("graves +5 dB"));
                }
            }
        }
    }
    Ok(())
}
#[test]
fn navigation_keeps_audio_and_contextual_keys() -> Result {
    let (_root, mut m) = setup()?;
    m.current = Some(track(1));
    m.player_id = Some(9);
    m.state = State::Playing;
    m.key(key(K::Char('p')));
    assert_eq!(m.player_id, Some(9));
    assert_eq!(m.state, State::Search);
    m.key(key(K::Tab));
    assert_eq!(m.source, 1);
    m.navigate(2, Panel::Main);
    assert_eq!(m.player_id, Some(9));
    m.key(KeyEvent::new(K::Char('p'), M::CONTROL));
    assert!(m.player_fullscreen);
    assert_eq!(m.state, State::Search);
    m.key(key(K::Up));
    assert_eq!(m.volume, 85);
    m.key(key(K::Char('q')));
    assert_eq!(m.player_id, None);
    assert!(!m.quit);
    m.key(key(K::Esc));
    set_input(&mut m.search, "q");
    m.key(key(K::Enter));
    assert!(m.quit);
    Ok(())
}
fn until(app: &mut Runtime, predicate: impl Fn(&Model) -> bool) -> Result {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        app.drain();
        if predicate(&app.model) {
            return Ok(());
        }
        if Instant::now() > until {
            return Err(format!("timeout {:?}: {}", app.model.state, app.model.status).into());
        }
        thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn actual_workers_search_play_controls_download_and_shutdown() -> Result {
    let (root, mut m) = setup()?;
    m.resize(120, 30);
    let mpv = root.path().join("mpv");
    fs::write(&mpv, include_str!("fake_mpv.py"))?;
    fs::set_permissions(&mpv, fs::Permissions::from_mode(0o755))?;
    let yt = root.path().join("yt-dlp");
    let destination = root.path().join("Music/download.mp3");
    let dest = serde_json::to_string(&destination.to_string_lossy())?;
    fs::write(
        &yt,
        format!(
            "#!/usr/bin/python3\nimport sys,json,time,pathlib\nif any('search30:' in a for a in sys.argv):\n print(json.dumps({{'title':'Faixa remota','uploader':'Artista','duration':180,'webpage_url':'https://example.invalid/1'}}))\nelse:\n print('music-progress:50%|1 MiB/s|ETA 1',flush=True)\n time.sleep(.1)\n p=pathlib.Path({dest});p.parent.mkdir(parents=True,exist_ok=True);p.write_bytes(b'audio')\n print(str(p),flush=True)\n"
        ),
    )?;
    fs::set_permissions(&yt, fs::Permissions::from_mode(0o755))?;
    let mut app = Runtime::new(m);
    app.search_backend.program = yt;
    app.player_backend.program = mpv;
    let effects = app.model.start_search("teste");
    app.dispatch(effects);
    until(&mut app, |m| m.state == State::Results)?;
    assert_eq!(app.model.tracks.len(), 1);
    app.key(key(K::Enter));
    until(&mut app, |m| m.player_id.is_some())?;
    assert_eq!(app.model.state, State::Results);
    assert_eq!(app.model.last_query, "teste");
    let socket = app
        .model
        .player
        .as_ref()
        .ok_or("session")?
        .socket_path()
        .to_path_buf();
    assert!(socket.exists());
    assert_eq!(history::load_play_history(&app.model.paths)?.len(), 1);
    app.key(key(K::Char(' ')));
    until(&mut app, |m| m.paused)?;
    assert_eq!(app.model.state, State::Results);
    app.key(KeyEvent::new(K::Char('p'), M::CONTROL));
    assert!(app.model.player_fullscreen);
    assert_eq!(app.model.state, State::Results);
    app.key(key(K::Char('S')));
    until(&mut app, |m| m.bass && !m.bass_pending)?;
    app.key(key(K::Char('d')));
    until(&mut app, |m| m.downloads.values().any(|d| d.done))?;
    assert!(destination.exists());
    app.model.resize(80, 24);
    app.model.queue.push(track(2));
    app.key(key(K::Char('q')));
    until(&mut app, |m| {
        m.player_id.is_some() && m.current.as_ref().is_some_and(|t| t.title == "Faixa 2")
    })?;
    assert!(app.model.player_fullscreen);
    assert_eq!(app.model.state, State::Results);
    let next_socket = app
        .model
        .player
        .as_ref()
        .ok_or("next session")?
        .socket_path()
        .to_path_buf();
    app.key(key(K::Esc));
    assert!(!app.model.player_fullscreen);
    assert_eq!(app.model.state, State::Results);
    app.shutdown()?;
    assert!(!socket.exists());
    assert!(!next_socket.exists());
    assert_eq!(config::load_config(&app.model.paths)?.volume, Some(80));
    Ok(())
}
#[test]
fn shutdown_waits_for_canceled_superseded_workers() -> Result {
    let (root, m) = setup()?;
    let yt = root.path().join("yt-dlp");
    fs::write(&yt, "#!/bin/sh\nexec sleep 30\n")?;
    fs::set_permissions(&yt, fs::Permissions::from_mode(0o755))?;
    let mut app = Runtime::new(m);
    app.search_backend.program = yt;
    let effects = app.model.start_search("long");
    let canceled_task = app.model.search_task.as_ref().ok_or("task")?.clone();
    app.dispatch(effects);
    thread::sleep(Duration::from_millis(40));
    app.key(key(K::Esc));
    assert_eq!(app.model.state, State::Search);
    assert_eq!(app.model.search_id, 2);
    let before = Instant::now();
    app.shutdown()?;
    assert!(before.elapsed() < Duration::from_secs(4));
    assert!(canceled_task.is_finished());
    Ok(())
}

#[test]
fn shutdown_waits_for_resource_cleanup_already_owned_by_watcher() -> Result {
    use music_player::port::task::TaskControl;
    use music_search::port::process::Cancellation;
    use std::sync::mpsc;
    let control = TaskControl::new(Cancellation::default());
    let (start_tx, start_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    control.set_resource_cleanup(move || {
        let _ = start_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(2));
    });
    control.finish();
    let watcher = control.clone();
    let worker = thread::spawn(move || watcher.cleanup_unadopted_resource());
    start_rx.recv_timeout(Duration::from_secs(1))?;
    let waiter = thread::spawn(move || {
        control.cancel_and_wait(Duration::from_secs(1));
        let _ = done_tx.send(());
    });
    thread::sleep(Duration::from_millis(30));
    assert!(done_rx.try_recv().is_err());
    release_tx.send(())?;
    done_rx.recv_timeout(Duration::from_secs(1))?;
    worker.join().map_err(|_| "watcher panic")?;
    waiter.join().map_err(|_| "waiter panic")?;
    Ok(())
}
#[test]
fn sync_workers_report_private_local_playback_and_final_stop() -> Result {
    use music_sync::port::music_sync::UpdateKind;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
    };
    let (_root, mut m) = setup()?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let server = thread::spawn(
        move || -> std::result::Result<Vec<serde_json::Value>, String> {
            let mut events = Vec::new();
            for _ in 0..3 {
                let (conn, _) = listener.accept().map_err(|e| e.to_string())?;
                conn.set_read_timeout(Some(Duration::from_secs(3)))
                    .map_err(|e| e.to_string())?;
                let mut r = BufReader::new(conn);
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).map_err(|e| e.to_string())?;
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        length = v
                            .trim()
                            .parse()
                            .map_err(|e: std::num::ParseIntError| e.to_string())?;
                    }
                }
                let mut bytes = vec![0; length];
                r.read_exact(&mut bytes).map_err(|e| e.to_string())?;
                events.push(serde_json::from_slice(&bytes).map_err(|e| e.to_string())?);
                r.get_mut()
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                    .map_err(|e| e.to_string())?;
            }
            Ok(events)
        },
    );
    m.sync_config = music_storage::port::config::MusicSyncConfig {
        api_url: format!("http://{address}"),
        token: "a".repeat(64),
        ..Default::default()
    };
    m.current = Some(Track {
        url: "/home/private/Music/song.mp3".into(),
        source: 2,
        ..track(1)
    });
    m.player_id = Some(7);
    let mut app = Runtime::new(m);
    app.sync(UpdateKind::Other);
    app.model.paused = true;
    app.sync(UpdateKind::Other);
    app.shutdown()?;
    let mut events = server.join().map_err(|_| "API fixture panic")??;
    events.sort_by_key(|e| e["sequence"].as_i64());
    assert_eq!(events.len(), 3);
    assert_eq!(events[0]["playing"], true);
    assert_eq!(events[1]["playing"], false);
    assert_eq!(events[2]["playing"], false);
    assert!(events.iter().all(|e| e["url"] == ""));
    Ok(())
}

#[test]
fn remote_search_home_does_not_present_history_as_results() -> Result {
    let (_root, mut m) = setup()?;
    m.play_history = vec![Track {
        title: "ARQUIVO_LOCAL_TESTE".into(),
        source: 2,
        ..track(1)
    }];
    for source in [0, 1] {
        m.source = source;
        m.state = State::Search;
        let mut terminal = Terminal::new(TestBackend::new(120, 30))?;
        terminal.draw(|f| {
            view::render(f, &m);
        })?;
        let screen: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(!screen.contains("ARQUIVO_LOCAL_TESTE"));
        assert!(screen.contains("Pesquise uma faixa"));
        set_input(&mut m.search, "1");
        assert!(
            matches!(m.key(key(K::Enter)).as_slice(), [Effect::Search { query, source: s, .. }] if query == "1" && *s == source)
        );
    }
    m.key(key(K::F(4)));
    assert_eq!(m.state, State::Results);
    assert_eq!(m.tracks[0].title, "ARQUIVO_LOCAL_TESTE");
    assert!(
        matches!(m.key(key(K::Enter)).as_slice(), [Effect::Start { track, .. }] if track.source == 2)
    );
    Ok(())
}

#[test]
fn lists_fill_terminal_height_and_resize_keeps_visible_position() -> Result {
    let (_root, mut m) = setup()?;
    m.state = State::Results;
    m.tracks = (1..=80).map(track).collect();
    m.resize(120, 30);
    assert_eq!(m.result_range(), (0, 25));
    assert_eq!(m.local_size(), 25);
    let mut terminal = Terminal::new(TestBackend::new(120, 30))?;
    terminal.draw(|f| {
        view::render(f, &m);
    })?;
    let screen: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(screen.contains("Faixa 25"));
    assert!(!screen.contains("Faixa 26"));
    m.key(key(K::Down));
    assert_eq!(m.selected(false), Some(1));
    assert_eq!(m.result_range(), (0, 25));
    m.key(key(K::PageDown));
    assert_eq!(m.selected(false), Some(26));
    assert_eq!(m.result_range(), (25, 50));
    m.resize(120, 50);
    let (start, end) = m.result_range();
    assert!(start <= 26 && end > 26);
    assert_eq!(end - start, 45);
    assert_eq!(m.selected(false), Some(26));
    m.key(key(K::PageDown));
    assert_eq!(m.result_range(), (45, 80));
    let effects = m.key(key(K::Enter));
    assert!(
        matches!(effects.as_slice(), [Effect::Start { track, .. }] if track.title == "Faixa 72")
    );
    Ok(())
}

#[test]
fn library_root_opens_folders_and_subfolders_open_files() -> Result {
    let (root, mut m) = setup()?;
    let library = root.path().join("library");
    fs::create_dir_all(library.join("Album/Subpasta"))?;
    fs::write(library.join("Album/faixa.mp3"), b"fixture")?;
    m.source = 2;
    m.set_local_dir(library.to_str().ok_or("path")?);
    assert!(m.show_folders);
    assert_eq!(m.folders.len(), 1);
    set_input(&mut m.search, "1");
    assert!(m.key(key(K::Enter)).is_empty());
    assert_eq!(m.browse_dir, library.join("Album"));
    assert!(!m.show_folders);
    assert_eq!(m.local_tracks.len(), 1);
    m.key(KeyEvent::new(K::Char('s'), M::CONTROL));
    assert!(m.show_folders);
    m.key(KeyEvent::new(K::Char('f'), M::CONTROL));
    assert!(!m.show_folders);
    m.navigate(0, Panel::Main);
    m.navigate(2, Panel::Main);
    assert!(!m.show_folders);
    m.open_root();
    assert!(m.show_folders);
    m.key(KeyEvent::new(K::Char('f'), M::CONTROL));
    assert!(!m.show_folders);
    m.navigate(2, Panel::Main);
    assert!(!m.show_folders);
    let paths = m.paths.clone();
    let loaded = Model::load(paths, root.path().into());
    assert!(loaded.show_folders);
    Ok(())
}

#[test]
fn player_progress_uses_width_without_persistent_help_bars() -> Result {
    let (_root, mut m) = setup()?;
    m.current = Some(track(1));
    m.player_id = Some(9);
    m.state = State::Playing;
    m.pos = 60.0;
    m.duration = 240.0;
    m.resize(120, 30);
    let mut terminal = Terminal::new(TestBackend::new(120, 30))?;
    terminal.draw(|f| {
        view::render(f, &m);
    })?;
    let screen: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(screen.contains("1:00"));
    assert!(screen.contains("4:00"));
    assert!(screen.contains(&"━".repeat(7)));
    assert!(!screen.contains("Space pausa"));
    assert!(!screen.contains("Ctrl+C sair"));
    m.key(key(K::F(8)));
    terminal.draw(|f| {
        view::render(f, &m);
    })?;
    let help: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(help.contains("Ctrl+S"));
    Ok(())
}

#[test]
fn browser_arrows_open_folders_select_files_and_return_to_parent() -> Result {
    let (root, mut m) = setup()?;
    let library = root.path().join("library");
    fs::create_dir_all(library.join("Album"))?;
    fs::write(library.join("Album/a.mp3"), b"fixture")?;
    fs::write(library.join("Album/b.mp3"), b"fixture")?;
    m.source = 2;
    m.set_local_dir(library.to_str().ok_or("path")?);
    m.key(key(K::Right));
    assert_eq!(m.browse_dir, library.join("Album"));
    assert!(!m.show_folders);
    m.key(key(K::Down));
    assert_eq!(m.selected(true), Some(1));
    let effects = m.key(key(K::Enter));
    assert!(
        matches!(effects.as_slice(), [Effect::Start { track, .. }] if track.source == 2 && track.url.ends_with("b.mp3"))
    );
    m.cancel_foreground();
    m.key(key(K::Left));
    assert_eq!(m.browse_dir, library);
    assert!(m.show_folders);
    assert_eq!(m.selected(true), Some(0));
    m.key(key(K::Left));
    assert_eq!(m.browse_dir, m.local_dir);
    Ok(())
}

#[test]
fn right_player_buttons_preserve_browser_and_query() -> Result {
    let (_root, mut m) = setup()?;
    m.resize(120, 30);
    m.state = State::Results;
    m.current = Some(track(1));
    m.player_id = Some(9);
    set_input(&mut m.search, "busca preservada");
    let mut terminal = Terminal::new(TestBackend::new(120, 30))?;
    let mut hits = Vec::new();
    terminal.draw(|f| {
        hits = view::render(f, &m);
    })?;
    let (rect, code) = hits
        .iter()
        .find_map(|(rect, hit)| match hit {
            view::Hit::Player(key) if key.code == K::Char(' ') => Some((rect, key)),
            _ => None,
        })
        .ok_or("pause button")?;
    assert!(rect.x >= 90);
    assert!(!m.player_key(*code).is_empty());
    assert!(m.paused);
    assert_eq!(m.state, State::Results);
    assert_eq!(m.search.value(), "busca preservada");
    Ok(())
}

#[test]
fn returning_to_folder_restores_its_name_and_selected_song() -> Result {
    let (root, mut m) = setup()?;
    let library = root.path().join("Music");
    for name in ["Axé", "Funk", "MPB"] {
        fs::create_dir_all(library.join(name))?;
    }
    for i in 0..30 {
        fs::write(
            library.join("Funk").join(format!("track-{i:02}.mp3")),
            b"fixture",
        )?;
    }
    m.source = 2;
    m.resize(120, 30);
    m.set_local_dir(library.to_str().ok_or("path")?);
    m.set_cursor(true, 1);
    assert_eq!(m.local_selected_path(), Some(library.join("Funk")));
    m.key(key(K::Right));
    m.set_cursor(true, 12);
    let selected = m.local_selected_path().ok_or("song")?;
    m.status = "mensagem de status".into();
    assert_eq!(m.local_selected_path(), Some(selected.clone()));
    m.resize(120, 24);
    assert_eq!(m.local_selected_path(), Some(selected.clone()));
    m.key(key(K::Left));
    assert_eq!(m.local_selected_path(), Some(library.join("Funk")));
    m.key(key(K::Right));
    assert_eq!(m.local_selected_path(), Some(selected.clone()));
    fs::write(library.join("Funk/00-new.mp3"), b"fixture")?;
    m.refresh_local()?;
    assert_eq!(m.local_selected_path(), Some(selected.clone()));
    assert_eq!(m.selected(true), Some(13));
    m.navigate(0, Panel::Main);
    m.navigate(2, Panel::Main);
    assert_eq!(m.local_selected_path(), Some(selected.clone()));
    m.switch_local_view(true);
    m.switch_local_view(false);
    assert_eq!(m.local_selected_path(), Some(selected.clone()));
    m.open_root();
    fs::create_dir(library.join("A-new"))?;
    m.refresh_local()?;
    assert_eq!(m.local_selected_path(), Some(library.join("Funk")));
    m.open_selected();
    assert_eq!(m.local_selected_path(), Some(selected));
    Ok(())
}

#[test]
fn preview_follows_highlighted_subfolder_without_entering_it() -> Result {
    let (root, mut m) = setup()?;
    let library = root.path().join("Music");
    for name in ["Funk", "MPB"] {
        fs::create_dir_all(library.join(name))?;
    }
    fs::write(library.join("Funk/baile.mp3"), b"fixture")?;
    fs::write(library.join("MPB/oceano.flac"), b"fixture")?;
    m.source = 2;
    m.resize(120, 30);
    m.set_local_dir(library.to_str().ok_or("path")?);
    let mut app = Runtime::new(m);
    until(&mut app, |m| {
        m.preview_dir.as_deref() == Some(library.join("Funk").as_path()) && !m.preview_loading
    })?;
    assert!(
        app.model
            .preview_entries
            .iter()
            .any(|(p, _)| p.ends_with("baile.mp3"))
    );
    app.key(key(K::Down));
    until(&mut app, |m| {
        m.preview_dir.as_deref() == Some(library.join("MPB").as_path()) && !m.preview_loading
    })?;
    assert!(
        app.model
            .preview_entries
            .iter()
            .any(|(p, _)| p.ends_with("oceano.flac"))
    );
    assert!(
        !app.model
            .preview_entries
            .iter()
            .any(|(p, _)| p.ends_with("baile.mp3"))
    );
    assert_eq!(app.model.browse_dir, library);
    app.shutdown()?;
    Ok(())
}

#[test]
fn fullscreen_and_global_volume_keep_browser_context_and_fit_small_screens() -> Result {
    let (_root, mut m) = setup()?;
    m.resize(120, 30);
    m.state = State::Results;
    m.tracks = (1..=30).map(track).collect();
    m.current = Some(track(1));
    m.player_id = Some(9);
    m.set_cursor(false, 12);
    set_input(&mut m.search, "busca preservada");
    m.key(KeyEvent::new(K::Up, M::ALT));
    assert_eq!(m.volume, 85);
    assert!(!m.player_fullscreen);
    assert_eq!(m.selected(false), Some(12));
    m.key(KeyEvent::new(K::Char('p'), M::CONTROL));
    assert!(m.player_fullscreen);
    let restart = m.key(key(K::Char('r')));
    assert!(
        matches!(restart.as_slice(), [Effect::Control { command, .. }] if command == &serde_json::json!(["seek",0,"absolute"]).as_array().unwrap().to_vec())
    );
    m.key(KeyEvent::new(K::Char('s'), M::CONTROL));
    assert!(!m.bass);
    for width in [1, 20, 40, 80, 120] {
        for height in [1, 6, 12, 24, 30] {
            m.resize(width, height);
            let mut terminal = Terminal::new(TestBackend::new(width, height))?;
            let mut hits = Vec::new();
            terminal.draw(|f| {
                hits = view::render(f, &m);
            })?;
            assert!(
                hits.iter().all(|(_, hit)| !matches!(
                    hit,
                    view::Hit::Select(..) | view::Hit::Navigate(..)
                ))
            );
        }
    }
    m.key(key(K::Esc));
    assert!(!m.player_fullscreen);
    assert_eq!(m.state, State::Results);
    assert_eq!(m.selected(false), Some(12));
    assert_eq!(m.search.value(), "busca preservada");
    Ok(())
}
