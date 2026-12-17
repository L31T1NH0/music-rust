fn main() {
    if let Err(error) = music_app::port::runtime::run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
