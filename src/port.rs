//! Standalone music application: model, updates, workers and Ratatui view.
#![forbid(unsafe_code)]
#[path = "port/local.rs"]
mod local;
#[path = "port/metadata.rs"]
mod metadata;
#[path = "port/model.rs"]
pub mod model;
#[path = "port/preview.rs"]
mod preview;
#[path = "port/runtime.rs"]
pub mod runtime;
#[path = "port/scenario.rs"]
mod scenario;
#[path = "port/update.rs"]
mod update;
#[path = "port/view.rs"]
pub mod view;
pub fn app_case(input: String) -> Result<String, String> {
    scenario::run(&input)
}
