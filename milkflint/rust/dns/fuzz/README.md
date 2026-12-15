# Fuzzing the DNS filter

[cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) (libFuzzer, with
AddressSanitizer) on the code that reads bytes the filter doesn't control.
A workspace of its own, built with nightly Rust; the router build and
`rust/dns/check.sh`'s everyday gates don't see it.

| Target | Reads | Checks |
| --- | --- | --- |
| `wire_query` | a packet from a device (`Query::parse`, `refusal`) | no panic, no hang; a refusal is never longer than the packet; every reply the filter can make to a query it could read is a well-formed response to that question |
| `wire_response` | an answer from the resolver (`Response::parse`) | no panic, no hang; every CNAME target handed out is a name in its own right, and there are no more of them than answer records |
| `domain` | arbitrary binary labels in valid DNS queries and CNAME answers | compares decisions with an independent label-by-label match, checks replies preserve the question and verifies the escaped spelling used in statistics |
| `personal_rule` | names submitted to “Let it through” and arbitrary personal rules files | verifies that an accepted name compiles to exactly one exception for that host and its descendants, and that saved rules compile to a valid exact table |
| `rules_line` | one line of a downloaded list, read each of the ways a list can be (`parse_line`) | no panic, no hang; every rule is on a lower-case host name, and on a whole top-level name only in a list that may hold those |
| `rules_stream` | a whole downloaded list, fed to the builder in pieces (`ListReader::feed`, `Builder::finish`), plain or as a gzip stream through the fetch's limits (`mfdns_fetch::Body`) | no panic, no hang; the index built passes `Index::validate`; cutting the bytes differently on the way in gives the same index, byte for byte, and a gzip stream that fails fails however it is cut and leaves nothing of the list |
| `index_lookup` | an index file, as it is and with its checksum made right again (`Index::validate`, then `hits`, the exact-string table, the lists' names) | no panic, no hang; what validates is looked into without walking past the deepest rule or naming a list the index does not have |
| `ctl_message` | a control message, as it follows a frame's length, and the settings file (`Request::decode`, `Response::decode`, `Config::decode`) | no panic, no hang; a message that decodes is written back as a frame of the allowed size that reads as the same message |
| `front_events` | sequences of events at the front: its own queries and answers, bytes of the fuzzer's from devices and from the resolver, TCP in any pieces, requests from the router's side, time passing (`Front::handle`, `Front::control`) | no panic, no hang; a query gets at most one answer, at the device that sent it; one datagram in sends at most one out; nothing waits past its deadline; the front holds what it started with |

## Running

From `rust/dns/`:

```bash
cargo +nightly fuzz run wire_query fuzz/corpus/wire_query fuzz/seeds/wire_query -- -max_total_time=900
```

The first folder is the working corpus (libFuzzer adds what reaches new
code; not in git), the second the seeds (`python3 -I fuzz/make-seeds`
writes them again). `DEEP=1 rust/dns/check.sh` runs each target for
`FUZZ_SECONDS` (60 by default); before a release, a day each.

A failure writes its input to `fuzz/artifacts/<target>/`. Replay it with
`cargo +nightly fuzz run <target> <file>`; once fixed, keep it as
`fuzz/seeds/<target>/regress-<what>` and add a unit test for it.
