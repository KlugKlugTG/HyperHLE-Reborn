#!/bin/bash
# Write nightly.link download links for this workflow run's artifacts to the
# GitHub Actions job summary, so builds can be downloaded without a GitHub
# login: https://nightly.link/
#
# nightly.link only serves zipped artifacts
# (https://github.com/oprypin/nightly.link/issues/88). Artifacts uploaded with
# `archive: false` are named after their file (e.g. `HyperHLE-iOS-unsigned.ipa`)
# and the workflow uploads a zipped copy of each under the name without the
# extension, so names with a file extension are listed as direct GitHub links
# (login required) rather than as broken nightly.link links.
#
# Environment:
#   GH_TOKEN      token with `actions: read` for the repository
#   REPO          owner/name, e.g. from github.repository
#   RUN_ID        the workflow run, e.g. from github.run_id
#   WORKFLOW      workflow file name without .yml, for latest-build links
#   LATEST_BRANCH branch to give "latest build" links for; empty for none.
#                 nightly.link only counts successful runs triggered by push.
#   NEEDS_JSON    optional: toJSON(needs) of the summary job, for job results
#   GITHUB_STEP_SUMMARY  set by the runner; defaults to stdout
set -euo pipefail

: "${REPO:?}" "${RUN_ID:?}"
WORKFLOW="${WORKFLOW:-}"
LATEST_BRANCH="${LATEST_BRANCH:-}"
NEEDS_JSON="${NEEDS_JSON:-}"
SUMMARY="${GITHUB_STEP_SUMMARY:-/dev/stdout}"

nightly="https://nightly.link/$REPO"
# nightly.link needs a branch's slashes escaped (a/b -> a%2Fb).
branch_path=$(jq -rn --arg b "$LATEST_BRANCH" '$b | @uri')

artifacts=$(gh api --paginate \
  "repos/$REPO/actions/runs/$RUN_ID/artifacts?per_page=100" \
  --jq '.artifacts[] | select(.expired | not)
        | [.name, (.id | tostring), (.size_in_bytes | tostring)] | @tsv' |
  sort)

human_size() {
  awk -v b="$1" 'BEGIN {
    if (b >= 1048576) printf "%.1f MiB", b / 1048576
    else if (b >= 1024) printf "%.1f KiB", b / 1024
    else printf "%d B", b
  }'
}

# Artifacts whose name ends in a file extension are unzipped uploads.
is_raw() {
  [[ "$1" =~ \.[A-Za-z0-9]+$ ]]
}

{
  echo "## Downloads"
  echo
  if [ -n "$NEEDS_JSON" ]; then
    echo "| Job | Result |"
    echo "| --- | --- |"
    jq -r 'to_entries[] | "| \(.key) | \(
        if .value.result == "success" then "✅ success"
        elif .value.result == "failure" then "❌ failure"
        elif .value.result == "cancelled" then "🚫 cancelled"
        else "⏭️ \(.value.result)" end) |"' <<<"$NEEDS_JSON"
    echo
  fi

  if [ -z "$artifacts" ]; then
    echo "This run uploaded no artifacts."
  else
    echo "Download links from [nightly.link](https://nightly.link/) work" \
      "without a GitHub login. All artifacts of this run:" \
      "<$nightly/actions/runs/$RUN_ID>"
    echo
    if [ -n "$LATEST_BRANCH" ] && [ -n "$WORKFLOW" ]; then
      echo "| Artifact | Size | This run | Latest \`$LATEST_BRANCH\` build |"
      echo "| --- | --- | --- | --- |"
    else
      echo "| Artifact | Size | This run |"
      echo "| --- | --- | --- |"
    fi
    while IFS=$'\t' read -r name id size; do
      is_raw "$name" && continue
      line="| \`$name\` | $(human_size "$size")"
      line+=" | [$name.zip]($nightly/actions/runs/$RUN_ID/$name.zip)"
      if [ -n "$LATEST_BRANCH" ] && [ -n "$WORKFLOW" ]; then
        latest="$nightly/workflows/$WORKFLOW/$branch_path/$name.zip"
        line+=" | [$name.zip]($latest)"
      fi
      echo "$line |"
    done <<<"$artifacts"

    raw=$(while IFS=$'\t' read -r name id size; do
      if is_raw "$name"; then
        printf -- '- [`%s`](%s) (%s)\n' "$name" \
          "https://github.com/$REPO/actions/runs/$RUN_ID/artifacts/$id" \
          "$(human_size "$size")"
      fi
    done <<<"$artifacts")
    if [ -n "$raw" ]; then
      echo
      echo "Unzipped files (GitHub login required; nightly.link can't serve" \
        "these, use the zipped copies above):"
      echo
      echo "$raw"
    fi
  fi
} >>"$SUMMARY"
