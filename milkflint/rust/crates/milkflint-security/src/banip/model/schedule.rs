//! banIP's update schedule (`milkflint.banip`: schedule, time, day): its
//! next time, and its marked block of root's crontab.

use milkflint_sys::schedule::Block;
pub use milkflint_sys::schedule::{cron_spec, next_update};

/// banIP's block of root's crontab.
pub const BLOCK: Block = Block {
    begin: "# milkflint-banip begin (managed by the web interface)",
    end: "# milkflint-banip end",
};

/// The block's line for `spec`.
pub fn line(spec: &str) -> String {
    format!("{spec} /usr/libexec/milkflint/banip-action reload")
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn, reason = "tests")]
mod tests {
    use super::*;

    #[test]
    fn the_crontab_block() {
        let old = "0 1 * * * x\n# milkflint-banip begin (managed by the web interface)\nold\n# milkflint-banip end\n\n";
        let crontab = |was: &str, spec: Option<&str>| BLOCK.crontab(was, spec.map(line).as_deref());
        assert_eq!(crontab(old, None), "0 1 * * * x\n");
        assert_eq!(
            crontab(old, Some("5 4 * * *")),
            "0 1 * * * x\n# milkflint-banip begin (managed by the web interface)\n5 4 * * * /usr/libexec/milkflint/banip-action reload\n# milkflint-banip end\n"
        );
        assert_eq!(crontab("", None), "");
        assert_eq!(crontab("\n\n", None), "");
        // banIP's own schedules, as its page offers them
        assert_eq!(
            cron_spec(Some("6h"), Some("21:05"), None).as_deref(),
            Some("5 21,3,9,15 * * *")
        );
    }
}
