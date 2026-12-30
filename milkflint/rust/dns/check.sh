#!/usr/bin/env bash
# Every gate the DNS filter's code passes before a commit. rust/check.sh runs
# this as its last step.
#   rust/dns/check.sh           the everyday gates
#   DEEP=1 rust/dns/check.sh    ... and the deep floors: Miri, mutation
#                               testing, the binary's size, a minute of
#                               an idle front and fuzzing (see the end)
#
# What only Linux has (the front's sockets, epoll, signalfd, the index's
# mapping, the front itself) is built for the router's target and tested in
# a throwaway Linux container (../coverage, dev/linux-run): that needs
# Docker. Without it, the everyday gates say loudly that those tests did
# not run; the deep ones fail.
set -euo pipefail
cd "$(dirname "$0")"
router=aarch64-unknown-linux-musl

echo "==> dns: rustfmt"
cargo fmt --all -- --check

echo "==> dns: clippy (the workspace's strict lints, all targets)"
cargo clippy --workspace --all-targets --all-features -- -D warnings

echo "==> dns: clippy for the router's target ($router), the Linux tests included"
cargo clippy --target "$router" --workspace --all-targets --all-features -q -- -D warnings
# the kill-switch build: the index read into memory, not mapped
cargo clippy --target "$router" -p mfdns-sys --all-targets --no-default-features -q -- -D warnings

echo "==> dns: clippy for the fuzz programs (fuzz/, a workspace of its own)"
(cd fuzz && cargo clippy -q --bins -- -D warnings)

echo "==> dns: cargo-deny (licenses, advisories, bans, sources)"
cargo deny --log-level error check

echo "==> dns: cargo-audit (RustSec)"
cargo audit -q

echo "==> dns: unused dependencies (cargo-machete)"
cargo machete

echo "==> dns: rustdoc (missing docs, broken intra-doc links), here and for the router"
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps -q
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps -q --target "$router"

echo "==> dns: cargo-nextest (unit, property and integration tests)"
cargo nextest run --workspace --all-features --no-fail-fast --status-level fail

# Runs `cargo test` for the router's target in the Linux container.
linux_test() {
  CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUNNER="$PWD/dev/linux-run" \
    cargo test --target "$router" -q --no-fail-fast "$@"
}

echo "==> dns: all of them on Linux, in a container, with at least 98% of each crate's lines covered"
if docker info > /dev/null 2>&1; then
  ../coverage --dns --min 98
  echo "==> dns: the same with the index read, not mapped (the kill-switch build)"
  linux_test -p mfdns-sys --no-default-features --test linux
else
  echo "!!! dns: Docker is not reachable: the Linux tests DID NOT RUN" >&2
  echo "!!! (the front's sockets, its loop, signals, the index's mapping, the front itself)" >&2
  if [[ "${DEEP:-}" == 1 ]]; then
    exit 1
  fi
fi

if [[ "${DEEP:-}" == 1 ]]; then
  # The deep floors.
  echo "==> dns: every A and AAAA lookup in two synthetic blocklists, including children and near misses"
  cargo test --release -p mfdns-policy --lib -- --ignored --exact tests::every_name_in_two_large_blocklists

  # 85% of mutants caught
  floor_crates=(mfdns-wire mfdns-index mfdns-rules mfdns-policy)
  # no_std: run under Miri
  pure_crates=(mfdns-types mfdns-wire mfdns-index mfdns-rules mfdns-policy mfdns-stats mfdns-ctl mfdns-front)
  fuzz_targets=(wire_query wire_response domain personal_rule rules_line rules_stream
    index_lookup ctl_message front_events)

  # Under an interpreter a generated case costs seconds: a few of each
  # property are run, and the tests that go through thousands of files are
  # left to the native run above (they are marked in the source).
  echo "==> dns: undefined behaviour (Miri on the no_std crates)"
  MIRIFLAGS=-Zmiri-disable-isolation PROPTEST_CASES=4 \
    cargo +nightly miri test "${pure_crates[@]/#/--package=}"

  echo "==> dns: mutation testing, at least 85% caught in each of: ${floor_crates[*]}"
  for crate in "${floor_crates[@]}"; do
    ./check-mutations "$crate"
  done

  echo "==> dns: an idle front never wakes, for a minute (13.2, 15)"
  IDLE_SECONDS=60 linux_test -p milkflint-dns --test front -- --exact an_idle_front_never_wakes
  echo "==> dns: a new index's mark goes after half a minute of service"
  linux_test -p milkflint-dns --test front -- --ignored --exact \
    the_mark_goes_once_the_index_has_served_half_a_minute

  echo "==> dns: the release binary's size (budget 700 KiB for stage 1)"
  cargo build --release --target "$router" -q -p milkflint-dns --message-format=json-render-diagnostics |
    python3 ../check_size.py milkflint-dns

  echo "==> dns: fuzzing (fuzz/, ${FUZZ_SECONDS:-60} s a target)"
  for target in "${fuzz_targets[@]}"; do
    mkdir -p "fuzz/corpus/$target"
    cargo +nightly fuzz run "$target" "fuzz/corpus/$target" "fuzz/seeds/$target" -- \
      -max_total_time="${FUZZ_SECONDS:-60}" -timeout=10 -print_final_stats=1 2>&1 |
      grep -E '^(Done|stat::number_of_executed_units)|SUMMARY|panicked'
  done
fi

echo "==> dns: all checks passed"
