# Fuzzing milkflintd's parsers

[cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) (libFuzzer, with
AddressSanitizer) on the code that reads bytes milkflintd doesn't control.
A workspace of its own, built with nightly Rust; the router build and
`rust/check.sh`'s everyday gates don't see it.

| Target | Reads | Checks |
| --- | --- | --- |
| `ubus_message` | a message from ubusd: the 12-byte start (`proto::parse_start`), then its attributes (`proto::Fields::parse`) | no panic, no hang |
| `ubus_blobmsg` | call arguments and replies (`from_table_bytes`, `from_reply_bytes`) | no panic; what decodes encodes and decodes to the same value |
| `json_parse` | the JSON reader every state file goes through (`ucjson::parse`, ucode's lenient `json()`) | no panic; what parses prints as JSON that parses and prints the same |
| `nft_reply` | netlink batch replies (`nft::parse_reply`) and batch encoders (`replace_batch`, `update_batch`) | no panic; never both acked and errored; valid netlink framing with `NLM_F_ACK` only on `BATCH_END` |
| `inet_intervals` | IPv4/IPv6 interval coalescing (`inet::coalesce_intervals`) on untrusted strings | no panic; nft-safe tokens only (`[0-9a-fA-F.:/-]`); sorted, disjoint, non-adjacent coverage |

## Running

From `rust/`:

```bash
cargo install --locked cargo-fuzz      # once
fuzz/make-seeds                        # once: fuzz/seeds/<target>
cargo +nightly fuzz run ubus_blobmsg fuzz/corpus/ubus_blobmsg fuzz/seeds/ubus_blobmsg -- -max_total_time=900
```

The first folder is the working corpus (libFuzzer adds what reaches new
code; not in git), the second the seeds. `DEEP=1 rust/check.sh` runs each
target for `FUZZ_SECONDS` (60 by default).

A failure writes its input to `fuzz/artifacts/<target>/`. Replay it with
`cargo +nightly fuzz run <target> <file>`; once fixed, keep it as
`fuzz/seeds/<target>/regress-<what>` and add a unit test for it.

## Found so far

- `ubus_blobmsg` (2026-11-30): a blobmsg name whose length took in a NUL
  (`ne\x01\0`) kept the NUL; libubus's `blobmsg_name()` gives C readers
  the name up to it. `blob::MsgAttr::parse` now does the same
  (`regress-name-with-nul`, `names_stop_at_nul_like_blobmsg_name`).
