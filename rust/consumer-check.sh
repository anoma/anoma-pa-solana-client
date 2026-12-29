#!/usr/bin/env bash
# Builds the crate as `cargo package` makes it from an empty project, once for
# each feature. The project has no lock file, so cargo takes the newest version
# that each requirement of the crate allows, as it does for a new consumer.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo package --no-verify --allow-dirty -p anoma-pa-solana-bindings
version="$(cargo pkgid -p anoma-pa-solana-bindings | sed 's/.*[#@]//')"
target="$PWD/target"
consumer="$(mktemp -d)"
trap 'rm -rf "$consumer"' EXIT
tar -xzf "$target/package/anoma-pa-solana-bindings-$version.crate" -C "$consumer"
for feature in solana arm rpc estimate; do
  project="$consumer/$feature"
  mkdir -p "$project/src"
  cat > "$project/Cargo.toml" <<TOML
[package]
name = "consumer"
version = "0.0.0"
edition = "2021"

[dependencies]
anoma-pa-solana-bindings = { path = "../anoma-pa-solana-bindings-$version", default-features = false, features = ["$feature"] }

[workspace]
TOML
  echo "pub use anoma_pa_solana_bindings as pa;" > "$project/src/lib.rs"
  (cd "$project" && CARGO_TARGET_DIR="$target/consumer" cargo check)
  echo "$feature: ok"
done
