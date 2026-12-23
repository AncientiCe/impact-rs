#!/usr/bin/env bash
# The body of the GitHub Action (action.yml): indexes the checked-out project, runs
# `impact diff` on what the pull request changes, and keeps one comment up to date.
set -euo pipefail

fail() {
  echo "::error::$1"
  exit 1
}

[ -n "${PR_NUMBER:-}" ] || fail "impact runs on pull requests. Trigger this workflow with 'on: pull_request'."

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
export IMPACT_NO_ANALYTICS=1 IMPACT_NO_UPDATE_CHECK=1

# Prints the path of the impact binary, downloading a release unless one was given.
# `set -e` is off inside a function called as `$(f) || ...`, so each step that must stop
# this one, the checksum above all, says so itself.
get_impact() {
  if [ -n "$INPUT_BINARY" ]; then
    # Absolute, because the diff runs from inside the project.
    echo "$(cd "$(dirname "$INPUT_BINARY")" && pwd)/$(basename "$INPUT_BINARY")"
    return
  fi

  local target
  case "$RUNNER_OS-$RUNNER_ARCH" in
    Linux-X64) target=x86_64-unknown-linux-gnu ;;
    Linux-ARM64) target=aarch64-unknown-linux-gnu ;;
    macOS-X64) target=x86_64-apple-darwin ;;
    macOS-ARM64) target=aarch64-apple-darwin ;;
    Windows-X64) target=x86_64-pc-windows-msvc ;;
    *) echo "No impact release for $RUNNER_OS $RUNNER_ARCH." >&2; return 1 ;;
  esac

  local tag=()
  [ "$INPUT_VERSION" = latest ] || tag=("v${INPUT_VERSION#v}")
  gh release download ${tag[@]+"${tag[@]}"} --repo AncientiCe/impact-rs --dir "$work" \
    --pattern "impact-*-$target.*" --pattern "impact-$target.sha256" >&2 || return 1

  local sha256=(sha256sum)
  command -v sha256sum >/dev/null || sha256=(shasum -a 256)
  # The Windows release's checksum file has CRLF line endings.
  (cd "$work" && tr -d '\r' <"impact-$target.sha256" | "${sha256[@]}" --check -) >&2 || return 1

  if [ "$RUNNER_OS" = Windows ]; then
    # GitHub's Windows runners have no unzip in the bash that runs this.
    ARCHIVE="$(cygpath -w "$work"/impact-*.zip)" DEST="$(cygpath -w "$work")" \
      powershell -NoProfile -NonInteractive -Command \
      '$ErrorActionPreference = "Stop"; $ProgressPreference = "SilentlyContinue"; Expand-Archive -LiteralPath $env:ARCHIVE -DestinationPath $env:DEST' \
      >&2 || return 1
    echo "$work/impact.exe"
  else
    tar -xzf "$work"/impact-*.tar.gz -C "$work" --strip-components=1 >&2 || return 1
    echo "$work/impact"
  fi
}

# Prints the commit to diff HEAD against, so the diff holds only this pull request's
# changes. Works on the one-commit clone actions/checkout makes by default.
get_base() {
  local head
  head="$(git rev-parse HEAD)"
  if [ "$head" = "$PR_HEAD_SHA" ]; then
    gh api "repos/$GITHUB_REPOSITORY/compare/$PR_BASE_SHA...$PR_HEAD_SHA" --jq .merge_base_commit.sha
  elif [ "$GITHUB_EVENT_NAME" = pull_request ] && [ "$head" = "$GITHUB_SHA" ]; then
    # GitHub's merge of the pull request into its base, whose first parent is the base.
    # `HEAD^1` doesn't resolve in a one-commit clone, but the commit still names it.
    git cat-file -p HEAD | sed -n 's/^parent //p' | head -n 1
  else
    echo "The checked-out commit ($head) is not this pull request's." >&2
    return 1
  fi
}

impact="$(get_impact)" || fail "Could not get the impact binary."
base="$(get_base)" || fail "Could not find the pull request's base commit. Check out the pull request with actions/checkout first."
git cat-file -e "$base^{commit}" 2>/dev/null ||
  git fetch --quiet --no-tags --depth=1 origin "$base" ||
  fail "Could not fetch the base commit $base."

cd "$INPUT_PATH"
# No context lines: impact would count the functions they belong to as changed too.
git -c core.quotePath=off diff --unified=0 --no-color --no-ext-diff --relative \
  --src-prefix=a/ --dst-prefix=b/ "$base" HEAD >"$work/pr.diff"

"$impact" index . --cache-dir "$work/index"
report() {
  "$impact" diff --file "$work/pr.diff" --cache-dir "$work/index" \
    --min-confidence "$INPUT_MIN_CONFIDENCE" "$1"
}
report --json >"$work/report.json"
report --markdown >"$work/report.md" || fail "This impact version has no 'diff --markdown'. Use a newer one."
# jq ends lines with CRLF on Windows.
found="$(jq '[.direct, .indirect, .api, .events, .database] | map(length) | add' "$work/report.json" | tr -d '\r')"

cat "$work/report.md" >>"$GITHUB_STEP_SUMMARY"

# One comment per analysed project, recognised by its first line.
marker="<!-- impact-report: $INPUT_PATH -->"
{
  echo "$marker"
  cat "$work/report.md"
} >"$work/comment.md"

could_not_comment() {
  echo "::warning::Could not comment on the pull request, so the report is only in the job summary. The token needs 'pull-requests: write', which GitHub doesn't give to pull requests from forks."
  exit 0
}

comments="repos/$GITHUB_REPOSITORY/issues/$PR_NUMBER/comments"
gh api --paginate "$comments?per_page=100" >"$work/comments.json" || could_not_comment
existing="$(MARKER="$marker" jq -rs 'add | map(select(.body | startswith(env.MARKER))) | .[0].id // empty' "$work/comments.json" | tr -d '\r')"

if [ -n "$existing" ]; then
  gh api --method PATCH "repos/$GITHUB_REPOSITORY/issues/comments/$existing" \
    -F body=@- <"$work/comment.md" --jq '"Updated " + .html_url' || could_not_comment
elif [ "$found" -gt 0 ]; then
  gh api --method POST "$comments" \
    -F body=@- <"$work/comment.md" --jq '"Posted " + .html_url' || could_not_comment
else
  echo "Nothing affected, so no comment was posted."
fi
