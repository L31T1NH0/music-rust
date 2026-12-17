//! mpv sessions, IPC and cancellable task ownership; no UI dependency.
#![forbid(unsafe_code)]
#[path = "port/player.rs"]
pub mod player;
#[path = "port/scenario.rs"]
mod scenario;
#[path = "port/task.rs"]
pub mod task;
pub use music_search::port::process::Cancellation;
pub use music_storage::port::history::Track;
pub fn player_case(input: String) -> Result<String, String> {
    scenario::run(&input)
}
