//! Helpers for the tests (only built for `cargo test`).

use std::path::PathBuf;

/// A scratch folder for one test: `truss-launcher-<name>-<process id>` in the temp folder. Tests
/// make it, use it and delete it; nothing outside the tests ever uses the temp folder.
pub fn scratch(name: &str) -> PathBuf {
    // nosemgrep: rust.lang.security.temp-dir.temp-dir
    std::env::temp_dir().join(format!("truss-launcher-{name}-{}", std::process::id()))
}
