//! Synchronization protocol and listening state, independent of the terminal UI.
#![forbid(unsafe_code)]
#[path = "port/music_sync.rs"]
pub mod music_sync;
#[path = "port/proxy.rs"]
pub mod proxy;
#[path = "port/scenario.rs"]
mod scenario;
pub fn sync_case(input: String) -> Result<String, String> {
    scenario::run(&input)
}
