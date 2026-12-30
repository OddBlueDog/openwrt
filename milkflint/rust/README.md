# milkflintd

MilkFlint's router side in Rust.
One static `aarch64-unknown-linux-musl` binary (the router and the QEMU VM
both run it), installed by the `milkflint-daemon` package
(`package/milkflint/milkflint-daemon`).

## One feature, one process

A feature that crashes, hangs or leaks must take no other page with it.
So every feature's ubus objects are served by a process of their own,
`milkflintd serve <feature>`, one procd instance each
(`/etc/init.d/milkflintd`): respawned 2 s after a crash, however often,
with its own address-space limit. Each tool keeps its own path
(`/usr/libexec/milkflint/<tool>`, a link to the binary) and runs as its own
process, as the ucode programs did.

Inside a process, each call runs in a task of its own
(`crates/milkflint-ubus/src/bus.rs`): a handler that panics, errors or runs
past its deadline costs only that call (its caller gets a ubus status, the
log gets the reason), and the others carry on. This is why the release
profile keeps `panic = "unwind"`. Today rpcd runs every ucode plugin in one
process with one event loop, together with signing in: one slow plugin
holds up all of them.

The cost is small: a serving process has about 180 KB of memory of its own
(the binary's code is shared by all of them), measured in the VM.

Features that only read will run as an unprivileged user (procd's `user`),
so a bug in one can't be turned into root. Only the features that change
the system run as root.

## Layout

```text
crates/
  milkflint-core/        values, JSON and names as ucode has them, validated
                         input, SecretString, atomic files, locks
  milkflint-sys/         the OS boundary: Root (files under / or a fixture),
                         Clock, Runner (programs without a shell), Host (the
                         three together), UCI, netlink, nftables, signals
  milkflint-ubus/        ubus without libubus: blobmsg + serde, the ubusd
                         protocol, a self-healing Bus that serves and calls;
                         testing::FakeUbusd (feature "testing") for tests
  milkflint-collectors/  what always records: sensors, logs, airtime,
                         network quality, devices seen, usage history
  milkflint-network/     connections, VPN, the router's mode, speed limits,
                         priorities, tuning, DDNS, UPnP, mDNS, diagnostics
  milkflint-security/    device control, DNS filter, AdGuard Home, banIP,
                         HTTPS, the connections a firewall change ends
  milkflint-system/      dashboard, backup and reset, firmware and package
                         updates, USB storage, a UPS, internet over USB;
                         rtprio, bcrypt (the C helpers' replacements)
  milkflint-wireless/    roaming, mesh, driver settings, scans, radar
  milkflint-bench/       the Test Bench
  milkflintd/            the binary: tool dispatch by name, serve <feature>
coverage                 the tests on Linux in Docker, with their coverage
check.sh                 everything to run before a commit
fuzz/                    fuzz programs, a workspace of their own
dns/                     the DNS filter's own program, another workspace
dev/                     tools for trying a build in Docker or a VM
```

The features' crates follow one layout: each feature is split into `model.rs`
(pure logic), `wire.rs` (its ubus arguments and replies) and `service.rs`
(input and output through `milkflint-sys`).

A feature works on a `Host`. One with values or methods of its own wraps it
in an `Env` that derefs to it (`milkflint-system/src/pkg_update.rs` is the
short example), so files, programs, time, UCI and the log are written once.
Its tests make the same `Host` from a temporary `Root`, a `FakeRunner` and a
`FakeClock`.

## Checks

```bash
rust/check.sh
```

rustfmt, clippy (pedantic, nursery and the no-panic, checked-arithmetic
lints, all targets), cargo-deny, cargo-audit, cargo-nextest, the same tests
on Linux with the coverage floor, rustdoc, clippy for the router's target
and the fuzz programs, cargo-machete. `DEEP=1` adds miri on the codecs,
fuzzing and the release binary's size. The budgets are 8 MiB for the
daemon and 700 KiB for DNS. Both checks measure the executable Cargo
reports, including a cached build in a custom target directory.

The deep run gives each fuzz target `FUZZ_SECONDS` seconds (60 by default).
The 18 main targets and nine DNS targets run one after another, so allow
about 27 minutes for fuzzing alone. Compilation, coverage, Miri, DNS
mutation tests and the two timed service checks take additional time.

`rust/coverage` gives the lines the tests run of the code that ships, each
crate by itself, and with `-p <crate>` the lines none does. It builds the
tests for the router's target and runs them in a throwaway Linux container
(Docker, no network), so what only Linux has is run too. Every crate must
reach 98%. The check rejects a truncated LCOV record or a report missing
any requested crate. Use `-p` for each crate in a partial report.

The DNS mutation check requires a working baseline and at least one
viable mutant per crate. A test failure or timeout counts as catching a
mutant. Run `python3 rust/test_checks.py` to check both scripts offline.


Rust comes from rustup (`rust-toolchain.toml` pins it; `source/Dockerfile`
installs the same version for OpenWrt builds), and linking uses its own
`rust-lld`, so the build host needs no C cross toolchain.
