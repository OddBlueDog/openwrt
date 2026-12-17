#!/usr/bin/env bash
# Every gate milkflintd's code passes before a commit (as ui's `pnpm check`):
#   rust/check.sh           all of them
#   DEEP=1 rust/check.sh    ... and coverage, miri, the binary's size and fuzzing
# The DNS filter (rust/dns, a workspace of its own) is checked by dns/check.sh,
# run from here as the last step; DEEP is passed on to it.
set -euo pipefail
cd "$(dirname "$0")"

echo "==> rustfmt"
cargo fmt --all -- --check

echo "==> clippy (the workspace's strict lints, all targets)"
cargo clippy --workspace --all-targets --all-features -- -D warnings

echo "==> cargo-deny (licenses, advisories, bans, sources)"
cargo deny --log-level error check

echo "==> cargo-audit (RustSec)"
cargo audit -q

echo "==> cargo-nextest (unit, property and integration tests)"
cargo nextest run --workspace --all-features --no-fail-fast --status-level fail

echo "==> rustdoc (broken intra-doc links)"
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps -q

echo "==> the router's target (aarch64-unknown-linux-musl)"
cargo clippy --target aarch64-unknown-linux-musl --workspace -q -- -D warnings

echo "==> unused dependencies (cargo-machete)"
cargo machete

if [[ "${DEEP:-}" == 1 ]]; then
  echo "==> coverage (cargo-llvm-cov)"
  cargo llvm-cov nextest --workspace --summary-only
  echo "==> undefined behaviour (miri: the codecs and parsers)"
  MIRIFLAGS=-Zmiri-disable-isolation PROPTEST_CASES=16 cargo +nightly miri test -p milkflint-ubus -p milkflint-core
  echo "==> the release binary's size (budget 4.5 MB)"
  cargo build --release --target aarch64-unknown-linux-musl -q -p milkflintd
  size=$(stat -f %z target/aarch64-unknown-linux-musl/release/milkflintd 2> /dev/null ||
    stat -c %s target/aarch64-unknown-linux-musl/release/milkflintd)
  echo "    $((size / 1024)) KiB"
  ((size <= 4718592)) || { echo "error: over the 4.5 MB budget" >&2; exit 1; }
  cargo bloat --release --target aarch64-unknown-linux-musl -p milkflintd --crates -n 15
  echo "==> fuzzing (fuzz/: ubus, JSON, netlink and intervals, ${FUZZ_SECONDS:-60} s each)"
  (cd fuzz && cargo clippy -q --bins -- -D warnings)
  for t in ubus_message ubus_blobmsg json_parse nft_reply inet_intervals; do
    mkdir -p "fuzz/corpus/$t"
    cargo +nightly fuzz run "$t" "fuzz/corpus/$t" "fuzz/seeds/$t" -- \
      -max_total_time="${FUZZ_SECONDS:-60}" -timeout=10 -print_final_stats=1 2>&1 |
      grep -E '^(Done|stat::number_of_executed_units)|SUMMARY|panicked'
  done
fi
echo "==> the DNS filter's workspace (dns/check.sh, with its own gates)"
dns/check.sh

echo "==> all checks passed"
