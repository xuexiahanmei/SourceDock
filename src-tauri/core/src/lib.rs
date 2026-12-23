//! Git, SSH key and settings logic. It does not depend on Tauri, so its tests build quickly.

pub mod config;
pub mod git;
pub mod graph;
pub mod ssh;
pub mod status;
