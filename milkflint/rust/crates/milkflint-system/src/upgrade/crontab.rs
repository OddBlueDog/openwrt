//! What the scheduled jobs name: a file of the user's own that a job runs
//! starts picked on the Upgrade page, since the job itself is kept. It's a
//! guess from the crontabs' text, never more: nothing is run or expanded,
//! and a name that's only an argument counts too.

use std::collections::HashSet;

use milkflint_sys::Root;

/// Each user's scheduled jobs. An upgrade keeps them.
const CRONTABS: &str = "/etc/crontabs";

/// A user's home, for the `~/` and `$HOME/` of their jobs.
fn home<'a>(passwd: &'a str, user: &str) -> Option<&'a str> {
    let mut fields = passwd
        .lines()
        .map(|l| l.split(':'))
        .find_map(|mut f| (f.next()? == user).then_some(f))?;
    fields.nth(4).filter(|h| h.starts_with('/'))
}

/// The words of a line as the shell has them: quotes and `\` keep a name
/// whole, its own signs end one, `#` in front of a word starts a comment.
/// What's in quotes may be a command itself (`sh -c '…'`), so its own words
/// count as well.
fn split(line: &str, words: &mut Vec<String>) {
    let ends = |c: char| c.is_whitespace() || "`;&|()<>=".contains(c);
    let mut word = String::new();
    let mut quoted: Option<(char, String)> = None;
    let mut bare = true;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if let Some((quote, inside)) = &mut quoted {
            if c == *quote {
                if inside.contains(ends) {
                    split(inside, words);
                }
                word.push_str(inside);
                quoted = None;
            } else if c == '\\' && *quote == '"' {
                inside.extend(chars.next());
            } else {
                inside.push(c);
            }
        } else if c == '"' || c == '\'' {
            quoted = Some((c, String::new()));
            bare = false;
        } else if c == '\\' {
            word.extend(chars.next());
            bare = false;
        } else if c == '#' && bare && word.is_empty() {
            break;
        } else if ends(c) {
            words.push(std::mem::take(&mut word));
            bare = true;
        } else {
            word.push(c);
        }
    }
    words.push(word);
}

/// What every user's jobs name.
pub(super) fn words(root: &Root) -> HashSet<String> {
    let passwd = root.read_lossy("/etc/passwd").unwrap_or_default();
    let mut all = HashSet::new();
    for user in root.list(CRONTABS) {
        let text = root
            .read_lossy(format!("{CRONTABS}/{user}"))
            .unwrap_or_default();
        let home = home(&passwd, &user).or_else(|| (user == "root").then_some("/root"));
        let mut words = Vec::new();
        for line in text.lines() {
            split(line, &mut words);
        }
        all.extend(words.into_iter().filter(|w| !w.is_empty()).map(|word| {
            let rest = ["~/", "$HOME/", "${HOME}/"]
                .iter()
                .find_map(|h| word.strip_prefix(h));
            match rest.zip(home) {
                Some((rest, home)) => format!("{}/{rest}", home.trim_end_matches('/')),
                None => word,
            }
        }));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(line: &str) -> Vec<String> {
        let mut words = Vec::new();
        split(line, &mut words);
        words.retain(|w| !w.is_empty() && w != "*");
        words
    }

    #[test]
    fn words_are_the_shells() {
        for (line, words) in [
            (
                "* * * * * /bin/a >/dev/null 2>&1",
                &["/bin/a", "/dev/null", "2", "1"][..],
            ),
            (
                "* * * * * '/srv/my job.sh' now",
                &["/srv/my", "job.sh", "/srv/my job.sh", "now"],
            ),
            (
                "* * * * * \"/srv/my job.sh\"",
                &["/srv/my", "job.sh", "/srv/my job.sh"],
            ),
            ("* * * * * /srv/my\\ job.sh", &["/srv/my job.sh"]),
            ("* * * * * /srv/'a'\"b\".sh", &["/srv/ab.sh"]),
            (
                "* * * * * \"/srv/say \\\"x\\\"\"",
                &["/srv/say", "x", "/srv/say \"x\""],
            ),
            (
                "* * * * * sh -c 'cd /srv; ./a'",
                &["sh", "-c", "cd", "/srv", "./a", "cd /srv; ./a"],
            ),
            // a comment, and what only looks like one
            ("# * * * * * /bin/a", &[]),
            ("  # * * * * * /bin/a", &[]),
            ("* * * * * /bin/a # /bin/b", &["/bin/a"]),
            ("* * * * * /bin/a#b", &["/bin/a#b"]),
            ("* * * * * /bin/a '#' /bin/b", &["/bin/a", "#", "/bin/b"]),
            ("* * * * * /bin/a \\# /bin/b", &["/bin/a", "#", "/bin/b"]),
            ("PATH=/srv/bin:/bin", &["PATH", "/srv/bin:/bin"]),
            // never closed
            ("* * * * * 'x", &[]),
            ("* * * * * x\\", &["x"]),
        ] {
            assert_eq!(said(line), words, "{line}");
        }
    }

    #[test]
    fn each_users_home_is_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        root.mkdir_all("/etc/crontabs");
        let write = |path: &str, text: &str| std::fs::write(root.path(path), text).unwrap();
        write("/etc/crontabs/root", "* * * * * ~/a; $HOME/b; ${HOME}/c\n");
        write("/etc/crontabs/ann", "* * * * * ~/a\n");
        write("/etc/crontabs/gone", "* * * * * ~/a\n");
        let has = |path: &str| words(&root).contains(path);
        // before anybody can say where root lives
        assert!(has("/root/a") && has("/root/b") && has("/root/c"));
        write(
            "/etc/passwd",
            "root:x:0:0:root:/data/root/:/bin/ash\nann:x:1000:1000:ann:/home/ann:/bin/ash\n",
        );
        assert!(has("/data/root/a") && has("/home/ann/a") && !has("/root/a"));
        // cron runs nothing for a user there isn't
        assert!(has("~/a"));
    }
}
