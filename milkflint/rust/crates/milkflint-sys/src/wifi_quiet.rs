//! The logs keeper's note that the Wi-Fi firmware is in trouble: until the
//! time in it, nobody asks the firmware for what can wait.

use crate::Root;

/// Until when (seconds since 1970).
pub const FILE: &str = "/tmp/milkflint/wifi-quiet";
/// A time further ahead than this is from before the clock was set back.
const MAX_AHEAD: i64 = 600;

/// Whether the firmware may be asked at `now`.
pub fn calm(root: &Root, now: i64) -> bool {
    let until = root.read_or_empty(FILE).trim().parse::<i64>();
    !until.is_ok_and(|until| until > now && until.saturating_sub(now) <= MAX_AHEAD)
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn, reason = "tests")]
mod tests {
    use super::*;

    #[test]
    fn quiet_until_the_time_in_the_file() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::at(dir.path());
        assert!(calm(&root, 1000), "nothing said");
        root.mkdir_all("/tmp/milkflint");
        for (text, is) in [
            ("1120\n", false),
            ("1001", false),
            ("1000\n", true),
            ("900\n", true),
            // the clock went back: not for hours
            ("1600\n", false),
            ("1601\n", true),
            ("9223372036854775807\n", true),
            ("", true),
            ("soon\n", true),
        ] {
            root.write_atomic(FILE, text.as_bytes(), 0o644)?;
            assert_eq!(calm(&root, 1000), is, "{text:?}");
        }
        Ok(())
    }
}
