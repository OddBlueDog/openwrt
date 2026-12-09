//! banIP's update schedule (`milkflint.banip`: schedule, time, day) as a
//! crontab line, the next time it runs, and the marked block of root's
//! crontab it lives in.

use milkflint_sys::schedule::Block;
pub use milkflint_sys::schedule::{cron_spec, next_update};

/// The block's first line.
pub const BEGIN: &str = "# milkflint-banip begin (managed by the web interface)";
/// Its last.
pub const END: &str = "# milkflint-banip end";

/// banIP's block of root's crontab.
const BLOCK: Block = Block {
    begin: BEGIN,
    end: END,
};

/// Root's crontab with the block for `spec` (none: the block taken out),
/// as banip-sync writes it.
pub fn crontab(old: &str, spec: Option<&str>) -> String {
    let line = spec.map(|s| format!("{s} /usr/libexec/milkflint/banip-action reload"));
    BLOCK.crontab(old, line.as_deref())
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn, reason = "tests")]
mod tests {
    use super::*;

    #[test]
    fn the_crontab_block() {
        let old = "0 1 * * * x\n# milkflint-banip begin (managed by the web interface)\nold\n# milkflint-banip end\n\n";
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
