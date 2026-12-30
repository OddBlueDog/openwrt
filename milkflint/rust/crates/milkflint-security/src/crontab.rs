//! Root's crontab, which the user's own lines and two features' schedules
//! share: each has a marked block of its own there.

use milkflint_sys::schedule::Block;
use milkflint_sys::{Cmd, Host, Runner};

/// Root's crontab.
pub const CRONTAB: &str = "/etc/crontabs/root";
const CRON_INIT: &str = "/etc/init.d/cron";

/// Puts `line` in `block` (none: takes the block out) and has cron read it.
///
/// Every other line stays as it is, byte for byte: they are the user's. A
/// crontab that can't be read is left alone.
pub async fn sync<R: Runner>(host: &Host<R>, block: Block, line: Option<&str>) {
    let Ok(old) = host.root.read_bytes(CRONTAB) else {
        return;
    };
    // each byte as the character of its number, and back: whatever the
    // encoding, nothing is lost, and the block itself is ASCII
    let old: String = old
        .unwrap_or_default()
        .into_iter()
        .map(char::from)
        .collect();
    let text = block.crontab(&old, line);
    if text == old {
        return;
    }
    let bytes: Vec<u8> = text.chars().filter_map(|c| u8::try_from(c).ok()).collect();
    host.root.mkdir_all("/etc/crontabs");
    if host.root.write_atomic(CRONTAB, &bytes, 0o600).is_ok() {
        for what in ["enable", "restart"] {
            // a monitor told to stop meanwhile doesn't leave cron stopped
            let init = Cmd::new(CRON_INIT).arg(what).keep_on_drop();
            drop(host.run(init).await);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use milkflint_sys::{FakeClock, FakeRunner, Root};

    use super::*;

    const BLOCK: Block = Block {
        begin: "# begin",
        end: "# end",
    };

    fn router(crontab: Option<&[u8]>) -> (tempfile::TempDir, Host<FakeRunner>) {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::new(
            Root::at(dir.path()),
            FakeRunner::new(),
            FakeClock::default(),
        );
        if let Some(text) = crontab {
            host.root.mkdir_all("/etc/crontabs");
            host.root.write_atomic(CRONTAB, text, 0o600).unwrap();
        }
        (dir, host)
    }

    fn ran(host: &Host<FakeRunner>) -> Vec<String> {
        host.runner.seen().iter().map(Cmd::display).collect()
    }

    const RESTARTED: [&str; 2] = ["/etc/init.d/cron enable", "/etc/init.d/cron restart"];

    #[tokio::test]
    async fn the_users_lines_stay_whatever_their_encoding() {
        let own = b"# d\xe9marrage\n0 5 * * * /root/backup\n";
        let (_dir, host) = router(Some(own));
        sync(&host, BLOCK, Some("5 4 * * * x")).await;
        let mut with = own.to_vec();
        with.extend_from_slice(b"# begin\n5 4 * * * x\n# end\n");
        assert_eq!(host.root.read_bytes(CRONTAB).unwrap(), Some(with));
        assert_eq!(ran(&host), RESTARTED);
        // the same again: nothing for cron to read
        sync(&host, BLOCK, Some("5 4 * * * x")).await;
        assert_eq!(ran(&host).len(), 2);
        sync(&host, BLOCK, None).await;
        assert_eq!(host.root.read_bytes(CRONTAB).unwrap(), Some(own.to_vec()));
        assert_eq!(ran(&host).len(), 4);
    }

    #[tokio::test]
    async fn the_first_line_makes_the_crontab() {
        let (_dir, host) = router(None);
        sync(&host, BLOCK, None).await;
        assert!(!host.root.exists(CRONTAB));
        sync(&host, BLOCK, Some("5 4 * * * x")).await;
        let text = host.root.read_or_empty(CRONTAB);
        assert_eq!(text, "# begin\n5 4 * * * x\n# end\n");
        let whole = |what| Cmd::new(CRON_INIT).arg(what).keep_on_drop();
        assert_eq!(host.runner.seen(), [whole("enable"), whole("restart")]);
    }

    #[tokio::test]
    async fn one_that_cannot_be_read_or_written_is_left_alone() {
        // a folder where the file should be
        let (_dir, host) = router(None);
        host.root.mkdir_all(CRONTAB);
        sync(&host, BLOCK, Some("5 4 * * * x")).await;
        assert!(host.root.path(CRONTAB).is_dir());
        // a link to nowhere where the folder should be: read as missing,
        // and then no place to write it
        let (_dir2, other) = router(None);
        other.root.mkdir_all("/etc");
        std::os::unix::fs::symlink("nowhere/x", other.root.path("/etc/crontabs")).unwrap();
        sync(&other, BLOCK, Some("5 4 * * * x")).await;
        assert!(!other.root.exists(CRONTAB));
        assert!(ran(&host).is_empty() && ran(&other).is_empty());
    }
}
