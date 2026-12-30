// Allow the crate to have a non-snake-case name (touchHLE).
// This also allows items in the crate to have non-snake-case names.
#![allow(non_snake_case)]

/// Current version. See `build.rs` for how this is generated.
pub const VERSION: &str = include_str!(concat!(env!("OUT_DIR"), "/version.txt"));

/// Short Git commit hash for this build.
/// It omits the display version and dirty suffix.
/// Falls back to `"git rev. unknown"` outside a Git checkout.
pub const COMMIT_HASH: &str = include_str!(concat!(env!("OUT_DIR"), "/commit_hash.txt"));

// Environment variables set by GitHub Actions
pub const GITHUB_REPOSITORY: Option<&str> = option_env!("GITHUB_REPOSITORY");
pub const GITHUB_SERVER_URL: Option<&str> = option_env!("GITHUB_SERVER_URL");
pub const GITHUB_RUN_ID: Option<&str> = option_env!("GITHUB_RUN_ID");
pub const GITHUB_REF_NAME: Option<&str> = option_env!("GITHUB_REF_NAME");

/// The repository official builds come from.
const OFFICIAL_REPOSITORY: &str = "KlugKlugTG/HyperHLE-Reborn";

/// Label shown next to the emulator's name. Official and local builds have
/// none; builds made by GitHub Actions in any other repository (forks) are
/// marked as unofficial.
pub fn branding() -> &'static str {
    branding_for(GITHUB_RUN_ID.is_some(), GITHUB_REPOSITORY)
}

fn branding_for(is_ci_build: bool, repository: Option<&str>) -> &'static str {
    let is_official = repository.is_some_and(|r| r.eq_ignore_ascii_case(OFFICIAL_REPOSITORY));
    if !is_ci_build || is_official {
        ""
    } else {
        "UNOFFICIAL"
    }
}

/// Suffix of the Android application ID, without the leading dot.
///
/// This is deliberately separate from [branding]: every published APK has used
/// the ID `org.hyperhle.reborn.unofficial`, and Android treats an APK with a
/// different ID as a different app, so changing it would stop existing
/// installs from updating and leave their games and saves behind.
pub fn android_id_suffix() -> &'static str {
    if GITHUB_RUN_ID.is_some() {
        "unofficial"
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ci_builds_of_other_repositories_are_unofficial() {
        assert_eq!(branding_for(true, Some("KlugKlugTG/HyperHLE-Reborn")), "");
        assert_eq!(branding_for(true, Some("klugklugtg/hyperhle-reborn")), "");
        assert_eq!(branding_for(false, None), "");
        assert_eq!(
            branding_for(true, Some("someone/HyperHLE-Reborn")),
            "UNOFFICIAL"
        );
    }

    #[test]
    fn version_starts_with_a_release_number() {
        let (number, commit) = VERSION.split_once(' ').unwrap();
        let parts: Vec<&str> = number.strip_prefix('v').unwrap().split('.').collect();
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|part| part.parse::<u32>().is_ok()));
        assert!(commit.starts_with('(') && commit.ends_with(')'));
    }
}
