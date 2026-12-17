use super::model::*;
use crossterm::event::{Event, KeyCode as K, KeyEvent, KeyEventKind, KeyModifiers as M};
use music_search::port::local;
use music_storage::port::{
    config,
    history::{self, SOURCE_LOCAL, Track},
};
use serde_json::json;
use std::time::Duration;
use tui_input::backend::crossterm::EventHandler;
impl Model {
    pub fn update(&mut self, message: Message) -> Vec<Effect> {
        match message {
            Message::Search {
                id,
                tracks,
                query,
                error,
                canceled,
            } => {
                if id != self.search_id {
                    return vec![];
                }
                self.search_task = None;
                if canceled {
                    if self.state == State::Searching {
                        self.state = State::Search;
                        self.set_status("busca cancelada", false);
                    }
                    return vec![];
                }
                if tracks.is_empty() {
                    self.state = State::Search;
                    self.set_status(
                        error.map_or_else(
                            || format!("nenhum resultado para {query:?}"),
                            |e| format!("erro na busca: {e}"),
                        ),
                        true,
                    );
                    if !self.status.starts_with("erro") {
                        self.status_error = false;
                    }
                    return vec![];
                }
                self.tracks = tracks;
                self.last_query = query.clone();
                self.result_page = 0;
                self.result_cursor = None;
                let (h, err) = history::save_history(&self.paths, &self.history, &query);
                self.history = h;
                self.history_pos = -1;
                self.state = State::Results;
                self.panel = Panel::Main;
                set_input(&mut self.selection, "");
                if let Some(e) = error {
                    self.set_status(format!("resultados parciais: {e}"), true);
                } else if let Some(e) = err {
                    self.set_status(
                        format!("resultados encontrados; histórico não foi salvo: {e}"),
                        true,
                    );
                } else {
                    self.set_status("", false);
                }
            }
            Message::Ready {
                id,
                session,
                control,
            } => {
                if id != self.player_req {
                    control.cancel_only();
                    return vec![Effect::Stop(session)];
                }
                control.adopt_resource();
                self.player_task = None;
                self.player_id = Some(session.id());
                self.current = Some(session.track().clone());
                self.paused = false;
                self.bass_pending = false;
                let (h, e) = history::save_play_history(
                    &self.paths,
                    &self.play_history,
                    session.track().clone(),
                );
                self.play_history = h;
                let (state, panel) = self
                    .browse_after_start
                    .take()
                    .unwrap_or((State::Playing, Panel::Main));
                self.state = state;
                self.panel = panel;
                self.player = Some(session);
                if let Some(e) = e {
                    self.set_status(format!("tocando; histórico não foi salvo: {e}"), true);
                } else {
                    self.set_status("", false);
                }
                return vec![Effect::Poll(id)];
            }
            Message::PlayerError {
                id,
                track,
                error,
                canceled,
            } => {
                if id != self.player_req {
                    return vec![];
                }
                self.player_task = None;
                self.clear_player();
                if let Some((state, panel)) = self.browse_after_start.take() {
                    self.state = state;
                    self.panel = panel;
                }
                if canceled {
                    if self.state == State::Loading {
                        if !(self.side_player() || self.player_fullscreen)
                            || !matches!(self.state, State::Search | State::Results)
                        {
                            self.state = State::Search;
                        }
                        self.set_status("carregamento cancelado", false);
                    }
                    return vec![];
                }
                let text = format!(
                    "não foi possível tocar {:?}: {error}",
                    truncate(&track.title, 40)
                );
                self.set_status(&text, true);
                if !self.queue.is_empty() {
                    let effects = self.play_next();
                    self.set_status(format!("{text}; tentando a próxima"), true);
                    return effects;
                }
                if !(self.side_player() || self.player_fullscreen)
                    || !matches!(self.state, State::Search | State::Results)
                {
                    self.state = State::Search;
                }
            }
            Message::Ended { id, error } => {
                if self.player_id != Some(id) {
                    return vec![];
                }
                self.clear_player();
                if let Some(e) = error {
                    self.set_status(format!("player encerrou com erro: {e}"), true);
                }
                if !self.queue.is_empty() {
                    return self.play_next();
                }
                if !(self.side_player() || self.player_fullscreen)
                    || !matches!(self.state, State::Search | State::Results)
                {
                    self.state = State::Search;
                }
            }
            Message::Status {
                id,
                pos,
                duration,
                paused,
                volume,
                error,
            } => {
                if self.player_id != Some(id) {
                    return vec![];
                }
                if let Some(e) = error {
                    self.set_status(format!("falha ao consultar player: {e}"), true);
                } else {
                    self.pos = pos;
                    self.duration = duration;
                    self.paused = paused;
                    self.volume = volume;
                }
                return vec![Effect::SchedulePoll(id)];
            }
            Message::Control {
                id,
                action,
                error,
                bass,
            } => {
                if self.player_id != Some(id) {
                    return vec![];
                }
                if let Some(enabled) = bass {
                    self.bass_pending = false;
                    if let Some(e) = error {
                        self.bass = !enabled;
                        self.set_status(format!("falha ao alterar graves: {e}"), true);
                    } else {
                        self.set_status(
                            if enabled {
                                "reforço de graves ligado (+5 dB)"
                            } else {
                                "reforço de graves desligado"
                            },
                            false,
                        );
                    }
                } else if let Some(e) = error {
                    self.set_status(format!("falha em {action}: {e}"), true);
                }
            }
            Message::Download {
                id,
                track,
                path,
                error,
                canceled,
            } => {
                let Some(d) = self.downloads.get_mut(&id) else {
                    return vec![];
                };
                if d.track.url != track.url {
                    return vec![];
                }
                d.done = true;
                d.path = path.clone();
                d.error = error.clone();
                d.control = None;
                if canceled {
                    d.status = "cancelado".into();
                    self.set_status(
                        format!("download cancelado: {}", truncate(&track.title, 40)),
                        false,
                    );
                } else if let Some(e) = error {
                    d.status = format!("erro: {e}");
                    self.set_status(format!("erro no download: {e}"), true);
                } else {
                    d.status = format!("✓ salvo em {path}");
                    self.status = d.status.clone();
                    self.status_error = false;
                    if self.local_configured
                        && let Err(e) = self.refresh_local()
                    {
                        self.status +=
                            &format!("; biblioteca local não pôde ser atualizada: {}", line(&e));
                        self.status_error = true;
                    }
                }
            }
            Message::Progress { id, status, closed } => {
                let Some(d) = self.downloads.get_mut(&id) else {
                    return vec![];
                };
                if d.done || closed {
                    return vec![];
                }
                d.status = format!("baixando {} · {status}", truncate(&d.track.title, 35));
                self.status = d.status.clone();
                self.status_error = false;
            }
            Message::SyncDone(error) => {
                if let Some(e) = error {
                    self.set_status(e, true);
                }
            }
        }
        vec![]
    }
    fn clear_player(&mut self) {
        self.player = None;
        self.player_id = None;
        self.current = None;
        self.pos = 0.0;
        self.duration = 0.0;
        self.paused = false;
        self.bass_pending = false;
    }
    pub fn key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if key.kind == KeyEventKind::Release {
            return vec![];
        }
        if key.kind == KeyEventKind::Repeat
            && !matches!(
                key.code,
                K::Up | K::Down | K::Left | K::Right | K::Backspace | K::Delete | K::Char(_)
            )
        {
            return vec![];
        }
        if key.modifiers.contains(M::CONTROL) && key.code == K::Char('c') {
            self.cancel_operations();
            self.quit = true;
            return vec![];
        }
        if key.modifiers.contains(M::CONTROL) && key.code == K::Char('p') {
            if key.kind != KeyEventKind::Repeat {
                self.player_fullscreen = !self.player_fullscreen;
                self.help = false;
            }
            return vec![];
        }
        if key.modifiers.contains(M::ALT)
            && matches!(
                key.code,
                K::Up | K::Down | K::Left | K::Right | K::Char(' ') | K::Char('s')
            )
        {
            if key.kind == KeyEventKind::Repeat
                && !matches!(key.code, K::Up | K::Down | K::Left | K::Right)
            {
                return vec![];
            }
            return self.media_key(KeyEvent::new(key.code, M::NONE));
        }
        if let K::F(n) = key.code {
            if (1..=6).contains(&n) {
                self.player_fullscreen = false;
            }
            match n {
                1..=3 => self.navigate(i64::from(n - 1), Panel::Main),
                4 => {
                    self.navigate(self.source, Panel::History);
                    self.show_history();
                }
                5 => self.navigate(self.source, Panel::Queue),
                6 => self.navigate(self.source, Panel::Downloads),
                7 => self.player_fullscreen = !self.player_fullscreen,
                8 => self.help = !self.help,
                _ => {}
            }
            return vec![];
        }
        if self.help {
            if key.code == K::Esc {
                self.help = false;
            }
            return vec![];
        }
        if self.player_fullscreen {
            if key.modifiers.contains(M::CONTROL) {
                return vec![];
            }
            if matches!(key.code, K::Esc | K::Char('p')) {
                self.player_fullscreen = false;
                return vec![];
            }
            if key.kind == KeyEventKind::Repeat
                && !matches!(
                    key.code,
                    K::Up | K::Down | K::Left | K::Right | K::Char('+') | K::Char('-')
                )
            {
                return vec![];
            }
            let code = match key.code {
                K::Char('+') | K::Char('=') => K::Up,
                K::Char('-') => K::Down,
                other => other,
            };
            return self.media_key(KeyEvent::new(code, M::NONE));
        }
        if key.kind == KeyEventKind::Repeat
            && self.state == State::Playing
            && !matches!(key.code, K::Up | K::Down | K::Left | K::Right)
        {
            return vec![];
        }
        match self.state {
            State::Search => self.search_key(key),
            State::Results => self.results_key(key),
            State::Playing => self.player_key(key),
            State::Searching | State::Loading => {
                if key.code == K::Esc {
                    self.cancel_foreground();
                }
                vec![]
            }
        }
    }
    pub fn cancel_foreground(&mut self) {
        match self.state {
            State::Searching => {
                if let Some(t) = self.search_task.take() {
                    t.cancel_only();
                }
                self.search_id = self.search_id.wrapping_add(1);
                self.set_status("busca cancelada", false);
            }
            State::Loading => {
                if let Some(t) = self.player_task.take() {
                    t.cancel_only();
                }
                self.player_req = self.player_req.wrapping_add(1);
                self.current = None;
                self.set_status("carregamento cancelado", false);
            }
            _ => {}
        }
        self.state = State::Search;
    }
    pub fn navigate(&mut self, source: i64, panel: Panel) {
        if matches!(self.state, State::Searching | State::Loading) {
            self.cancel_foreground();
        }
        self.state = State::Search;
        self.source = source;
        self.panel = panel;
        self.history_pos = -1;
        set_input(&mut self.search, "");
        if source == SOURCE_LOCAL
            && self.local_configured
            && let Err(e) = self.refresh_local()
        {
            self.set_status(
                format!("biblioteca local não pôde ser lida: {}", line(&e)),
                true,
            );
        }
    }
    fn search_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if key.modifiers.contains(M::CONTROL)
            && self.source == SOURCE_LOCAL
            && self.local_configured
        {
            match key.code {
                K::Char('s') => {
                    self.switch_local_view(true);
                    return vec![];
                }
                K::Char('f') => {
                    self.switch_local_view(false);
                    return vec![];
                }
                _ => {}
            }
        }
        match key.code {
            K::Tab => {
                self.source = local::next_source(self.source);
                self.panel = Panel::Main;
                self.history_pos = -1;
                self.set_status("", false);
                if self.source == SOURCE_LOCAL
                    && self.local_configured
                    && let Err(e) = self.refresh_local()
                {
                    self.set_status(
                        format!("biblioteca local não pôde ser lida: {}", line(&e)),
                        true,
                    );
                }
            }
            K::Up
            | K::Down
            | K::PageUp
            | K::PageDown
            | K::Home
            | K::End
            | K::Left
            | K::Right
            | K::Enter
                if self.source == SOURCE_LOCAL
                    && self.local_configured
                    && self.panel == Panel::Main
                    && self.search.value().is_empty() =>
            {
                match key.code {
                    K::Up => self.move_cursor(true, -1),
                    K::Down => self.move_cursor(true, 1),
                    K::PageUp => self.move_cursor(true, -(self.local_size() as isize)),
                    K::PageDown => self.move_cursor(true, self.local_size() as isize),
                    K::Home => self.set_cursor(true, 0),
                    K::End => self.set_cursor(true, self.local_count().saturating_sub(1)),
                    K::Left => self.open_parent(),
                    K::Right if self.show_folders => {
                        self.open_selected();
                    }
                    K::Enter => return self.open_selected(),
                    _ => {}
                }
            }
            K::Up
                if self.source != SOURCE_LOCAL
                    && (self.search.value().is_empty() || self.history_pos >= 0) =>
            {
                if !self.history.is_empty() {
                    self.history_pos = (self.history_pos + 1).min(self.history.len() as i64 - 1);
                    set_input(
                        &mut self.search,
                        self.history[self.history_pos as usize].clone(),
                    );
                }
            }
            K::Down if self.source != SOURCE_LOCAL && self.history_pos >= 0 => {
                if self.history_pos > 0 {
                    self.history_pos -= 1;
                    set_input(
                        &mut self.search,
                        self.history[self.history_pos as usize].clone(),
                    );
                } else {
                    self.history_pos = -1;
                    set_input(&mut self.search, "");
                }
            }
            K::Char(' ') if self.player_id.is_some() && self.search.value().is_empty() => {
                self.paused = !self.paused;
                return self.control(
                    "pausar/retomar",
                    vec![json!("set_property"), json!("pause"), json!(self.paused)],
                    None,
                );
            }
            K::Enter => return self.submit(),
            _ => {
                self.edit(key, false);
                if !matches!(key.code, K::Up | K::Down) {
                    self.history_pos = -1;
                }
            }
        }
        vec![]
    }
    fn results_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        match key.code {
            K::Char(' ')
                if self.player_id.is_some() && self.selection.value().trim().is_empty() =>
            {
                return self.player_key(key);
            }
            K::Esc => {
                self.state = State::Search;
            }
            K::Up => self.move_cursor(false, -1),
            K::Down => self.move_cursor(false, 1),
            K::PageUp => self.move_cursor(false, -(self.result_size() as isize)),
            K::PageDown => self.move_cursor(false, self.result_size() as isize),
            K::Home => self.set_cursor(false, 0),
            K::End => self.set_cursor(false, self.tracks.len().saturating_sub(1)),
            K::Enter => {
                let mut choice = self.selection.value().trim().to_owned();
                if choice.is_empty() {
                    let (start, end) = self.result_range();
                    if end == 0 {
                        return vec![];
                    }
                    choice = (self.selected(false).unwrap_or(start) + 1).to_string();
                }
                return self.select(&choice);
            }
            _ => self.edit(key, true),
        }
        vec![]
    }
    fn edit(&mut self, key: KeyEvent, selection: bool) {
        let input = if selection {
            &mut self.selection
        } else {
            &mut self.search
        };
        let before = input.clone();
        input.handle_event(&Event::Key(key));
        let limit = if selection { 50 } else { 200 };
        if input.value().chars().count() > limit {
            *input = before;
        }
    }
    pub fn paste(&mut self, text: &str) {
        if !matches!(self.state, State::Search | State::Results) {
            return;
        }
        let selection = self.state == State::Results;
        for ch in line(text).chars() {
            self.edit(KeyEvent::new(K::Char(ch), M::NONE), selection);
        }
    }
    pub fn submit(&mut self) -> Vec<Effect> {
        let mut query = self.search.value().trim().to_owned();
        if query.is_empty() {
            if let Some(id) = self.player_id {
                self.state = State::Playing;
                self.panel = Panel::Main;
                return vec![Effect::Poll(id)];
            }
            return vec![];
        }
        let lower = query.to_lowercase();
        match lower.as_str() {
            "q" | "sair" | "exit" | "quit" | ":q" | ":sair" => {
                self.cancel_operations();
                self.quit = true;
                return vec![];
            }
            "fila" | ":fila" => {
                set_input(&mut self.search, "");
                self.queue_summary();
                return vec![];
            }
            "historico" | "histórico" | "hist" | ":historico" | ":histórico" => {
                self.show_history();
                return vec![];
            }
            _ => {}
        }
        if self.queue_command(&query) {
            return vec![];
        }
        if lower == ":formato" || lower.starts_with(":formato ") {
            let f = lower.strip_prefix(":formato ").unwrap_or(":formato").trim();
            if !matches!(f, "mp3" | "original") {
                self.set_status("uso: :formato mp3 ou :formato original", true);
            } else {
                self.download_format = f.into();
                match config::save_config(&self.paths, &self.config()) {
                    Ok(()) => self.set_status(format!("formato de download: {f}"), false),
                    Err(e) => {
                        self.set_status(format!("formato alterado apenas nesta sessão: {e}"), true)
                    }
                }
                set_input(&mut self.search, "");
            }
            return vec![];
        }
        if matches!(
            lower.as_str(),
            ":downloads" | ":download cancelar" | ":downloads cancelar"
        ) {
            let cancel = lower.ends_with("cancelar");
            let mut active = 0;
            for d in self.downloads.values_mut() {
                if !d.done
                    && let Some(t) = &d.control
                {
                    active += 1;
                    if cancel {
                        t.cancel_only();
                        d.status = format!("cancelando {}…", truncate(&d.track.title, 35));
                    }
                }
            }
            let statuses = self
                .downloads
                .values()
                .take(3)
                .map(|d| d.status.clone())
                .collect::<Vec<_>>();
            self.set_status(
                if cancel {
                    format!("cancelando {active} download(s)")
                } else if statuses.is_empty() {
                    "nenhum download nesta sessão".into()
                } else {
                    statuses.join("  ·  ")
                },
                false,
            );
            set_input(&mut self.search, "");
            return vec![];
        }
        let mut forced = false;
        for prefix in [":buscar ", ":search "] {
            if lower.starts_with(prefix) {
                query = query[prefix.len()..].trim().into();
                forced = true;
                break;
            }
        }
        if query.is_empty() {
            self.set_status("busca vazia", true);
            return vec![];
        }
        if !forced && let Some(dir) = local::parse_music_dir_input(&query, self.source) {
            self.set_local_dir(&dir);
            return vec![];
        }
        if self.source == SOURCE_LOCAL && !self.local_configured {
            self.set_status("defina a pasta com :pasta /caminho", true);
            return vec![];
        }
        if self.source == SOURCE_LOCAL && !forced {
            if query == "0" || query.eq_ignore_ascii_case("raiz") {
                self.open_root();
                return vec![];
            }
            let (n, ok) = local::parse_local_folder_choice(&query);
            if ok {
                self.open_folder(n);
                return vec![];
            }
            if self.show_folders
                && let Ok(n) = query.parse::<i64>()
            {
                self.open_folder(n);
                return vec![];
            }
            if music_format::looks_like_selection(query.clone()).unwrap_or(false) {
                return self.local_select(&query);
            }
        }
        self.start_search(&query)
    }
    pub fn start_search(&mut self, query: &str) -> Vec<Effect> {
        let query = line(query);
        if query.is_empty() {
            self.set_status("busca vazia", true);
            return vec![];
        }
        if let Some(t) = self.search_task.take() {
            t.cancel_only();
        }
        self.search_id = self.search_id.wrapping_add(1);
        let control = self.task(Some(Duration::from_secs(30)));
        self.search_task = Some(control.clone());
        self.state = State::Searching;
        self.panel = Panel::Main;
        self.last_query = query.clone();
        self.set_status("", false);
        vec![Effect::Search {
            id: self.search_id,
            query,
            source: self.source,
            dir: self.browse_dir.clone(),
            control,
        }]
    }
    pub fn show_history(&mut self) {
        if self.play_history.is_empty() {
            set_input(&mut self.search, "");
            self.set_status("histórico vazio", false);
            return;
        }
        self.tracks = self.play_history.clone();
        self.last_query = "histórico".into();
        self.result_page = 0;
        self.result_cursor = None;
        self.state = State::Results;
        self.panel = Panel::History;
        set_input(&mut self.selection, "");
        self.set_status("", false);
    }
    pub fn select(&mut self, choice: &str) -> Vec<Effect> {
        let lower = choice.trim().to_lowercase();
        match lower.as_str() {
            "q" | "sair" | "exit" | ":q" => {
                self.cancel_operations();
                self.quit = true;
                return vec![];
            }
            "fila" | ":fila" => {
                self.queue_summary();
                set_input(&mut self.selection, "");
                return vec![];
            }
            _ => {}
        }
        if self.queue_command(choice) {
            set_input(&mut self.selection, "");
            return vec![];
        }
        if lower.starts_with('d') && lower.len() > 1 {
            set_input(&mut self.selection, "");
            match lower[1..].trim().parse::<usize>() {
                Ok(n) if n >= 1 && n <= self.tracks.len() => {
                    return self.start_download(self.tracks[n - 1].clone());
                }
                _ => self.set_status(
                    format!("download inválido; use d1 até d{}", self.tracks.len()),
                    true,
                ),
            }
            return vec![];
        }
        set_input(&mut self.selection, "");
        match music_format::parse_selection(choice.into(), self.tracks.len() as i64) {
            Ok(indices) => {
                if let Some(&index) = indices.first() {
                    self.set_cursor(false, index as usize);
                }
                self.enqueue(
                    indices
                        .into_iter()
                        .map(|i| self.tracks[i as usize].clone())
                        .collect(),
                )
            }
            Err(e) => {
                self.set_status(e, true);
                vec![]
            }
        }
    }
    pub fn enqueue(&mut self, tracks: Vec<Track>) -> Vec<Effect> {
        if tracks.is_empty() {
            return vec![];
        }
        if self.queue.len() + tracks.len() > 500 {
            self.set_status("fila limitada a 500 faixas", true);
            return vec![];
        }
        let n = tracks.len();
        self.queue.extend(tracks);
        self.set_status(format!("{n} faixa(s) adicionada(s) à fila"), false);
        if self.current.is_none() && self.player_task.is_none() {
            return self.play_next();
        }
        if !(self.side_player() || self.player_fullscreen)
            || !matches!(self.state, State::Search | State::Results)
        {
            self.state = State::Playing;
            self.panel = Panel::Main;
        }
        self.player_id
            .map_or_else(Vec::new, |id| vec![Effect::Poll(id)])
    }
    pub fn play_next(&mut self) -> Vec<Effect> {
        if self.queue.is_empty() {
            self.current = None;
            if !(self.side_player() || self.player_fullscreen)
                || !matches!(self.state, State::Search | State::Results)
            {
                self.state = State::Search;
            }
            return vec![];
        }
        let track = self.queue.remove(0);
        self.begin(track)
    }
    pub fn begin(&mut self, track: Track) -> Vec<Effect> {
        self.browse_after_start = if (self.side_player() || self.player_fullscreen)
            && matches!(self.state, State::Search | State::Results)
        {
            Some((self.state, self.panel))
        } else {
            None
        };
        let old = self.player.take();
        self.player_id = None;
        if let Some(t) = self.player_task.take() {
            t.cancel_only();
        }
        self.player_req = self.player_req.wrapping_add(1);
        let control = self.task(None);
        self.player_task = Some(control.clone());
        self.current = Some(track.clone());
        self.pos = 0.0;
        self.duration = 0.0;
        self.paused = false;
        self.bass_pending = false;
        self.state = State::Loading;
        self.panel = Panel::Main;
        vec![Effect::Start {
            id: self.player_req,
            track,
            old,
            volume: self.volume,
            bass: self.bass,
            control,
        }]
    }
    pub fn start_download(&mut self, track: Track) -> Vec<Effect> {
        if track.source == SOURCE_LOCAL {
            self.set_status("a faixa já é um arquivo local", false);
            return vec![];
        }
        if let Some(d) = self
            .download_urls
            .get(&track.url)
            .and_then(|id| self.downloads.get(id))
        {
            self.status = d.status.clone();
            self.status_error = d.error.is_some();
            return vec![];
        }
        self.download_id = self.download_id.wrapping_add(1);
        let control = self.task(Some(Duration::from_secs(300)));
        let status = format!("baixando {}…", truncate(&track.title, 50));
        self.download_urls
            .insert(track.url.clone(), self.download_id);
        self.downloads.insert(
            self.download_id,
            Download {
                track: track.clone(),
                status: status.clone(),
                path: String::new(),
                done: false,
                error: None,
                control: Some(control.clone()),
            },
        );
        self.set_status(status, false);
        vec![Effect::Download {
            id: self.download_id,
            track,
            destination: if self.local_configured {
                self.local_dir.clone()
            } else {
                local::default_music_dir(&self.home, &self.config_base)
            },
            format: self.download_format.clone(),
            control,
        }]
    }
    pub fn queue_summary(&mut self) {
        let mut parts = Vec::new();
        if let Some(t) = &self.current {
            parts.push(format!("▶ {}", truncate(&t.title, 30)));
        }
        for (i, t) in self.queue.iter().take(5).enumerate() {
            parts.push(format!("{}. {}", i + 1, truncate(&t.title, 30)));
        }
        if self.queue.len() > 5 {
            parts.push(format!("+{}", self.queue.len() - 5));
        }
        self.set_status(
            if parts.is_empty() {
                "fila vazia".into()
            } else {
                parts.join("  ·  ")
            },
            false,
        );
    }
    pub fn queue_command(&mut self, input: &str) -> bool {
        let normalized = input.to_lowercase();
        let fields: Vec<_> = normalized
            .strip_prefix(':')
            .unwrap_or(&normalized)
            .split_whitespace()
            .collect();
        if fields.first() != Some(&"fila") {
            return false;
        }
        if fields.len() == 1 {
            self.queue_summary();
            return true;
        }
        match fields[1] {
            "limpar" | "clear" => {
                let n = self.queue.len();
                self.queue.clear();
                self.set_status(format!("fila limpa ({n} removida(s))"), false);
            }
            "remover" | "remove" => {
                if fields.len() != 3 {
                    self.set_status("uso: :fila remover N", true);
                } else if let Some(i) = fields[2]
                    .parse::<usize>()
                    .ok()
                    .filter(|i| *i >= 1 && *i <= self.queue.len())
                {
                    let t = self.queue.remove(i - 1);
                    self.set_status(format!("removida: {}", truncate(&t.title, 50)), false);
                } else {
                    self.set_status(
                        format!("posição inválida na fila (1–{})", self.queue.len()),
                        true,
                    );
                }
            }
            "mover" | "move" => {
                if fields.len() != 4 {
                    self.set_status("uso: :fila mover ORIGEM DESTINO", true);
                } else {
                    let a = fields[2].parse::<usize>().ok();
                    let b = fields[3].parse::<usize>().ok();
                    match (a, b) {
                        (Some(a), Some(b))
                            if a >= 1
                                && b >= 1
                                && a <= self.queue.len()
                                && b <= self.queue.len() =>
                        {
                            let t = self.queue.remove(a - 1);
                            self.queue.insert(b - 1, t);
                            self.set_status(format!("faixa movida de {a} para {b}"), false);
                        }
                        _ => self
                            .set_status(format!("posições válidas: 1–{}", self.queue.len()), true),
                    }
                }
            }
            _ => self.set_status(
                "use :fila, :fila limpar, :fila remover N ou :fila mover A B",
                true,
            ),
        }
        true
    }
    pub fn control(
        &self,
        action: &str,
        command: Vec<serde_json::Value>,
        bass: Option<bool>,
    ) -> Vec<Effect> {
        self.player_id.map_or_else(Vec::new, |id| {
            vec![Effect::Control {
                id,
                action: action.into(),
                command,
                bass,
            }]
        })
    }
    pub fn media_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if key.code == K::Char('c') {
            self.queue.clear();
            self.set_status("fila limpa", false);
            return vec![];
        }
        if key.code == K::Char('x') {
            if !self.queue.is_empty() {
                let track = self.queue.remove(0);
                self.set_status(format!("removida: {}", truncate(&track.title, 50)), false);
            }
            return vec![];
        }
        if self.player_id.is_none() {
            if !self.queue.is_empty() && matches!(key.code, K::Char(' ' | 'q')) {
                return self.play_next();
            }
            return vec![];
        }
        if key.code == K::Char('r') {
            return self.control(
                "reiniciar faixa",
                vec![json!("seek"), json!(0), json!("absolute")],
                None,
            );
        }
        if key.code == K::Char('z') {
            let old = self.player.take();
            self.clear_player();
            self.player_req = self.player_req.wrapping_add(1);
            if self.state == State::Playing {
                self.state = State::Search;
            }
            return old.map_or_else(Vec::new, |s| vec![Effect::Stop(s)]);
        }
        let previous = (self.state, self.panel);
        let effects = self.player_key(key);
        if key.code == K::Char('q')
            && matches!(previous.0, State::Search | State::Results)
            && self.state == State::Search
        {
            self.state = previous.0;
            self.panel = previous.1;
        }
        effects
    }
    pub fn player_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if key.modifiers.contains(M::CONTROL) {
            return vec![];
        }
        if self.player_id.is_none() {
            self.state = State::Search;
            return vec![];
        }
        match key.code {
            K::Left => {
                return self.control(
                    "retroceder",
                    vec![json!("seek"), json!(-10), json!("relative")],
                    None,
                );
            }
            K::Right => {
                return self.control(
                    "avançar",
                    vec![json!("seek"), json!(10), json!("relative")],
                    None,
                );
            }
            K::Up | K::Down => {
                self.volume = (self.volume + if key.code == K::Up { 5 } else { -5 }).clamp(0, 150);
                return self.control(
                    "alterar volume",
                    vec![json!("set_property"), json!("volume"), json!(self.volume)],
                    None,
                );
            }
            K::Char(' ') => {
                self.paused = !self.paused;
                return self.control(
                    "pausar/retomar",
                    vec![json!("set_property"), json!("pause"), json!(self.paused)],
                    None,
                );
            }
            K::Char(ch) => match ch.to_ascii_lowercase() {
                'p' => {
                    self.state = State::Search;
                    set_input(&mut self.search, "");
                }
                'q' => {
                    if !self.queue.is_empty() {
                        return self.play_next();
                    }
                    let old = self.player.take();
                    self.clear_player();
                    self.state = State::Search;
                    return old.map_or_else(Vec::new, |s| vec![Effect::Stop(s)]);
                }
                'd' => {
                    if let Some(t) = self.current.clone() {
                        return self.start_download(t);
                    }
                }
                's' => {
                    if self.bass_pending {
                        self.set_status("alteração de graves em andamento", false);
                        return vec![];
                    }
                    self.bass = !self.bass;
                    self.bass_pending = true;
                    self.set_status(
                        if self.bass {
                            "ligando reforço de graves…"
                        } else {
                            "desligando reforço de graves…"
                        },
                        false,
                    );
                    return self.control(
                        "alterar reforço de graves",
                        music_player::port::player::bass_command(self.bass),
                        Some(self.bass),
                    );
                }
                'c' => {
                    self.queue.clear();
                    self.set_status("fila limpa", false);
                }
                'x' => {
                    if self.queue.is_empty() {
                        self.set_status("fila vazia", false);
                    } else {
                        let t = self.queue.remove(0);
                        self.set_status(
                            format!("removida da fila: {}", truncate(&t.title, 45)),
                            false,
                        );
                    }
                }
                _ => {}
            },
            _ => {}
        }
        vec![]
    }
}
