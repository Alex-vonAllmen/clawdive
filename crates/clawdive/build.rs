//! Puts the commit a build was made from into its version.
//!
//! The version number alone does not change between two builds of the same
//! release line, so `clawdive --version` could not tell a copy that was
//! installed last week from one built today. The commit can.

use std::path::Path;
use std::process::Command;

fn main() {
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let commit = Command::new("git")
        .args(["rev-parse", "--short=9", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|commit| !commit.is_empty() && commit.chars().all(|c| c.is_ascii_hexdigit()));
    // Built from a copy of the source without its history: the number alone.
    let shown = match commit {
        Some(commit) => format!("{version} ({commit})"),
        None => version,
    };
    println!("cargo:rustc-env=CLAWDIVE_VERSION={shown}");

    // Build again when the commit changes, and only then.
    for path in ["../../.git/HEAD", "../../.git/refs", "../../.git/packed-refs"] {
        if Path::new(path).exists() {
            println!("cargo:rerun-if-changed={path}");
        }
    }
}
