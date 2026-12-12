// SPDX-License-Identifier: GPL-3.0-only
//! The commit the daemon is built from, for `GET /v1/status`'s `commit`:
//! `SUPER_VOICE_GIT_SHA`, empty when unknown. The same as the app's
//! (`super-voice-gpui/build.rs`), so the two can be compared.
//!
//! A vendored build (`just vendor`) has no git history and sets
//! `VERGEN_GIT_SHA` instead, which wins.

use std::path::Path;
use std::process::Command;

include!("../build-support/windows_resource.rs");

fn main() {
    windows_resource("Super Voice service", None);

    println!("cargo:rerun-if-env-changed=VERGEN_GIT_SHA");
    let sha = std::env::var("VERGEN_GIT_SHA")
        .ok()
        .or_else(|| git(&["rev-parse", "HEAD"]));
    println!(
        "cargo:rustc-env=SUPER_VOICE_GIT_SHA={}",
        sha.unwrap_or_default()
    );

    // Built again when the checked-out commit moves: HEAD, the branch it
    // names, and packed-refs, where a branch can live instead. `--git-path`
    // finds each one in a worktree too, whose branches are in the main
    // checkout's git dir.
    let mut watched = vec!["HEAD".to_string(), "packed-refs".to_string()];
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        watched.push(branch);
    }
    for name in watched {
        if let Some(path) = git(&["rev-parse", "--git-path", &name]) {
            let path = Path::new(&path);
            if path.exists() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
}

/// `git args`'s output, trimmed, or `None` when git can't say.
fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}
