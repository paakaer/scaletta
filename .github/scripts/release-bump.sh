#!/usr/bin/env bash
# Sets the workspace version to $1 in Cargo.toml and in Cargo.lock, the same
# change `cargo build` would make in the lock file, without needing Rust.
# The release builds use --locked, so a lock file that does not match stops
# them.
set -euo pipefail

new=$1
if ! [[ "$new" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "::error::Not a version: $new"
  exit 1
fi

sed -i "s/^version = \"[0-9.]*\"$/version = \"$new\"/" Cargo.toml

# The workspace's own packages, by name. In Cargo.lock each has a
# [[package]] entry whose `version` line follows its `name` line.
names=$(sed -n 's/^name = "\(.*\)"$/\1/p' crates/*/Cargo.toml)
awk -v new="$new" -v names="$names" '
  BEGIN { n = split(names, list, "\n"); for (i = 1; i <= n; i++) ours[list[i]] = 1 }
  /^name = "/ { name = $3; gsub(/"/, "", name); mine = (name in ours) }
  /^version = "/ && mine { print "version = \"" new "\""; mine = 0; next }
  { print }
' Cargo.lock > Cargo.lock.new
mv Cargo.lock.new Cargo.lock

git diff --stat
