//! Reads the workspace's version.json so the compiled binary's CTCP VERSION
//! reply (see src/conn/ctcp.rs) always matches the version deploy.ps1 /
//! deploy.sh package it as, instead of a hand-kept duplicate of the number,
//! and fails the build if it disagrees with the crates' Cargo.toml version.
//! Also stamps the commit being built, for the About window.

use std::path::Path;
use std::process::Command;

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set");
    let version_json_path = Path::new(&manifest_dir).join("../../version.json");
    println!("cargo:rerun-if-changed={}", version_json_path.display());

    let contents = std::fs::read_to_string(&version_json_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", version_json_path.display()));
    let json: serde_json::Value = serde_json::from_str(&contents)
        .unwrap_or_else(|e| panic!("failed to parse {}: {e}", version_json_path.display()));
    let version = json
        .get("version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| {
            panic!(
                "{} missing a string \"version\" field",
                version_json_path.display()
            )
        });

    // The crates' own version feeds the Windows exe's FileVersion resource;
    // keep the two from drifting apart silently.
    let crate_version = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION not set");
    assert!(
        version == crate_version,
        "{} says {version:?} but the crates are at {crate_version:?}; build through run.sh/run.ps1 or a deploy script, which copy it into Cargo.toml",
        version_json_path.display()
    );

    println!("cargo:rustc-env=OXCHAT_VERSION={version}");
    println!(
        "cargo:rustc-env=OXCHAT_BUILD={}",
        git_commit(Path::new(&manifest_dir))
    );
}

/// The short id of the commit checked out at `dir`, or "unknown" when there
/// is no git (or no repository) to ask — a source tarball still builds.
/// Watches HEAD, its reflog and the ref it points at, so a new commit or a
/// branch switch re-stamps the binary without a clean build. Only files
/// that exist are watched: Cargo reruns the script on every build while a
/// watched file is missing, and a packed ref (after `git gc`, or in a
/// fresh clone) has no loose file — the reflog still sees its commits.
fn git_commit(dir: &Path) -> String {
    let git = |args: &[&str]| -> Option<String> {
        // safe.directory: the container builds (run.sh, deploy_all.sh)
        // bind-mount a checkout owned by another uid, which git otherwise
        // refuses to read.
        let out = Command::new("git")
            .args(["-c", "safe.directory=*"])
            .args(args)
            .current_dir(dir)
            .output()
            .ok()?;
        let text = String::from_utf8(out.stdout).ok()?.trim().to_owned();
        (out.status.success() && !text.is_empty()).then_some(text)
    };

    let mut watched = vec![
        "HEAD".to_owned(),
        "logs/HEAD".to_owned(),
        "packed-refs".to_owned(),
    ];
    watched.extend(git(&["symbolic-ref", "-q", "HEAD"]));
    for name in watched {
        // --git-path, not the git dir joined by hand: in a linked worktree
        // HEAD is per-worktree but refs/ and packed-refs are shared.
        if let Some(path) = git(&["rev-parse", "--git-path", &name]) {
            let path = dir.join(path);
            if path.exists() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
    git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".to_owned())
}
