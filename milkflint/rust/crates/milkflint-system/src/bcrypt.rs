//! `bcrypt`: a bcrypt password hash, as AdGuard Home keeps its users'
//! passwords (replaces `package/milkflint/milkflint-bcrypt/src/bcrypt.c`, which
//! went through musl's `crypt()`).
//!
//! ```text
//! bcrypt              read a password (one line) on stdin, print its hash
//!                     (cost 10, AdGuard Home's own, random salt, $2b$)
//! bcrypt check HASH   read a password on stdin: exit 0 if it matches HASH
//! ```
//!
//! The password comes on stdin, never as an argument (which any user can
//! read in `/proc`). bcrypt uses at most 72 bytes of it; longer ones are
//! refused, as golang.org/x/crypto/bcrypt refuses them.

use std::ffi::OsString;
use std::io::{Read, Write};

use milkflint_core::SecretString;
use zeroize::Zeroizing;

/// AdGuard Home's cost.
pub const COST: u32 = 10;
/// The most bcrypt reads.
pub const MAX_PASSWORD: usize = 72;

/// The first line of `input` as the C version read it: its newline (and a
/// `\r` before it) taken off, 1 to 72 bytes, no embedded NULs.
pub fn read_password(input: &[u8]) -> Option<SecretString> {
    let line = input.split(|&b| b == b'\n').next().unwrap_or_default();
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.is_empty() || line.len() > MAX_PASSWORD || line.contains(&0) {
        return None;
    }
    let mut owned = Zeroizing::new(line.to_vec());
    let text = String::from_utf8(std::mem::take(&mut *owned)).ok()?;
    Some(SecretString::new(text))
}

/// Reads at most `MAX_PASSWORD + 3` bytes stopping immediately at `\n` or EOF
/// (matching C's `fgets`, so pipe callers that don't immediately close stdin
/// never hang).
fn read_line_bounded(stdin: &mut impl Read) -> std::io::Result<Zeroizing<Vec<u8>>> {
    let cap = MAX_PASSWORD.saturating_add(3);
    let mut buf = Zeroizing::new(Vec::with_capacity(cap));
    let mut byte = [0_u8; 1];
    while buf.len() < cap {
        match stdin.read(&mut byte) {
            Ok(0) => break,
            Ok(_) => {
                buf.push(byte[0]);
                if byte[0] == b'\n' {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    byte = [0];
    let _ = byte;
    Ok(buf)
}

/// A new hash of `password`: cost 10, a random salt, `$2b$`.
///
/// # Errors
/// Empty or over-72-byte password, no randomness, or a password bcrypt refuses.
pub fn hash(password: &SecretString) -> Result<String, String> {
    let bytes = password.expose().as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_PASSWORD {
        return Err(format!("password must be 1 to {MAX_PASSWORD} bytes"));
    }
    let mut salt = [0_u8; 16];
    getrandom::fill(&mut salt).map_err(|e| format!("no random salt: {e}"))?;
    let parts = bcrypt::hash_with_salt(bytes, COST, salt).map_err(|e| e.to_string())?;
    Ok(parts.format_for_version(bcrypt::Version::TwoB))
}

/// Whether `password` matches `hash` (`$2a$`, `$2b$` or `$2y$`).
pub fn check(password: &SecretString, hash: &str) -> bool {
    let bytes = password.expose().as_bytes();
    !bytes.is_empty() && bytes.len() <= MAX_PASSWORD && bcrypt::verify(bytes, hash).unwrap_or(false)
}

/// Runs `bcrypt` with `args`, reading `stdin`, writing as the C version did.
pub fn main(
    args: &[OsString],
    stdin: &mut impl Read,
    out: &mut impl Write,
    err: &mut impl Write,
) -> u8 {
    let input = read_line_bounded(stdin);
    let Some(password) = input.ok().and_then(|b| read_password(&b)) else {
        writeln!(
            err,
            "bcrypt: a password of 1 to {MAX_PASSWORD} bytes on one line"
        )
        .unwrap_or(());
        return 2;
    };
    match args {
        [cmd, want] if cmd == "check" => u8::from(!check(&password, &want.to_string_lossy())),
        [] => match hash(&password) {
            Ok(h) => {
                writeln!(out, "{h}").unwrap_or(());
                0
            }
            Err(e) => {
                writeln!(err, "bcrypt: {e}").unwrap_or(());
                1
            }
        },
        _ => {
            writeln!(err, "usage: bcrypt [check HASH] < password").unwrap_or(());
            2
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;

    fn run(args: &[&str], stdin: &[u8]) -> (u8, String, String) {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = main(&args, &mut &stdin[..], &mut out, &mut err);
        (
            code,
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        )
    }

    #[test]
    fn reads_one_line() {
        assert_eq!(
            read_password(b"pw\n").map(|p| p.expose().to_owned()),
            Some("pw".into())
        );
        assert_eq!(
            read_password(b"pw\r\nmore").map(|p| p.expose().to_owned()),
            Some("pw".into())
        );
        assert_eq!(
            read_password(b"pw").map(|p| p.expose().to_owned()),
            Some("pw".into())
        );
        assert!(read_password(b"\n").is_none());
        assert!(read_password(b"").is_none());
        assert!(read_password(&[b'a'; 73]).is_none());
        assert!(read_password(&[b'a'; 72]).is_some());
    }

    #[test]
    fn hashes_and_checks() {
        let (code, hash, _) = run(&[], b"correct horse\n");
        assert_eq!(code, 0);
        let hash = hash.trim().to_owned();
        assert!(hash.starts_with("$2b$10$"), "{hash}");
        assert_eq!(hash.len(), 60);
        assert_eq!(run(&["check", &hash], b"correct horse\n").0, 0);
        assert_eq!(run(&["check", &hash], b"wrong\n").0, 1);
        assert_eq!(run(&["check", "*0"], b"correct horse\n").0, 1);
    }

    #[test]
    fn checks_hashes_made_elsewhere() {
        // made by the C helper (musl's crypt) in the QEMU VM
        let musl = "$2b$10$2qCJzTYJbRNsthPOZvUMFO6ksw9akcJOBqsXn7EA8cbiRErN3rqqa";
        // the same hash as golang.org/x/crypto/bcrypt (AdGuard Home) writes it
        let go = musl.replacen("$2b$", "$2a$", 1);
        let pw = SecretString::new("fixture password".into());
        let other = SecretString::new("fixture passwore".into());
        assert!(check(&pw, musl));
        assert!(check(&pw, &go));
        assert!(!check(&other, musl));
        assert!(!check(&other, &go));
    }

    #[test]
    fn usage_errors() {
        assert_eq!(run(&[], b"").0, 2);
        assert_eq!(run(&["check"], b"pw\n").0, 2);
        assert_eq!(run(&["bogus", "a", "b"], b"pw\n").0, 2);
    }

    #[test]
    fn a_password_no_hash_is_made_of() {
        for bad in ["", &"a".repeat(73)] {
            let made = hash(&SecretString::new(bad.into()));
            assert_eq!(made, Err("password must be 1 to 72 bytes".into()));
            assert!(!check(&SecretString::new(bad.into()), "*0"));
        }
    }

    /// Gives its answers in turn, each a read's.
    struct Pipe(Vec<std::io::Result<&'static [u8]>>);

    impl Read for Pipe {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let bytes = self.0.remove(0)?;
            buf[..bytes.len()].copy_from_slice(bytes);
            Ok(bytes.len())
        }
    }

    #[test]
    fn a_read_thats_interrupted_goes_on_and_one_that_fails_is_no_password() {
        let main = |mut pipe: Pipe| main(&[], &mut pipe, &mut Vec::new(), &mut Vec::new());
        let error = |kind| Err(std::io::Error::from(kind));
        let signal = error(std::io::ErrorKind::Interrupted);
        assert_eq!(main(Pipe(vec![Ok(b"p"), signal, Ok(b"\n")])), 0);
        let broken = error(std::io::ErrorKind::BrokenPipe);
        assert_eq!(main(Pipe(vec![Ok(b"p"), broken])), 2);
    }
}
