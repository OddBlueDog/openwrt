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
| `wifi_beacon` | a beacon's elements, as any access point nearby can send them (`nl80211::parse_ies`, `scan::model::network`) | no panic; a width there is, with the network's own channel inside the span it's shown to use |
| `kernel_msgs` | rtnetlink's and nl80211's messages (`netlink::parse`, `nl80211::read_reply`, `parse_station`, `parse_bss` and the like) | no panic, no hang |
| `dns_replies` | a DNS answer, by each of the readers there are (`resolv`, Test bench's, Network Quality's) | no panic, no hang; they agree where names end, on the rcode and on a name's addresses |
| `uci_text` | a config file, its saved changes and `Batch::set` | accepted values round-trip, empty values delete the option and rejected values leave it unchanged |
| `ovpn_import` | a provider's `.ovpn` file (`openvpn::import::sanitise`) | no panic; no option that runs a program or changes the router is left; no line too long; the result is taken unchanged a second time |
| `yaml_edit` | AdGuard Home's settings: any text, then valid files made from the bytes (`yaml::parse`, `set`) | no panic; every value reads as written, and still does after another is changed |
| `ere_lists` | banIP's patterns (`ere::Regex`) and address lists (`lists`) | no panic, no hang; networks overlap both ways or neither |
| `hid_ups` | a USB device's report descriptor and its reports (`ups::descriptor`, `ups::model::Gauge`) | no panic, no hang; never more fields than the limit; no percentage over what it can be |
| `mdns_packet` | multicast DNS from a device on a paired subnet, through the reflector (`mdns::packet`, `mdns::reflector`) | no panic, no hang; what is sent reads back, fits and has no link-local address; never back where it came from |
| `icmp_reply` | any packet on the probe socket of Smart Queue's varying speed (`autorate::icmp::reply`, `Prober::accept`) | no panic; a probe is answered once |
| `conntrack` | the kernel's connection list, for the devices whose time is counted (`traffic::parse_flow`, `Meter::read`) | no panic, no hang |
| `text_readers` | conntrack's table, `/proc`, time zones, radar, OpenVPN's, UPnP's and Wi-Fi's status, log lines | no panic, no hang |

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
- `yaml_edit` (2026-12-26): a text of several lines (`certificate_chain: |`,
  as AdGuard Home keeps a pasted certificate) ended the reading, so what
  came after it was missing, and a setting there was written into the
  middle of the certificate. `yaml::Parser::scalar` now passes over its
  lines, and `yaml::set` adds nothing to a file it couldn't read to the end
  (`a_change_leaves_a_pasted_certificate_whole`).
