use super::model::*;
use music_search::port::local;
use music_storage::port::config;
impl Model {
    pub fn local_selected_path(&self) -> Option<std::path::PathBuf> {
        let index = self.selected(true)?;
        if self.show_folders {
            self.folders.get(index).map(|f| f.path.clone())
        } else {
            self.local_tracks
                .get(index)
                .map(|t| t.local_path.clone().unwrap_or_else(|| t.url.clone().into()))
        }
    }
    pub fn remember_local(&mut self) {
        if !self.local_configured {
            return;
        }
        self.local_modes
            .insert(self.browse_dir.clone(), self.show_folders);
        self.local_positions.insert(
            (self.browse_dir.clone(), self.show_folders),
            (self.local_selected_path(), self.selected(true).unwrap_or(0)),
        );
    }
    pub fn restore_local(&mut self) {
        self.show_folders = self
            .local_modes
            .get(&self.browse_dir)
            .copied()
            .unwrap_or(self.local_configured && self.browse_dir == self.local_dir);
        let (path, fallback) = self
            .local_positions
            .get(&(self.browse_dir.clone(), self.show_folders))
            .cloned()
            .unwrap_or_default();
        let index = path
            .and_then(|path| {
                if self.show_folders {
                    self.folders.iter().position(|f| f.path == path)
                } else {
                    self.local_tracks.iter().position(|t| {
                        t.local_path
                            .as_ref()
                            .map_or_else(|| std::path::Path::new(&t.url) == path, |p| p == &path)
                    })
                }
            })
            .unwrap_or(fallback);
        self.set_cursor(true, index);
    }
    pub fn switch_local_view(&mut self, folders: bool) {
        self.remember_local();
        self.local_modes.insert(self.browse_dir.clone(), folders);
        self.restore_local();
        set_input(&mut self.search, "");
    }
    fn visit_local(&mut self, dir: std::path::PathBuf) -> Result<(), String> {
        let (folders, tracks) =
            local::load_local_listing(&self.local_dir, &dir).map_err(|e| e.to_string())?;
        self.remember_local();
        self.browse_dir = dir;
        self.folders = folders;
        self.local_tracks = tracks;
        self.preview_dir = None;
        self.restore_local();
        Ok(())
    }
    pub fn refresh_local(&mut self) -> Result<(), String> {
        self.visit_local(self.browse_dir.clone())
    }
    pub fn set_local_dir(&mut self, input: &str) {
        let dir = match local::normalize_dir(input, &self.home) {
            Ok(d) => d,
            Err(_) => {
                self.set_status(format!("pasta inválida: {}", line(input)), true);
                return;
            }
        };
        let (folders, tracks) = match local::load_local_listing(&dir, &dir) {
            Ok(v) => v,
            Err(e) => {
                self.set_status(
                    format!("não foi possível ler a pasta: {}", line(&e.to_string())),
                    true,
                );
                return;
            }
        };
        let mut cfg = self.config();
        cfg.local_dir = dir.to_string_lossy().into_owned();
        if let Err(e) = config::save_config(&self.paths, &cfg) {
            self.set_status(format!("erro ao salvar pasta local: {e}"), true);
            return;
        }
        if self.local_dir != dir {
            self.local_positions.clear();
            self.local_modes.clear();
        }
        self.preview_dir = None;
        self.local_dir = dir.clone();
        self.browse_dir = dir;
        self.local_configured = true;
        self.show_folders = true;
        self.folders = folders;
        self.local_tracks = tracks;
        self.local_page = 0;
        self.local_cursor = None;
        set_input(&mut self.search, "");
        self.set_status(
            format!("pasta local definida: {}", self.local_dir.display()),
            false,
        );
    }
    pub fn open_folder(&mut self, n: i64) {
        set_input(&mut self.search, "");
        if n < 1 || n as usize > self.folders.len() {
            self.set_status(format!("pasta inválida (1–{})", self.folders.len()), true);
            return;
        }
        let dir = self.folders[n as usize - 1].path.clone();
        let parent = self.browse_dir.clone();
        self.remember_local();
        if let Err(e) = self.visit_local(dir.clone()) {
            self.set_status(
                format!("não foi possível abrir a pasta: {}", line(&e)),
                true,
            );
        } else {
            self.set_status("", false);
            self.local_modes.insert(parent.clone(), true);
            self.local_positions
                .insert((parent, true), (Some(dir), n as usize - 1));
        }
    }
    pub fn open_root(&mut self) {
        set_input(&mut self.search, "");
        if let Err(e) = self.visit_local(self.local_dir.clone()) {
            self.set_status(format!("não foi possível abrir a raiz: {}", line(&e)), true);
        }
    }
    pub fn open_parent(&mut self) {
        if self.browse_dir == self.local_dir {
            self.switch_local_view(true);
        } else if let Some(parent) = self.browse_dir.parent() {
            let dir = parent.to_path_buf();
            if let Err(e) = self.visit_local(dir) {
                self.set_status(format!("não foi possível voltar: {}", line(&e)), true);
            }
        }
    }
    pub fn open_selected(&mut self) -> Vec<Effect> {
        let Some(index) = self.selected(true) else {
            return vec![];
        };
        if self.show_folders {
            self.open_folder(index as i64 + 1);
            vec![]
        } else {
            self.local_select(&(index + 1).to_string())
        }
    }
    pub fn local_select(&mut self, choice: &str) -> Vec<Effect> {
        let lower = choice.to_lowercase();
        set_input(&mut self.search, "");
        if lower.starts_with('d') && lower.len() > 1 {
            match lower[1..].parse::<usize>() {
                Ok(n) if n >= 1 && n <= self.local_tracks.len() => {
                    self.set_status("arquivo local", false)
                }
                _ => self.set_status(
                    format!("número inválido (1–{})", self.local_tracks.len()),
                    true,
                ),
            }
            return Vec::new();
        }
        match music_format::parse_selection(choice.into(), self.local_tracks.len() as i64) {
            Ok(indices) => {
                if let Some(&index) = indices.first() {
                    self.set_cursor(true, index as usize);
                }
                self.enqueue(
                    indices
                        .into_iter()
                        .map(|i| self.local_tracks[i as usize].clone())
                        .collect(),
                )
            }
            Err(e) => {
                self.set_status(e, true);
                Vec::new()
            }
        }
    }
}
