# Test data

## wifi-scan-bss.json, wifi-scan-ucode.json

The networks the pretend nl80211 module a test nl80211 fixture hears,
exported by a
ucode script that calls the module's `request(NL80211_CMD_GET_SCAN)` and writes
each BSS with its elements' bytes as base64; and the state file main's
`/usr/libexec/milkflint/wifi-scan` wrote for them, run on that module as
`wifi-scan.sh` runs it. `scan::model`'s tests read every network through the
Rust parser and compare it byte for byte with ucode's `%J`.
