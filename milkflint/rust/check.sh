#!/usr/bin/env bash
# Every gate milkflintd's code passes before a commit (as ui's `pnpm check`):
#   rust/check.sh           all of them
#   DEEP=1 rust/check.sh    ... and miri, the binary's size and fuzzing
# The tests run here and, for the router's target, in a throwaway Linux
# container, which needs Docker (see rust/coverage). Without it, the everyday
# gates say loudly that those did not run; the deep ones fail.
# The DNS filter (rust/dns, a workspace of its own) is checked by dns/check.sh,
# run from here as the last step; DEEP is passed on to it.
set -euo pipefail
cd "$(dirname "$0")"

echo "==> coverage, mutation and size check tests"
python3 test_checks.py

echo "==> rustfmt"
cargo fmt --all -- --check

echo "==> clippy (the workspace's strict lints, all targets)"
cargo clippy --workspace --all-targets --all-features -- -D warnings

echo "==> cargo-deny (licenses, advisories, bans, sources)"
cargo deny --log-level error check

echo "==> the notices of the libraries both programs are built with"
if [[ -d ../ui/node_modules ]]; then
  node ../ui/scripts/notices.ts --check
else
  echo "!!! ui/node_modules is missing (pnpm install in ui/): the notices WERE NOT CHECKED" >&2
fi

echo "==> cargo-audit (RustSec)"
cargo audit -q

echo "==> cargo-nextest (unit, property and integration tests)"
cargo nextest run --workspace --all-features --no-fail-fast --status-level fail

echo "==> all of them on Linux, in a container, with at least 98% of each crate's lines covered"
if docker info > /dev/null 2>&1; then
  ./coverage --min 98
else
  echo "!!! Docker is not reachable: the Linux tests and the coverage floor DID NOT RUN" >&2
  [[ "${DEEP:-}" != 1 ]] || exit 1
fi

echo "==> rustdoc (broken intra-doc links)"
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps -q

echo "==> the router's target (aarch64-unknown-linux-musl)"
cargo clippy --target aarch64-unknown-linux-musl --workspace --all-targets -q -- -D warnings

echo "==> clippy for the fuzz programs (fuzz/, a workspace of its own)"
(cd fuzz && cargo clippy -q --bins -- -D warnings)

echo "==> unused dependencies (cargo-machete)"
cargo machete

if [[ "${DEEP:-}" == 1 ]]; then
  echo "==> undefined behaviour (miri: the codecs and parsers)"
  MIRIFLAGS=-Zmiri-disable-isolation PROPTEST_CASES=16 cargo +nightly miri test -p milkflint-ubus -p milkflint-core
  # cargo-bloat leaves its binary with symbols at the release path. Build
  # and measure the normal stripped binary last, even if the report fails.
  echo "==> code size by crate"
  report_exit=0
  cargo bloat --release --target aarch64-unknown-linux-musl -p milkflintd --crates -n 15 || report_exit=$?
  echo "==> the release binary's size (budget 8 MiB)"
  cargo build --release --target aarch64-unknown-linux-musl -q -p milkflintd --message-format=json-render-diagnostics |
    python3 check_size.py milkflintd
  ((report_exit == 0)) || exit "$report_exit"
  echo "==> fuzzing (fuzz/: every reader of outside bytes, ${FUZZ_SECONDS:-60} s each)"
  for t in ubus_message ubus_blobmsg json_parse nft_reply inet_intervals wifi_beacon kernel_msgs \
    dns_replies uci_text ovpn_import yaml_edit ere_lists hid_ups cellular \
    text_readers mdns_packet icmp_reply conntrack; do
    mkdir -p "fuzz/corpus/$t"
    cargo +nightly fuzz run "$t" "fuzz/corpus/$t" "fuzz/seeds/$t" -- \
      -max_total_time="${FUZZ_SECONDS:-60}" -timeout=10 -print_final_stats=1 2>&1 |
      grep -E '^(Done|stat::number_of_executed_units)|SUMMARY|panicked'
  done
fi
echo "==> the DNS filter's workspace (dns/check.sh, with its own gates)"
dns/check.sh

echo "==> all checks passed"
