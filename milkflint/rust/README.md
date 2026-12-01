# milkflintd

MilkFlint's router side in Rust: the work of `docs/rust-rewrite-plan.md`.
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
  milkflint-ubus/    ubus without libubus: blobmsg + serde, the ubusd
                     protocol, a self-healing Bus that serves and calls;
                     testing::FakeUbusd (feature "testing") for tests
  milkflint-core/    Error (-> ubus status), validated names, SecretString,
                     atomic files, flock
  milkflint-sys/     the OS boundary: Root (files under / or a fixture),
                     Clock, Runner (programs without a shell), sched
  milkflint-system/  rtprio, bcrypt (the C helpers' replacements)
  milkflintd/        the binary: tool dispatch by name, serve <feature>
```

Feature crates (`milkflint-collectors`, `-security`, `-network`,
`-wireless`, `-bench`, more of `-system`) follow the plan's layout, each
feature split into `model.rs` (pure logic), `wire.rs` (its ubus arguments
and replies), `service.rs` (input and output through `milkflint-sys`).

## How a feature moves over

1. Port its `rpcd.uc` (and `bin/*`) with the same object, methods,
   argument types and replies. Arguments are checked as rpcd checked them
   (unknown or mistyped: invalid argument), except that a number of any
   width fits a number argument.
2. Compare: in the VM, the old plugin and the new process answer the same
   calls side by side (`rust/dev/parity`), and their JSON must match.
3. Add it to `crates/milkflintd/src/features.rs`, delete the `.uc`; the
   package and `pnpm push-vm` then stop installing it, and push-vm removes
   the old plugin from the VM.
4. End-to-end router tests must pass.

## Checks

```bash
rust/check.sh
```

rustfmt, clippy (pedantic, nursery and the no-panic, checked-arithmetic
lints, all targets), cargo-deny, cargo-audit, cargo-nextest, rustdoc,
clippy for the router's target, cargo-machete. `DEEP=1` adds coverage
(cargo-llvm-cov), miri on the codecs and the release binary's size
(budget 4.5 MB; 1.1 MB at the start).


Rust comes from rustup (`rust-toolchain.toml` pins it; `source/Dockerfile`
installs the same version for OpenWrt builds), and linking uses its own
`rust-lld`, so the build host needs no C cross toolchain.
