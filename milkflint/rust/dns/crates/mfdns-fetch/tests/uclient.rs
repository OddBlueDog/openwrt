//! `Uclient` against stand-ins for `uclient-fetch`: shell scripts that
//! check how they are called and answer as it does.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the test writes the stand-in programs and the lists they serve"
)]
#![expect(
    clippy::shadow_unrelated,
    reason = "a test goes through its cases one after another under the same names"
)]

use core::time::Duration;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use mfdns_fetch::{Failure, Fetcher, Limits, Uclient};
use {miniz_oxide as _, proptest as _};

/// A file of this test's own in the build's temporary directory.
fn scratch(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("mfdns-fetch-{name}"))
}

/// A stand-in program running `body` as a shell script.
fn program(name: &str, body: &str) -> PathBuf {
    let path = scratch(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn fetch(program: PathBuf, limits: Limits, url: &str) -> Result<Vec<u8>, Failure> {
    let now = || Duration::ZERO;
    let mut fetcher = Uclient::new(program, limits, &now);
    let mut list = Vec::new();
    let len = fetcher.fetch(url, &mut |piece| list.extend_from_slice(piece))?;
    // what it counted is what it handed on
    if usize::try_from(len).ok() == Some(list.len()) {
        Ok(list)
    } else {
        Err(Failure::Network(None))
    }
}

#[test]
fn it_is_called_as_uclient_fetch_wants_and_its_output_is_the_list() {
    let list = scratch("served.txt");
    std::fs::write(&list, "||ads.example.com^\n").unwrap();
    // the arguments, in order, or it says so and fails
    let fake = program(
        "args",
        &format!(
            "[ \"$*\" = '-q -O - -T 30 --header=Accept-Encoding: gzip https://lists.example/a?key=s3cret' ] || \
             {{ echo \"called with: $*\" >&2; exit 9; }}\n\
             cat '{}'",
            list.display()
        ),
    );
    let got = fetch(fake, Limits::DEFAULT, "https://lists.example/a?key=s3cret").unwrap();
    assert_eq!(got, b"||ads.example.com^\n");
    // the silence limit is passed on, a whole second at least
    let fake = program("silence", "[ \"$5\" = 1 ] || exit 9\necho '||a.example^'");
    let limits = Limits {
        silence: Duration::from_millis(10),
        ..Limits::DEFAULT
    };
    assert!(fetch(fake, limits, "https://x.example/").is_ok());
}

#[test]
fn what_goes_wrong_says_why() {
    // the program is not there
    let missing = scratch("no-such-program");
    assert!(matches!(
        fetch(missing, Limits::DEFAULT, "https://x.example/"),
        Err(Failure::Start(_))
    ));
    // it fails, as on a 404 or a refused certificate, whatever it wrote
    let fake = program("fails", "echo 'half a li'\nexit 4");
    assert!(matches!(
        fetch(fake, Limits::DEFAULT, "https://x.example/"),
        Err(Failure::Network(Some(4)))
    ));
    // a web page in place of the list
    let fake = program("portal", "echo '<html><body>Sign in</body></html>'");
    assert!(matches!(
        fetch(fake, Limits::DEFAULT, "https://x.example/"),
        Err(Failure::Html)
    ));
    // one that never stops is stopped at the limit, not waited for
    let fake = program("endless", "while :; do echo '||endless.example^'; done");
    let small = Limits {
        bytes_in: 100_000,
        ..Limits::DEFAULT
    };
    assert!(matches!(
        fetch(fake, small, "https://x.example/"),
        Err(Failure::TooLarge)
    ));
}
