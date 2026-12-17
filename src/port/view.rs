use super::model::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table},
};
use std::os::unix::ffi::OsStrExt;
// Use the terminal palette: pane structure and focus carry the interface.
const BG: Color = Color::Reset;
const FG: Color = Color::Gray;
const DIM: Color = Color::DarkGray;
const FOCUS: Color = Color::Cyan;
const LINE: Color = Color::DarkGray;
#[derive(Clone)]
pub enum Hit {
    Navigate(i64, Panel),
    Key(KeyEvent),
    Player(KeyEvent),
    Select(usize, bool),
}
fn text(s: &str) -> String {
    line(s)
}
fn path_label(path: &std::path::Path, home: &std::path::Path) -> String {
    text(&path.strip_prefix(home).map_or_else(
        |_| path.to_string_lossy().into_owned(),
        |p| format!("~/{}", p.display()),
    ))
}
fn paragraph(s: impl Into<Line<'static>>, area: Rect, frame: &mut Frame, style: Style) {
    frame.render_widget(Paragraph::new(s.into()).style(style), area);
}
pub fn render(frame: &mut Frame, m: &Model) -> Vec<(Rect, Hit)> {
    let area = frame.area();
    let mut hits = Vec::new();
    frame.render_widget(Block::default().style(Style::default().bg(BG).fg(FG)), area);
    let parts = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(u16::from(!m.status.is_empty())),
        Constraint::Length(if m.side_player() {
            0
        } else if area.height >= 10 {
            4
        } else {
            1
        }),
    ])
    .split(area);
    let body = parts[0];
    let mut content = body;
    if m.side_player() {
        let cols = Layout::horizontal([
            Constraint::Length(22),
            Constraint::Min(0),
            Constraint::Length(30),
        ])
        .split(body);
        sidebar(frame, m, cols[0], &mut hits);
        content = cols[1];
        right_player(frame, m, cols[2], &mut hits);
    } else if area.width >= 76 && body.height >= 8 {
        let cols = Layout::horizontal([Constraint::Length(22), Constraint::Min(0)]).split(body);
        sidebar(frame, m, cols[0], &mut hits);
        content = cols[1];
    }
    main_panel(frame, m, content, &mut hits);
    paragraph(
        text(&m.status),
        parts[1],
        frame,
        Style::default().fg(if m.status_error { Color::LightRed } else { DIM }),
    );
    footer(frame, m, parts[2], &mut hits);
    if m.player_fullscreen {
        fullscreen_player(frame, m, area, &mut hits);
    }
    if m.help {
        help(frame, area);
        hits.clear();
    }
    hits
}
fn sidebar(frame: &mut Frame, m: &Model, area: Rect, hits: &mut Vec<(Rect, Hit)>) {
    let panels = Layout::vertical([Constraint::Length(10), Constraint::Min(0)]).split(area);
    let nav = Block::bordered()
        .title(" music ")
        .border_style(Style::default().fg(LINE));
    let inner = nav.inner(panels[0]);
    frame.render_widget(nav, panels[0]);
    let entries = [
        ("YouTube", "F1", 0, Panel::Main),
        ("SoundCloud", "F2", 1, Panel::Main),
        ("Local", "F3", 2, Panel::Main),
        ("Histórico", "F4", m.source, Panel::History),
        ("Fila", "F5", m.source, Panel::Queue),
        ("Downloads", "F6", m.source, Panel::Downloads),
    ];
    let grouped = inner.height >= 8;
    if grouped {
        for (offset, label) in [(0, "fontes"), (4, "biblioteca")] {
            paragraph(
                format!(" {label}"),
                Rect::new(inner.x, inner.y + offset, inner.width, 1),
                frame,
                Style::default().fg(DIM),
            );
        }
    }
    for (i, (name, shortcut, source, panel)) in entries.into_iter().enumerate() {
        let offset = i as u16 + if grouped { 1 + u16::from(i >= 3) } else { 0 };
        if offset >= inner.height {
            break;
        }
        let active = m.panel == panel && (panel != Panel::Main || m.source == source);
        let row = Rect::new(inner.x, inner.y + offset, inner.width, 1);
        paragraph(
            Line::from(vec![
                Span::raw(format!("{} {name:<10} ", if active { ">" } else { " " })),
                Span::styled(format!("({shortcut})"), Style::default().fg(DIM)),
            ]),
            row,
            frame,
            if active {
                Style::default().fg(FOCUS).bold()
            } else {
                Style::default().fg(FG)
            },
        );
        hits.push((row, Hit::Navigate(source, panel)));
    }
    if m.side_player() {
        if m.source == 2 && m.local_configured {
            let block = Block::bordered()
                .title(" conteúdo ")
                .border_style(Style::default().fg(LINE));
            let inner = block.inner(panels[1]);
            frame.render_widget(block, panels[1]);
            let selected = m.local_selected_path();
            let label = selected.as_deref().unwrap_or(&m.browse_dir);
            let path = path_label(label, &m.home);
            let lines = Line::from(path.as_str())
                .width()
                .div_ceil(inner.width.max(1) as usize)
                .clamp(1, 3) as u16;
            let parts = Layout::vertical([
                Constraint::Length(lines),
                Constraint::Length(1),
                Constraint::Min(0),
            ])
            .split(inner);
            frame.render_widget(
                Paragraph::new(text(&path))
                    .wrap(ratatui::widgets::Wrap { trim: false })
                    .style(Style::default().fg(FOCUS)),
                parts[0],
            );
            let active = m
                .preview_entries
                .iter()
                .position(|(p, _)| Some(p) == selected.as_ref())
                .unwrap_or(0);
            let start = active.saturating_sub(parts[2].height as usize / 2);
            for (offset, (path, folder)) in m
                .preview_entries
                .iter()
                .skip(start)
                .take(parts[2].height as usize)
                .enumerate()
            {
                let name = path
                    .file_name()
                    .map(|n| music_search::port::util::line_bytes(n.as_bytes()))
                    .unwrap_or_default();
                paragraph(
                    truncate(
                        &format!(" {}{}", name, if *folder { "/" } else { "" }),
                        inner.width as usize,
                    ),
                    Rect::new(parts[2].x, parts[2].y + offset as u16, parts[2].width, 1),
                    frame,
                    Style::default().fg(if Some(path) == selected.as_ref() {
                        FOCUS
                    } else {
                        DIM
                    }),
                );
            }
            if m.preview_entries.is_empty() {
                paragraph(
                    if m.preview_error {
                        "Indisponível"
                    } else if m.preview_loading {
                        "Carregando…"
                    } else {
                        "Pasta vazia"
                    },
                    parts[2],
                    frame,
                    Style::default().fg(DIM),
                );
            }
        }
        return;
    }
    let block = Block::bordered()
        .title(format!(" fila [{}] (F5) ", m.queue.len()))
        .border_style(Style::default().fg(LINE));
    let inner = block.inner(panels[1]);
    frame.render_widget(block, panels[1]);
    if m.queue.is_empty() {
        paragraph(" (vazia)", inner, frame, Style::default().fg(DIM));
    }
    for (i, t) in m.queue.iter().take(inner.height as usize).enumerate() {
        paragraph(
            truncate(&format!(" {:>2} {}", i + 1, t.title), inner.width as usize),
            Rect::new(inner.x, inner.y + i as u16, inner.width, 1),
            frame,
            Style::default().fg(FG),
        );
    }
    hits.push((panels[1], Hit::Navigate(m.source, Panel::Queue)));
}
fn main_panel(frame: &mut Frame, m: &Model, area: Rect, hits: &mut Vec<(Rect, Hit)>) {
    if area.is_empty() {
        return;
    }
    let title = match m.state {
        State::Searching => format!("Buscando · {}", text(&m.last_query)),
        State::Loading => "Carregando reprodução…".into(),
        State::Results => {
            let (start, end) = m.result_range();
            format!(
                "{} · {}–{} de {} faixas",
                text(&m.last_query),
                if end == 0 { 0 } else { start + 1 },
                end,
                m.tracks.len()
            )
        }
        State::Playing => format!("Agora tocando · {} na fila", m.queue.len()),
        State::Search => match m.panel {
            Panel::History => "Histórico de reprodução".into(),
            Panel::Queue => format!("Fila · {} próximas", m.queue.len()),
            Panel::Downloads => format!("Downloads · {} tarefas", m.downloads.len()),
            Panel::Main => match m.source {
                2 => format!("Biblioteca · {}", path_label(&m.browse_dir, &m.home)),
                1 => "SoundCloud".into(),
                _ => "YouTube".into(),
            },
        },
    };
    let block = Block::bordered()
        .title(format!(" {title} "))
        .border_style(Style::default().fg(FOCUS));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let parts = Layout::vertical([
        Constraint::Length(0),
        Constraint::Min(0),
        Constraint::Length(if matches!(m.state, State::Search | State::Results) {
            2
        } else {
            0
        }),
    ])
    .split(inner);
    match m.state {
        State::Results => {
            let (start, end) = m.result_range();
            tracks(
                frame,
                &m.tracks,
                (start, end),
                parts[1],
                hits,
                m.selected(false),
                false,
            );
        }
        State::Search if m.panel == Panel::Queue => tracks(
            frame,
            &m.queue,
            (0, m.queue.len()),
            parts[1],
            hits,
            None,
            false,
        ),
        State::Search if m.panel == Panel::Downloads => downloads(frame, m, parts[1]),
        State::Search if m.source == 2 && m.local_configured && m.panel == Panel::Main => {
            let (start, end) = m.local_range();
            if m.show_folders {
                let rows = m
                    .folders
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(end - start)
                    .map(|(i, f)| {
                        let name = music_search::port::util::line_bytes(f.name.as_bytes());
                        Row::new(vec![
                            Cell::from(format!(
                                "{}{}",
                                if m.selected(true) == Some(i) {
                                    ">"
                                } else {
                                    " "
                                },
                                i + 1
                            )),
                            Cell::from(format!("{name}/")),
                        ])
                        .style(if m.selected(true) == Some(i) {
                            Style::default().fg(FOCUS).bold()
                        } else {
                            Style::default().fg(FG)
                        })
                    });
                frame.render_widget(
                    Table::new(rows, [Constraint::Length(4), Constraint::Min(1)])
                        .header(Row::new(["#", "Pasta"]).style(Style::default().fg(DIM))),
                    parts[1],
                );
                for i in start..end {
                    let y = parts[1].y + 1 + (i - start) as u16;
                    if y < parts[1].bottom() {
                        hits.push((
                            Rect::new(parts[1].x, y, parts[1].width, 1),
                            Hit::Select(i, true),
                        ));
                    }
                }
            } else {
                tracks(
                    frame,
                    &m.local_tracks,
                    (start, end),
                    parts[1],
                    hits,
                    m.selected(true),
                    false,
                );
            }
            if m.local_count() == 0 {
                empty(
                    frame,
                    parts[1],
                    if m.show_folders {
                        "Nenhuma subpasta. Ctrl+F mostra as músicas."
                    } else {
                        "Nenhuma música nesta pasta."
                    },
                );
            }
        }
        State::Playing => {
            let p = Layout::vertical([Constraint::Length(3), Constraint::Min(0)]).split(parts[1]);
            let title = m
                .current
                .as_ref()
                .map(|t| text(&t.title))
                .unwrap_or_default();
            let artist = m
                .current
                .as_ref()
                .map(|t| {
                    text(if t.artist.is_empty() {
                        &t.channel
                    } else {
                        &t.artist
                    })
                })
                .unwrap_or_default();
            frame.render_widget(
                Paragraph::new(vec![
                    Line::styled(title, Style::default().bold()),
                    Line::styled(artist, Style::default().fg(DIM)),
                ]),
                p[0],
            );
            tracks(frame, &m.queue, (0, m.queue.len()), p[1], hits, None, true);
        }
        State::Searching | State::Loading => {
            let dots = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
            let i = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() / 120 % 10)
                .unwrap_or(0) as usize;
            empty(
                frame,
                parts[1],
                &format!(
                    "{}  {}\n\nEsc cancela · Ctrl+C sai",
                    dots[i],
                    if m.state == State::Searching {
                        "Procurando faixas…"
                    } else {
                        "Abrindo áudio…"
                    }
                ),
            );
        }
        _ => empty(
            frame,
            parts[1],
            if m.source == 2 && !m.local_configured {
                "Defina sua biblioteca com :pasta ~/Music\n\nDepois, escolha uma música pelo número."
            } else {
                "Pesquise uma faixa, artista ou álbum."
            },
        ),
    }
    if matches!(m.state, State::Search | State::Results) {
        let selection = m.state == State::Results;
        let input = if selection { &m.selection } else { &m.search };
        let prompt = if selection {
            " Selecionar "
        } else if m.panel == Panel::Queue || m.panel == Panel::Downloads {
            " Comando "
        } else if m.source == 2 && m.local_configured {
            if m.show_folders {
                " Abrir pasta "
            } else {
                " Tocar ou pesquisar "
            }
        } else {
            " Pesquisar "
        };
        let block = Block::default()
            .borders(Borders::TOP)
            .title(prompt)
            .title_style(Style::default().fg(DIM))
            .border_style(Style::default().fg(LINE));
        let inner = block.inner(parts[2]);
        frame.render_widget(block, parts[2]);
        let width = inner.width.saturating_sub(2) as usize;
        let scroll = input.visual_scroll(width);
        let default_pick = (m.selected(!selection).unwrap_or(0) + 1).to_string();
        let value = if input.value().is_empty() {
            if selection
                || (m.panel == Panel::Main
                    && m.source == 2
                    && m.local_configured
                    && m.selected(true).is_some())
            {
                default_pick.as_str()
            } else {
                "pesquisar…"
            }
        } else {
            input.value()
        };
        frame.render_widget(
            Paragraph::new(format!("> {}", text(value)))
                .scroll((0, scroll as u16))
                .style(Style::default().fg(if input.value().is_empty() { DIM } else { FG })),
            inner,
        );
        if inner.width > 2 && inner.height > 0 {
            frame.set_cursor_position((
                inner.x
                    + 2
                    + (input
                        .visual_cursor()
                        .saturating_sub(scroll)
                        .min(width.saturating_sub(1))) as u16,
                inner.y,
            ));
        }
    }
}
fn tracks(
    frame: &mut Frame,
    tracks: &[music_storage::port::history::Track],
    range: (usize, usize),
    area: Rect,
    hits: &mut Vec<(Rect, Hit)>,
    selected: Option<usize>,
    queue: bool,
) {
    let (start, end) = range;
    let wide = area.width >= 54;
    let duration_visible = area.width >= 28;
    let rows = tracks
        .iter()
        .enumerate()
        .skip(start)
        .take(end.saturating_sub(start))
        .map(|(i, t)| {
            let mut cells = vec![
                Cell::from(format!(
                    "{}{}",
                    if selected == Some(i) { ">" } else { " " },
                    i + 1
                )),
                Cell::from(text(&t.title)),
            ];
            if wide {
                cells.push(Cell::from(text(if t.artist.is_empty() {
                    &t.channel
                } else {
                    &t.artist
                })));
            }
            if duration_visible {
                cells.push(Cell::from(
                    Line::from(text(
                        if t.source == 2 && t.duration.eq_ignore_ascii_case("local") {
                            "—"
                        } else {
                            &t.duration
                        },
                    ))
                    .right_aligned(),
                ));
            }
            Row::new(cells).style(if selected == Some(i) {
                Style::default().fg(FOCUS).bold()
            } else {
                Style::default().fg(FG)
            })
        });
    let mut widths = vec![Constraint::Length(4), Constraint::Min(1)];
    let mut header = vec!["#", if queue { "Próximas" } else { "Título" }];
    if wide {
        widths.push(Constraint::Percentage(27));
        header.push("Artista");
    }
    if duration_visible {
        widths.push(Constraint::Length(7));
        header.push("Tempo");
    }
    frame.render_widget(
        Table::new(rows, widths)
            .column_spacing(1)
            .header(Row::new(header).style(Style::default().fg(DIM))),
        area,
    );
    if selected.is_some() {
        for i in start..end {
            let y = area.y + 1 + (i - start) as u16;
            if y < area.bottom() {
                hits.push((Rect::new(area.x, y, area.width, 1), Hit::Select(i, false)));
            }
        }
    }
}
fn downloads(frame: &mut Frame, m: &Model, area: Rect) {
    if m.downloads.is_empty() {
        empty(
            frame,
            area,
            "Nenhum download nesta sessão.\n\nNos resultados, use d seguido do número da faixa.",
        );
        return;
    }
    let rows = m
        .downloads
        .iter()
        .map(|(i, d)| Row::new([i.to_string(), text(&d.track.title), text(&d.status)]));
    frame.render_widget(
        Table::new(
            rows,
            [
                Constraint::Length(4),
                Constraint::Percentage(35),
                Constraint::Min(1),
            ],
        )
        .header(Row::new(["#", "Faixa", "Estado"]).style(Style::default().fg(DIM))),
        area,
    );
}
fn empty(frame: &mut Frame, area: Rect, message: &str) {
    let rows = message
        .lines()
        .map(|s| Line::from(text(s)))
        .collect::<Vec<_>>();
    frame.render_widget(
        Paragraph::new(rows).style(Style::default().fg(DIM)),
        Rect::new(
            area.x,
            area.y.saturating_add(2).min(area.bottom()),
            area.width,
            area.height.saturating_sub(2),
        ),
    );
}
fn footer(frame: &mut Frame, m: &Model, area: Rect, hits: &mut Vec<(Rect, Hit)>) {
    if area.is_empty() {
        return;
    }
    let state = if m.current.is_none() {
        "parado"
    } else if m.paused {
        "pausado"
    } else {
        "tocando"
    };
    let marker = if m.current.is_none() {
        "--"
    } else if m.paused {
        "||"
    } else {
        ">"
    };
    let title = m
        .current
        .as_ref()
        .map(|t| text(&t.title))
        .unwrap_or_else(|| "selecione uma faixa".into());
    if area.height < 3 {
        paragraph(
            format!("{marker} {title}"),
            area,
            frame,
            Style::default().fg(FG),
        );
        return;
    }
    let block = Block::bordered()
        .title(format!(" {state} "))
        .border_style(Style::default().fg(LINE));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let cols = Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(if area.width >= 65 { 24 } else { 0 }),
    ])
    .split(Rect::new(inner.x, inner.y, inner.width, 1));
    paragraph(
        format!("{marker} {title}"),
        cols[0],
        frame,
        Style::default().fg(FG).bold(),
    );
    paragraph(
        format!(
            "vol {}%{}",
            m.volume,
            if m.bass { " · graves +5 dB" } else { "" }
        ),
        cols[1],
        frame,
        Style::default().fg(DIM),
    );
    if inner.height >= 2 {
        let ratio = if m.duration > 0.0 && (m.pos / m.duration).is_finite() {
            (m.pos / m.duration).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let elapsed = duration(m.pos);
        let total = duration(m.duration);
        let width = (inner.width as usize).saturating_sub(elapsed.len() + total.len() + 2);
        let fill = (ratio * width as f64).floor() as usize;
        paragraph(
            Line::from(vec![
                Span::styled(format!("{elapsed} "), Style::default().fg(DIM)),
                Span::styled("━".repeat(fill), Style::default().fg(FOCUS)),
                Span::styled("─".repeat(width - fill), Style::default().fg(LINE)),
                Span::styled(format!(" {total}"), Style::default().fg(DIM)),
            ]),
            Rect::new(inner.x, inner.y + 1, inner.width, 1),
            frame,
            Style::default(),
        );
    }
    if m.player_id.is_some() {
        hits.push((
            Rect::new(inner.x, inner.y, inner.width, 1),
            Hit::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
        ));
    }
}
fn help(frame: &mut Frame, area: Rect) {
    let width = area.width.saturating_sub(4).min(78);
    let height = area.height.saturating_sub(2).min(21);
    let rect = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, rect);
    let text = "Busca\n  Tab fonte · Enter buscar · ↑↓ histórico\n  :pasta CAMINHO · historico · fila · :downloads\nResultados\n  ↑↓ selecionam · Enter toca · 1-5 / 1,3 fila\n  PgUp/PgDn páginas · Esc busca\nBiblioteca\n  ↑↓ selecionam · → abre · ← volta · Enter toca\n  Raiz: pastas · subpasta: músicas · 0 raiz\n  Ctrl+S subpastas · Ctrl+F arquivos\n  :buscar TERMO força busca numérica\nPlayer\n  Space pausa · ←→ 10s · ↑↓ volume · S graves\n  Ctrl+P tela cheia · Esc voltar\n  Alt+↑↓ volume · Alt+←→ 10s\n  p busca · q próxima/parar · d baixar\n  x remove próxima · c limpa fila\nFila\n  :fila remover N · :fila mover A B · :fila limpar\nDownloads\n  :formato mp3/original · :download cancelar\n\nEsc ou F8 fecha · Ctrl+C sai";
    frame.render_widget(
        Paragraph::new(text)
            .block(
                Block::bordered()
                    .title(" Atalhos ")
                    .border_style(Style::default().fg(FOCUS)),
            )
            .style(Style::default().bg(BG).fg(FG)),
        rect,
    );
}

fn right_player(frame: &mut Frame, m: &Model, area: Rect, hits: &mut Vec<(Rect, Hit)>) {
    let panels = Layout::vertical([Constraint::Length(13), Constraint::Min(0)]).split(area);
    let block = Block::bordered()
        .title(" player ")
        .border_style(Style::default().fg(LINE));
    let inner = block.inner(panels[0]);
    frame.render_widget(block, panels[0]);
    if m.player_id.is_some() {
        hits.push((
            Rect::new(panels[0].x, panels[0].y, panels[0].width, 1),
            Hit::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
        ));
    }
    let current = m.current.as_ref();
    let title = current
        .map(|t| text(&t.title))
        .unwrap_or_else(|| "Selecione uma faixa".into());
    let artist = current
        .map(|t| {
            text(if t.artist.is_empty() {
                &t.channel
            } else {
                &t.artist
            })
        })
        .unwrap_or_default();
    let state = if current.is_none() {
        "parado"
    } else if m.paused {
        "|| pausado"
    } else {
        "> tocando"
    };
    let ratio = if m.duration > 0.0 && (m.pos / m.duration).is_finite() {
        (m.pos / m.duration).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let width = inner.width as usize;
    let fill = (ratio * width as f64).floor() as usize;
    frame.render_widget(
        Paragraph::new(title)
            .wrap(ratatui::widgets::Wrap { trim: true })
            .style(Style::default().fg(FG).bold()),
        Rect::new(inner.x, inner.y + 1, inner.width, 2),
    );
    for (offset, value, color) in [
        (0, state.to_string(), FOCUS),
        (3, truncate(&artist, width), DIM),
        (
            6,
            format!("{} / {}", duration(m.pos), duration(m.duration)),
            DIM,
        ),
    ] {
        paragraph(
            value,
            Rect::new(inner.x, inner.y + offset, inner.width, 1),
            frame,
            Style::default().fg(color),
        );
    }
    paragraph(
        Line::from(vec![
            Span::styled("━".repeat(fill), Style::default().fg(FOCUS)),
            Span::styled("─".repeat(width - fill), Style::default().fg(LINE)),
        ]),
        Rect::new(inner.x, inner.y + 5, inner.width, 1),
        frame,
        Style::default(),
    );
    if m.player_id.is_some() {
        let buttons = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(Rect::new(inner.x, inner.y + 8, inner.width, 1));
        for (rect, label, code) in [
            (
                buttons[0],
                if m.paused { "[retomar]" } else { "[pausar]" },
                KeyCode::Char(' '),
            ),
            (buttons[1], "[próxima]", KeyCode::Char('q')),
        ] {
            paragraph(label, rect, frame, Style::default().fg(FG));
            hits.push((rect, Hit::Player(KeyEvent::new(code, KeyModifiers::NONE))));
        }
    }
    let volume = Layout::horizontal([
        Constraint::Length(5),
        Constraint::Min(0),
        Constraint::Length(5),
    ])
    .split(Rect::new(inner.x, inner.y + 9, inner.width, 1));
    for (area, label, code) in [
        (volume[0], "[−]".to_string(), Some(KeyCode::Down)),
        (volume[1], format!("{}%", m.volume), None),
        (volume[2], "[+]".to_string(), Some(KeyCode::Up)),
    ] {
        paragraph(label, area, frame, Style::default().fg(FG));
        if m.player_id.is_some()
            && let Some(code) = code
        {
            hits.push((area, Hit::Player(KeyEvent::new(code, KeyModifiers::NONE))));
        }
    }
    if m.bass {
        paragraph(
            "graves +5 dB",
            Rect::new(inner.x, inner.y + 10, inner.width, 1),
            frame,
            Style::default().fg(DIM),
        );
    }
    let block = Block::bordered()
        .title(format!(" fila [{}] (F5) ", m.queue.len()))
        .border_style(Style::default().fg(LINE));
    let inner = block.inner(panels[1]);
    frame.render_widget(block, panels[1]);
    if m.queue.is_empty() {
        paragraph("(vazia)", inner, frame, Style::default().fg(DIM));
    }
    for (i, track) in m.queue.iter().take(inner.height as usize).enumerate() {
        paragraph(
            truncate(&format!("{} {}", i + 1, track.title), inner.width as usize),
            Rect::new(inner.x, inner.y + i as u16, inner.width, 1),
            frame,
            Style::default().fg(FG),
        );
    }
    hits.push((panels[1], Hit::Navigate(m.source, Panel::Queue)));
}

fn media_button(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    code: Option<KeyCode>,
    enabled: bool,
    hits: &mut Vec<(Rect, Hit)>,
) {
    let block = Block::bordered().border_style(Style::default().fg(LINE));
    frame.render_widget(
        Paragraph::new(label)
            .centered()
            .style(Style::default().fg(if enabled { FG } else { DIM }))
            .block(block),
        area,
    );
    if enabled && let Some(code) = code {
        hits.push((area, Hit::Player(KeyEvent::new(code, KeyModifiers::NONE))));
    }
}
fn fullscreen_player(frame: &mut Frame, m: &Model, area: Rect, hits: &mut Vec<(Rect, Hit)>) {
    // Overlay hit regions must replace the browser underneath.
    hits.clear();
    frame.render_widget(Clear, area);
    frame.render_widget(
        Block::bordered()
            .title(" reprodução ")
            .border_style(Style::default().fg(FOCUS))
            .style(Style::default().bg(BG).fg(FG)),
        area,
    );
    let inner = area.inner(ratatui::layout::Margin::new(2, 1));
    let rows = Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).split(inner);
    paragraph(
        "‹ Biblioteca     Ctrl+P / Esc",
        rows[0],
        frame,
        Style::default().fg(DIM),
    );
    hits.push((
        rows[0],
        Hit::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
    ));
    let cols = if area.width >= 80 {
        Layout::horizontal([
            Constraint::Percentage(64),
            Constraint::Length(2),
            Constraint::Min(0),
        ])
        .split(rows[1])
    } else {
        Layout::horizontal([
            Constraint::Percentage(100),
            Constraint::Length(0),
            Constraint::Length(0),
        ])
        .split(rows[1])
    };
    let parts = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(3),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Length(1),
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Min(0),
    ])
    .split(cols[0]);
    let current = m.current.as_ref();
    let source = current
        .map(|t| match t.source {
            2 => "LOCAL",
            1 => "SOUNDCLOUD",
            _ => "YOUTUBE",
        })
        .unwrap_or("PLAYER");
    let state = if m.player_task.is_some() {
        "carregando"
    } else if current.is_none() {
        "sem reprodução"
    } else if m.paused {
        "pausado"
    } else {
        "tocando"
    };
    paragraph(
        format!("{source}  ·  {state}"),
        parts[0],
        frame,
        Style::default().fg(FOCUS),
    );
    frame.render_widget(
        Paragraph::new(
            current
                .map(|t| text(&t.title))
                .unwrap_or_else(|| "Sua próxima música começa na biblioteca".into()),
        )
        .wrap(ratatui::widgets::Wrap { trim: true })
        .style(Style::default().fg(FG).bold()),
        parts[1],
    );
    paragraph(
        current
            .map(|t| {
                text(if t.artist.is_empty() {
                    &t.channel
                } else {
                    &t.artist
                })
            })
            .unwrap_or_default(),
        parts[2],
        frame,
        Style::default().fg(DIM),
    );
    let ratio = if m.duration > 0.0 && (m.pos / m.duration).is_finite() {
        (m.pos / m.duration).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let width = parts[4].width as usize;
    let fill = (ratio * width as f64).floor() as usize;
    paragraph(
        Line::from(vec![
            Span::styled("━".repeat(fill), Style::default().fg(FOCUS)),
            Span::styled("─".repeat(width - fill), Style::default().fg(LINE)),
        ]),
        parts[4],
        frame,
        Style::default(),
    );
    let elapsed = duration(m.pos);
    let total = duration(m.duration);
    paragraph(
        format!(
            "{elapsed}{}{total}",
            " ".repeat(width.saturating_sub(elapsed.len() + total.len()))
        ),
        parts[5],
        frame,
        Style::default().fg(DIM),
    );
    let enabled = m.player_id.is_some();
    for (area, buttons) in [
        (
            parts[7],
            [
                ("−10s".to_string(), Some(KeyCode::Left)),
                (
                    if current.is_none() {
                        "> Reproduzir"
                    } else if m.paused {
                        "> Retomar"
                    } else {
                        "|| Pausar"
                    }
                    .to_string(),
                    Some(KeyCode::Char(' ')),
                ),
                ("+10s".to_string(), Some(KeyCode::Right)),
            ],
        ),
        (
            parts[8],
            [
                ("Reiniciar".to_string(), Some(KeyCode::Char('r'))),
                ("Próxima".to_string(), Some(KeyCode::Char('q'))),
                ("Parar".to_string(), Some(KeyCode::Char('z'))),
            ],
        ),
        (
            parts[10],
            [
                ("− volume".to_string(), Some(KeyCode::Down)),
                (format!("Volume {}%", m.volume), None),
                ("volume +".to_string(), Some(KeyCode::Up)),
            ],
        ),
        (
            parts[11],
            [
                (
                    format!("Graves {}", if m.bass { "+5 dB" } else { "off" }),
                    Some(KeyCode::Char('s')),
                ),
                ("Baixar faixa".to_string(), Some(KeyCode::Char('d'))),
                ("Remover próxima".to_string(), Some(KeyCode::Char('x'))),
            ],
        ),
    ] {
        let cells = Layout::horizontal([
            Constraint::Percentage(33),
            Constraint::Percentage(34),
            Constraint::Percentage(33),
        ])
        .split(area);
        for (index, (label, code)) in buttons.iter().enumerate() {
            let available = match code {
                Some(KeyCode::Char('x' | 'c')) => !m.queue.is_empty(),
                Some(KeyCode::Char(' ' | 'q')) => enabled || !m.queue.is_empty(),
                Some(KeyCode::Char('d')) if current.is_some_and(|t| t.source == 2) => false,
                _ => enabled,
            };
            media_button(frame, cells[index], label, *code, available, hits);
        }
    }
    paragraph(
        text(&m.status),
        parts[12],
        frame,
        Style::default().fg(if m.status_error { Color::LightRed } else { DIM }),
    );
    if !cols[2].is_empty() {
        let queue = Layout::vertical([Constraint::Min(0), Constraint::Length(3)]).split(cols[2]);
        let block = Block::bordered()
            .title(format!(" próximas · {} ", m.queue.len()))
            .border_style(Style::default().fg(LINE));
        let inner = block.inner(queue[0]);
        frame.render_widget(block, queue[0]);
        let lines = m
            .queue
            .iter()
            .take(inner.height as usize / 2)
            .enumerate()
            .flat_map(|(i, t)| {
                [
                    Line::from(format!(
                        "{:>2}  {}",
                        i + 1,
                        truncate(&t.title, inner.width.saturating_sub(4) as usize)
                    )),
                    Line::styled(
                        format!(
                            "    {}",
                            truncate(
                                if t.artist.is_empty() {
                                    &t.channel
                                } else {
                                    &t.artist
                                },
                                inner.width.saturating_sub(4) as usize
                            )
                        ),
                        Style::default().fg(DIM),
                    ),
                ]
            })
            .collect::<Vec<_>>();
        frame.render_widget(
            Paragraph::new(if lines.is_empty() {
                vec![Line::styled("A fila está vazia", Style::default().fg(DIM))]
            } else {
                lines
            }),
            inner,
        );
        media_button(
            frame,
            queue[1],
            "Limpar fila",
            Some(KeyCode::Char('c')),
            !m.queue.is_empty(),
            hits,
        );
    }
}
