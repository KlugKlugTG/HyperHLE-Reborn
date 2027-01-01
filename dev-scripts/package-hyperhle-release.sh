#!/bin/sh
# Package HyperHLE release zips and write release notes for action-gh-release.
set -eu

VERSION="$1"
CHANGELOG_FROM="${2:-}"
CHANGELOG_LIMIT="${CHANGELOG_LIMIT:-}"
if [ -z "$VERSION" ]; then
    echo "Usage: $0 <version e.g. v1.0.0> [changelog_from_ref]" >&2
    exit 1
fi

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

windows_exe=""
for candidate in \
    artifacts/windows/HyperHLE.exe \
    artifacts/windows/HyperHLE_windows_bundle/HyperHLE.exe
do
    if [ -e "$candidate" ]; then
        windows_exe="$candidate"
        break
    fi
done

linux_bin=""
for candidate in \
    artifacts/linux/HyperHLE \
    artifacts/linux/HyperHLE_linux_bundle/HyperHLE
do
    if [ -e "$candidate" ]; then
        linux_bin="$candidate"
        break
    fi
done

macos_x86_dmg=""
for candidate in \
    artifacts/macos-x86_64/HyperHLE_x86_64-apple-darwin.dmg \
    artifacts/macos/HyperHLE.dmg
do
    if [ -e "$candidate" ]; then
        macos_x86_dmg="$candidate"
        break
    fi
done
macos_arm_dmg="artifacts/macos-aarch64/HyperHLE_aarch64-apple-darwin.dmg"

android_apk=""
for candidate in \
    artifacts/android/HyperHLE-Reborn.apk \
    artifacts/android/touchHLE.apk
do
    if [ -e "$candidate" ]; then
        android_apk="$candidate"
        break
    fi
done

for path in "$macos_x86_dmg" "$macos_arm_dmg" "$android_apk"; do
    if [ -z "$path" ] || [ ! -e "$path" ]; then
        echo "Missing build artifact (all platform builds must succeed): $path" >&2
        exit 1
    fi
done
if [ -z "$windows_exe" ]; then
    echo "Missing build artifact (all platform builds must succeed): artifacts/windows/HyperHLE.exe" >&2
    exit 1
fi
windows_installer="artifacts/windows-installer/HyperHLE_Windows_x86_64_Setup.exe"
if [ ! -f "$windows_installer" ]; then
    echo "Missing build artifact (all platform builds must succeed): $windows_installer" >&2
    exit 1
fi
if [ -z "$linux_bin" ]; then
    echo "Missing build artifact (all platform builds must succeed): artifacts/linux/HyperHLE" >&2
    exit 1
fi

if [ -z "$CHANGELOG_FROM" ]; then
    # The newest release tag older than VERSION (versions roll over at 12, see
    # hyperhle-should-release.sh, so it can't simply be computed).
    CHANGELOG_FROM="$(
        { git tag -l 'v[0-9]*' | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$'; echo "$VERSION"; } |
            sort -u -V | grep -x -B 1 -F "$VERSION" | grep -v -x -F "$VERSION" || true
    )"
    if [ -z "$CHANGELOG_FROM" ]; then
        CHANGELOG_FROM="$(git rev-list -n 1 HEAD -- dev-scripts/hyperhle-should-release.sh)"
    fi
fi

rm -rf release
mkdir -p release

# A release can have a text of its own in release-notes/<version>.md. Without
# one, the notes are a short list of the latest changes, as the release page is
# for players: no hashes, merges or "[skip ci]" commits. The link has the rest.
NOTES_LIMIT=12
write_changelog() {
    git log "$@" --no-merges --format='%s' |
        grep -v -i -e '\[skip ci\]' -e '^temporary ' |
        awk -v limit="$NOTES_LIMIT" '!seen[$0]++ && n++ < limit { print "- " $0 }' ||
        true
}

own_notes="dev-scripts/release-notes/${VERSION}.md"
{
    if [ -f "$own_notes" ]; then
        cat "$own_notes"
    else
        printf '%s\n\n' "## What's new"
        if [ -n "$CHANGELOG_LIMIT" ]; then
            write_changelog -n "$CHANGELOG_LIMIT" HEAD
        elif [ -n "$CHANGELOG_FROM" ]; then
            write_changelog "${CHANGELOG_FROM}..HEAD"
        else
            write_changelog -n "$NOTES_LIMIT" HEAD
        fi
        if [ -n "${GITHUB_SERVER_URL:-}" ] && [ -n "${GITHUB_REPOSITORY:-}" ]; then
            printf '\n[All changes in detail](%s/%s/blob/%s/CHANGELOG.md)\n' \
                "$GITHUB_SERVER_URL" "$GITHUB_REPOSITORY" "$VERSION"
        fi
    fi
} >release/RELEASE_NOTES.md

cd "$ROOT/dev-scripts"
./prepare-release.sh --prepare-files

prefix="HyperHLE"

./prepare-release.sh --create-zip-macos "$ROOT/$macos_x86_dmg" \
    -o "$ROOT/release/${prefix}_macOS_x86_64.zip"
./prepare-release.sh --create-zip-macos "$ROOT/$macos_arm_dmg" \
    -o "$ROOT/release/${prefix}_macOS_AArch64.zip"
./prepare-release.sh --create-zip-android "$ROOT/$android_apk" \
    -o "$ROOT/release/${prefix}_Android_AArch64.zip"
./prepare-release.sh --create-zip-windows \
    "$ROOT/$windows_exe" \
    -o "$ROOT/release/${prefix}_Windows_x86_64.zip"
./prepare-release.sh --create-zip-linux \
    "$ROOT/$linux_bin" \
    -o "$ROOT/release/${prefix}_Linux_x86_64.zip"
# The Windows installer is attached as it is (see build-win).
cp "$ROOT/$windows_installer" "$ROOT/release/HyperHLE_Windows_x86_64_Setup.exe"
