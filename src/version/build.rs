/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
use std::path::{Path, PathBuf};
use std::process::Command;

fn rerun_if_changed(path: &Path) {
    println!("cargo:rerun-if-changed={}", path.to_str().unwrap());
}

pub fn main() {
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let package_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = package_root.join("../..");

    // Build the version string shown in the UI (app picker label, window
    // title, etc). Always include the short commit hash so the exact build
    // is identifiable, e.g. "v1.0.35 (a1b2c3d)".
    // Cargo.toml's version is only a fallback, see below.
    let toml_version = std::env::var("CARGO_PKG_VERSION").unwrap();

    rerun_if_changed(&workspace_root.join(".git/HEAD"));
    rerun_if_changed(&workspace_root.join(".git/refs"));
    // Fetched tags can be stored here rather than in .git/refs. Cargo would
    // rerun this script every time if the file didn't exist.
    let packed_refs = workspace_root.join(".git/packed-refs");
    if packed_refs.exists() {
        rerun_if_changed(&packed_refs);
    }
    rerun_if_changed(&workspace_root.join("Cargo.toml"));
    println!("cargo:rerun-if-env-changed=HYPERHLE_VERSION");

    let git_output = |args: &[&str]| -> Option<String> {
        let output = Command::new("git").args(args).output().ok()?;
        if !output.status.success() {
            return None;
        }
        Some(
            std::str::from_utf8(&output.stdout)
                .ok()?
                .trim_end()
                .to_string(),
        )
    };

    let commit_hash = git_output(&["rev-parse", "--short=7", "HEAD"]);
    let dirty = matches!(
        git_output(&["status", "--porcelain"]),
        Some(ref s) if !s.is_empty()
    );

    // Consumers that need a compact build identifier should not have to parse
    // the display-oriented version string (or inherit its dirty suffix).
    let commit_hash_for_label = commit_hash.as_deref().unwrap_or("git rev. unknown");
    std::fs::write(out_dir.join("commit_hash.txt"), commit_hash_for_label).unwrap();

    // Releases are numbered by their Git tags, which CI creates (see
    // dev-scripts/hyperhle-should-release.sh). The tag of a release doesn't
    // exist yet while that release is being built, so CI passes its number in
    // HYPERHLE_VERSION. Other builds use the latest release they contain.
    // platform/ios/scripts/build-host.sh picks the iOS version the same way.
    let release_version = std::env::var("HYPERHLE_VERSION")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| {
            git_output(&[
                "describe",
                "--tags",
                "--abbrev=0",
                "--match",
                "v[0-9]*.[0-9]*.[0-9]*",
                "--exclude",
                "*-*",
            ])
        })
        .unwrap_or_else(|| format!("v{toml_version}"));

    let version = match &commit_hash {
        Some(hash) => {
            let mut v = format!("{release_version} ({hash}");
            if dirty {
                v.push_str("-dirty");
            }
            v.push(')');
            v
        }
        None => {
            let mut v = format!("{release_version} (git rev. unknown");
            if dirty {
                v.push_str("-dirty");
            }
            v.push(')');
            v
        }
    };
    std::fs::write(out_dir.join("version.txt"), version).unwrap();
}
