use music_app::port::{
    model::{Model, State},
    view,
};
use music_storage::port::{config::Paths, history::Track};
use ratatui::{
    Terminal,
    backend::TestBackend,
    style::{Color, Modifier},
};
use serde_json::json;
fn rgb(c: Color) -> [u8; 3] {
    match c {
        Color::Rgb(r, g, b) => [r, g, b],
        Color::Black | Color::Reset => [12, 14, 13],
        Color::White => [245, 245, 245],
        Color::Gray => [202, 207, 211],
        Color::DarkGray => [113, 123, 132],
        Color::Cyan => [90, 200, 215],
        Color::Green => [100, 200, 130],
        Color::LightRed => [255, 120, 120],
        _ => [202, 207, 211],
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let mut m = Model::empty(
        Paths::from_roots(root.path(), None, None),
        root.path().into(),
    );
    m.width = 120;
    m.height = 30;
    m.state = State::Results;
    m.last_query = "Música brasileira".into();
    m.tracks = [
        ("Oceano", "Djavan", "4:39"),
        ("Clube da Esquina Nº 2", "Milton Nascimento", "3:39"),
        ("Velha Infância", "Tribalistas", "4:10"),
        ("Construção", "Chico Buarque", "6:24"),
        ("Wave", "Tom Jobim", "2:54"),
    ]
    .into_iter()
    .map(|(title, artist, duration)| Track {
        title: title.into(),
        artist: artist.into(),
        duration: duration.into(),
        ..Track::default()
    })
    .collect();
    m.current = Some(m.tracks[0].clone());
    m.player_id = Some(9);
    m.pos = 58.0;
    m.duration = 279.0;
    m.queue = m.tracks[1..4].to_vec();
    if std::env::args().any(|arg| arg == "--player") {
        m.player_fullscreen = true;
    }
    if std::env::args().any(|arg| arg == "--local") {
        let library = root.path().join("Music");
        for name in ["Funk", "MPB", "Rap"] {
            std::fs::create_dir_all(library.join(name))?;
        }
        for name in [
            "Baile de sexta.mp3",
            "Grave do morro.flac",
            "Noite inteira.mp3",
        ] {
            std::fs::write(library.join("Funk").join(name), b"preview")?;
        }
        m.source = 2;
        m.state = State::Search;
        m.set_local_dir(library.to_str().ok_or("path")?);
        m.status.clear();
        m.status_error = false;
        let dir = library.join("Funk");
        m.preview_dir = Some(dir.clone());
        m.preview_entries = std::fs::read_dir(dir)?
            .map(|entry| entry.map(|e| (e.path(), false)))
            .collect::<std::io::Result<Vec<_>>>()?;
        m.preview_entries.sort();
    }
    let mut terminal = Terminal::new(TestBackend::new(m.width, m.height))?;
    terminal.draw(|f| {
        view::render(f, &m);
    })?;
    let cells=terminal.backend().buffer().content().iter().map(|c|json!({"text":c.symbol(),"fg":rgb(c.fg),"bg":rgb(c.bg),"bold":c.modifier.contains(Modifier::BOLD)})).collect::<Vec<_>>();
    println!(
        "{}",
        json!({"width":m.width,"height":m.height,"cells":cells})
    );
    Ok(())
}
