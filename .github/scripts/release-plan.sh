#!/usr/bin/env bash
# Decides what the Release workflow does. Run by its "plan" job, from a full
# clone (all history and tags). Prints its decision and, inside GitHub
# Actions, writes it to $GITHUB_OUTPUT:
#
#   version  the version to build, for example 0.4.0
#   build    true when the programs should be built
#   bump     true when Cargo.toml must first be raised to `version`
#   publish  true when the result is published as a release
#
# On master:
# - The version in Cargo.toml has no release yet (someone raised it by hand):
#   release it as it is.
# - It has a release, and pull requests that changed the program were merged
#   since: raise the version and release that. How far is set by a label on
#   those pull requests: "release: major", "release: minor", otherwise a
#   patch. A pull request labelled "release: none" is left out.
# - Otherwise: nothing to do.
# Anywhere else, the version in Cargo.toml is built as a test and nothing is
# published.
#
# Needs GH_TOKEN and GITHUB_REPOSITORY to read the labels.
set -euo pipefail

# Files that are not part of the program. A merge that changes only these
# does not make a release. Keep in step with `paths-ignore` in release.yml.
not_program=(':!*.md' ':!LICENSE' ':!.gitignore' ':!config.example.toml' ':!.github/')

say() { echo "$1" | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"; }

finish() {
  echo "version=$1 build=$2 bump=$3 publish=$4"
  if [ -n "${GITHUB_OUTPUT:-}" ]; then
    {
      echo "version=$1"
      echo "build=$2"
      echo "bump=$3"
      echo "publish=$4"
    } >> "$GITHUB_OUTPUT"
  fi
  exit 0
}

# The one line `version = "1.2.3"` in the root Cargo.toml. Anything else (no
# such line, two of them, another format) stops the run here instead of
# releasing under a wrong name.
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)
if ! [[ "$version" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]]; then
  echo "::error::Cargo.toml has no single line like: version = \"1.2.3\""
  exit 1
fi
major=${BASH_REMATCH[1]}
minor=${BASH_REMATCH[2]}
patch=${BASH_REMATCH[3]}
tag="v$version"

if [ "${GITHUB_REF:-}" != "refs/heads/master" ]; then
  say "Not on master: building $tag as a test, publishing nothing."
  finish "$version" true false false
fi

if ! git rev-parse -q --verify "refs/tags/$tag" > /dev/null; then
  say "$tag has no release yet: building and publishing it."
  finish "$version" true false true
fi

if [ -z "$(git diff --name-only "$tag" HEAD -- . "${not_program[@]}")" ]; then
  say "$tag is already released and nothing in the program changed since: nothing to do."
  finish "$version" false false false
fi

# The pull requests merged since the last release, from the "Merge pull
# request #N" commits on master itself (not those inside the merged branches).
level=0  # 0 nothing, 1 patch, 2 minor, 3 major
prs=$(git log --first-parent --format=%s "$tag..HEAD" |
  sed -n 's/^Merge pull request #\([0-9]\+\) .*/\1/p')
if [ -z "$prs" ]; then
  # Changes pushed straight to master, without a pull request.
  level=1
fi
for pr in $prs; do
  labels=$(gh api "repos/$GITHUB_REPOSITORY/issues/$pr" --jq '.labels[].name')
  if grep -qx 'release: none' <<< "$labels"; then
    pr_level=0
  elif grep -qx 'release: major' <<< "$labels"; then
    pr_level=3
  elif grep -qx 'release: minor' <<< "$labels"; then
    pr_level=2
  else
    pr_level=1
  fi
  echo "#$pr: level $pr_level"
  if [ "$pr_level" -gt "$level" ]; then
    level=$pr_level
  fi
done

case $level in
  0)
    say "Every pull request since $tag is labelled 'release: none': nothing to do."
    finish "$version" false false false
    ;;
  1) next="$major.$minor.$((patch + 1))" ;;
  2) next="$major.$((minor + 1)).0" ;;
  3) next="$((major + 1)).0.0" ;;
esac

if git rev-parse -q --verify "refs/tags/v$next" > /dev/null; then
  echo "::error::v$next is already released, but Cargo.toml says $version. Set the version by hand."
  exit 1
fi

say "The program changed since $tag: raising the version to $next and publishing v$next."
finish "$next" true true true
