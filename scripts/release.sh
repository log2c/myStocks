#!/usr/bin/env bash
# Resolve and publish one immutable version from the exact build commit.
set -euo pipefail

die() { printf 'Release error: %s\n' "$*" >&2; exit 1; }
VERSION="$(python3 -I -c 'import pathlib,tomllib; print(tomllib.loads(pathlib.Path("Cargo.toml").read_text())["workspace"]["package"]["version"])')"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || die "Invalid workspace version"
EXPECTED_TAG="v$VERSION"

check_remote_tag() {
  local refs oid ref direct='' peeled=''
  refs="$(git ls-remote --tags origin "refs/tags/$TAG" "refs/tags/$TAG^{}")" || die "Cannot query remote tag"
  while IFS=$'\t' read -r oid ref; do
    case "$ref" in
      "refs/tags/$TAG") direct="$oid" ;;
      "refs/tags/$TAG^{}") peeled="$oid" ;;
    esac
  done <<< "$refs"
  REMOTE_COMMIT="${peeled:-$direct}"
  [[ -z "$REMOTE_COMMIT" || "$REMOTE_COMMIT" == "$SHA" ]] || die "$TAG belongs to another commit. Bump the workspace version; existing tags cannot move."
}

case "${1:-}" in
  resolve)
    SHA="$(git rev-parse HEAD)"
    [[ "$SHA" == "${GITHUB_SHA:?}" ]] || die 'Checkout does not match the triggering commit'
    TAG="${REQUESTED_TAG:-}"
    # GitHub Actions may expose an omitted string input as the literal null.
    if [[ -z "$TAG" || "$TAG" == "null" ]]; then
      TAG="$EXPECTED_TAG"
    fi
    [[ "$TAG" == "$EXPECTED_TAG" ]] || die "Release tag must equal $EXPECTED_TAG"
    if [[ "${GITHUB_REF:-}" == refs/tags/* ]]; then
      [[ "$GITHUB_REF" == "refs/tags/$TAG" ]] || die 'Pushed tag does not match the workspace version'
    fi
    check_remote_tag
    {
      printf 'tag=%s\n' "$TAG"
      printf 'sha=%s\n' "$SHA"
      printf 'version=%s\n' "$VERSION"
    } >> "${GITHUB_OUTPUT:?}"
    ;;
  publish)
    TAG="${RELEASE_TAG:?}"
    SHA="${BUILD_SHA:?}"
    [[ "$TAG" == "$EXPECTED_TAG" ]] || die 'Tag does not match the workspace version'
    [[ "$(git rev-parse HEAD)" == "$SHA" ]] || die 'Publishing checkout differs from build commit'
    directory="${ASSET_DIR:?}"
    names=("MyStocks-macos-release-$TAG-arm64.zip" "MyStocks-windows-release-$TAG-x86_64.zip")
    shopt -s nullglob
    archives=("$directory"/*.zip)
    [[ "${#archives[@]}" -eq 2 ]] || die 'Expected exactly two platform ZIPs'
    for name in "${names[@]}"; do [[ -s "$directory/$name" ]] || die "Missing or empty asset: $name"; done
    check_remote_tag
    # A failed API query is fatal, rather than interpreted as a missing release.
    release_id="$(gh api --paginate "repos/${GITHUB_REPOSITORY:?}/releases" --jq '.[] | select(.tag_name == env.RELEASE_TAG) | .id')"
    existing=''
    if [[ -n "$release_id" ]]; then existing="$(gh release view "$TAG" --json assets --jq '.assets[].name')"; fi
    temporary="$(mktemp -d)"
    trap 'rm -rf -- "$temporary"' EXIT
    missing=()
    for name in "${names[@]}"; do
      if grep -Fxq -- "$name" <<< "$existing"; then
        gh release download "$TAG" --pattern "$name" --dir "$temporary"
        local_hash="$(sha256sum "$directory/$name")"
        remote_hash="$(sha256sum "$temporary/$name")"
        [[ "${local_hash%% *}" == "${remote_hash%% *}" ]] || die "Existing asset differs: $name; refusing to overwrite it"
      else
        missing+=("$name")
      fi
    done
    check_remote_tag
    if [[ -z "$REMOTE_COMMIT" ]]; then
      git config user.name 'github-actions[bot]'
      git config user.email '41898282+github-actions[bot]@users.noreply.github.com'
      git tag -a "$TAG" "$SHA" -m "myStocks $TAG"
      if ! git push origin "refs/tags/$TAG:refs/tags/$TAG"; then
        check_remote_tag
        [[ -n "$REMOTE_COMMIT" ]] || die 'Tag push failed. Push the tag from a developer account first: GitHub App tokens cannot create tags when later commits touched .github/workflows/ (prefer pushing the tag to trigger the release).'
      fi
    fi
    check_remote_tag
    [[ -n "$REMOTE_COMMIT" ]] || die 'Remote tag is required before release creation'
    if [[ -z "$release_id" ]]; then
      flags=()
      notes_file="CHANGELOG.md"
      notes_excerpt="$temporary/release-notes.md"
      if [[ "$VERSION" == *-* ]]; then flags+=(--prerelease --latest=false); fi
      if [[ -s "$notes_file" ]]; then
        awk -v heading="## $VERSION" '
          $0 == heading { found=1; next }
          found && /^## / { exit }
          found { print }
        ' "$notes_file" > "$notes_excerpt"
      fi
      if [[ -s "$notes_excerpt" ]]; then
        notes=(--notes-file "$notes_excerpt")
      else
        notes=(--generate-notes)
      fi
      gh release create "$TAG" --verify-tag --target "$SHA" --title "myStocks $TAG" --draft "${flags[@]}" "${notes[@]}"
    fi
    for name in "${missing[@]}"; do gh release upload "$TAG" "$directory/$name"; done
    check_remote_tag
    final="$(gh release view "$TAG" --json assets --jq '.assets[].name')"
    for name in "${names[@]}"; do grep -Fxq -- "$name" <<< "$final" || die "Missing published asset: $name"; done
    if [[ "$(gh release view "$TAG" --json isDraft --jq '.isDraft')" == true ]]; then gh release edit "$TAG" --draft=false; fi
    printf 'Published or verified %s at %s\n' "$TAG" "$SHA"
    ;;
  *) die 'Usage: bash scripts/release.sh resolve|publish' ;;
esac
