#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

for tool in cargo-machete@0.10.1 cargo-deny@0.22.3; do
  command -v "${tool%@*}" >/dev/null || {
    echo "missing ${tool%@*}, install it with: cargo install --locked $tool"
    exit 1
  }
done

step() { printf '\n== %s\n' "$1"; }

step "formatting"
cargo fmt --all --check
cargo fmt --manifest-path fuzz/Cargo.toml --check

step "no comments"
if grep -rnE '(^|[[:space:]])(//|/\*)' --include='*.rs' crates bins fuzz/fuzz_targets; then
  echo "remove the comments above"
  exit 1
fi

step "links in the docs"
./scripts/check-links.sh

step "lints and dead code"
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

step "unused dependencies"
cargo machete

step "dependency security, licences and sources"
cargo deny --log-level error check

step "tests"
cargo test --workspace --all-features --locked

step "benchmarks run once, without measuring"
cargo test --workspace --bench '*' --all-features --locked

printf '\nall checks passed\n'
