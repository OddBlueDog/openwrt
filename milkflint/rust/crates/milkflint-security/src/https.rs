//! Feature "https": `milkflint.https`, whether this page and LuCI answer
//! over HTTPS, and the router's own certificate. Replaces
//! `features/https/rpcd.uc`.
//!
//! uhttpd's init script makes a self-signed certificate with px5g
//! (luci-ssl) the first time it starts with `listen_https` set, and serves
//! HTTPS only once it has one; what it actually runs with is in procd's
//! instance (`-s`: an HTTPS address, `-q`: redirect). The settings
//! themselves are uci's. The fingerprint is worked out here (the plugin
//! wrote the DER to `/tmp` for `sha256sum`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use milkflint_core::b64;
use milkflint_core::uc::truthy;
use milkflint_sys::uci::{Uci, UciValue};
use milkflint_sys::{Cmd, Root, Runner, SystemRunner};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

/// Where uhttpd's init script puts the certificate it makes.
pub const OWN_CERT: &str = "/etc/uhttpd.crt";
/// And its key.
pub const OWN_KEY: &str = "/etc/uhttpd.key";
const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
const END: &str = "-----END CERTIFICATE-----";

/// A path uci gives: the option's text, the default when unset; `None` when
/// it's a list (ucode then had an array, which no file call takes).
fn path_of(v: Option<&UciValue>, default: &str) -> Option<String> {
    match v {
        None => Some(default.to_owned()),
        Some(UciValue::Single(s)) => Some(s.clone()),
        Some(UciValue::List(_)) => None,
    }
}

/// The certificate's DER bytes: px5g writes DER; one put there by hand (or
/// by acme) may be PEM, whose first certificate is the server's.
pub fn der(data: &[u8]) -> Option<Vec<u8>> {
    if data.is_empty() {
        return None;
    }
    // the plugin's regex read the text as C does: up to a NUL
    let text = data.split(|c| *c == 0).next().unwrap_or_default();
    let text = String::from_utf8_lossy(text);
    if let Some(body) = pem_body(&text) {
        let compact: String = body
            .chars()
            .filter(|c| !matches!(c, '\r' | '\n' | '\t' | ' '))
            .collect();
        return b64::decode(&compact);
    }
    (data.first() == Some(&0x30)).then(|| data.to_vec())
}

/// `/-----BEGIN CERTIFICATE-----([A-Za-z0-9+\/=\r\n\t ]+)-----END CERTIFICATE-----/`:
/// the first BEGIN whose body runs straight to an END.
fn pem_body(text: &str) -> Option<&str> {
    let in_class = |c: char| {
        c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '\r' | '\n' | '\t' | ' ')
    };
    let mut from = 0;
    while let Some(at) = text.get(from..).and_then(|t| t.find(BEGIN)) {
        let start = from.saturating_add(at).saturating_add(BEGIN.len());
        let rest = text.get(start..).unwrap_or_default();
        let len = rest.find(|c: char| !in_class(c)).unwrap_or(rest.len());
        if len > 0 && rest.get(len..).is_some_and(|r| r.starts_with(END)) {
            return rest.get(..len);
        }
        from = from.saturating_add(at).saturating_add(1);
    }
    None
}

/// SHA-256 of the DER bytes: the fingerprint a browser shows for it.
pub fn fingerprint(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            // writing to a String can't fail
            write!(s, "{b:02x}").unwrap_or(());
            s
        })
}

/// What the running uhttpd serves, from every instance's command line (one
/// per uhttpd section): `{ running, https, redirect }`.
pub fn running(services: Option<&Value>) -> Value {
    let mut running = false;
    let mut https = Vec::new();
    let mut redirect = false;
    let instances = services
        .and_then(|s| s.get("uhttpd"))
        .and_then(|u| u.get("instances"))
        .and_then(Value::as_object);
    for inst in instances.into_iter().flat_map(|i| i.values()) {
        if !inst.get("running").is_some_and(truthy) {
            continue;
        }
        running = true;
        let cmd = inst
            .get("command")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let mut i = 0;
        while let Some(arg) = cmd.get(i) {
            match (arg.as_str(), cmd.get(i.saturating_add(1))) {
                (Some("-s"), Some(Value::String(addr))) => {
                    https.push(Value::String(addr.clone()));
                    i = i.saturating_add(1);
                }
                (Some("-q"), _) => redirect = true,
                _ => {}
            }
            i = i.saturating_add(1);
        }
    }
    json!({ "running": running, "https": https, "redirect": redirect })
}

#[derive(Debug)]
struct Https<R> {
    root: Root,
    runner: Arc<R>,
    later: Duration,
    renewing: Arc<AtomicBool>,
}

struct RenewGuard(Arc<AtomicBool>);

impl Drop for RenewGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl<R: Runner + 'static> Https<R> {
    fn files(&self) -> (Option<String>, Option<String>) {
        let uhttpd = Uci::new(self.root.clone()).load("uhttpd").ok().flatten();
        let get = |o: &str| uhttpd.as_ref().and_then(|p| p.get("main", o));
        (path_of(get("cert"), OWN_CERT), path_of(get("key"), OWN_KEY))
    }

    fn own(files: &(Option<String>, Option<String>)) -> bool {
        files.0.as_deref() == Some(OWN_CERT) && files.1.as_deref() == Some(OWN_KEY)
    }

    fn generator(&self) -> bool {
        self.root.is_executable("/usr/sbin/px5g") || self.root.is_executable("/usr/bin/openssl")
    }

    async fn status(&self, call: &Call) -> Value {
        let files = self.files();
        let cert = files.0.as_deref().and_then(|path| {
            let bytes = der(&self.root.read_bytes(path).ok().flatten()?)?;
            let modified = std::fs::metadata(self.root.path(path))
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            Some(json!({ "der": b64::encode(&bytes), "sha256": fingerprint(&bytes), "modified": modified }))
        });
        let services: Option<Value> = call
            .bus()
            .call("service", "list", &json!({ "name": "uhttpd" }))
            .await
            .ok();
        let mut out = json!({
            "tls": self.root.exists("/lib/libustream-ssl.so"),
            "generator": self.generator(),
            "own": Self::own(&files),
            "cert": cert,
        });
        if let (Some(o), Value::Object(r)) = (out.as_object_mut(), running(services.as_ref())) {
            o.extend(r);
        }
        out
    }

    /// A new self-signed certificate: the old one goes and uhttpd's init
    /// script makes another as it starts. Only uhttpd's own, and only with
    /// px5g there to make the next; a second later, so this answer gets out
    /// before uhttpd restarts.
    fn renew(&self) -> Value {
        if !Self::own(&self.files()) {
            return json!({ "error": "not the router\u{2019}s own certificate" });
        }
        if !self.generator() {
            return json!({ "error": "nothing to make a certificate with" });
        }
        if self
            .renewing
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return json!({ "renewing": true });
        }
        let guard = RenewGuard(Arc::clone(&self.renewing));
        let (root, runner, later) = (self.root.clone(), Arc::clone(&self.runner), self.later);
        drop(tokio::spawn(async move {
            let _guard = guard;
            tokio::time::sleep(later).await;
            for f in [OWN_CERT, OWN_KEY] {
                // gone already is fine
                std::fs::remove_file(root.path(f)).unwrap_or(());
            }
            if let Err(e) = runner.start(Cmd::new("/etc/init.d/uhttpd").arg("restart")) {
                tracing::error!("couldn't restart uhttpd: {e}");
            }
        }));
        json!({ "renewing": true })
    }
}

/// `milkflint.https`.
pub fn objects_with<R: Runner + 'static>(root: Root, runner: R, later: Duration) -> Vec<Object> {
    let h = Arc::new(Https {
        root,
        runner: Arc::new(runner),
        later,
        renewing: Arc::new(AtomicBool::new(false)),
    });
    let r = Arc::clone(&h);
    vec![
        Object::new("milkflint.https")
            .method("status", NO_ARGS, move |call: Call, (): ()| {
                let s = Arc::clone(&h);
                async move { Ok::<_, HandlerError>(s.status(&call).await) }
            })
            .method("renew", NO_ARGS, move |_: Call, (): ()| {
                std::future::ready(Ok::<_, HandlerError>(r.renew()))
            }),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Root::system(), SystemRunner, Duration::from_secs(1))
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
    use milkflint_sys::FakeRunner;

    #[test]
    fn der_from_pem_or_der() {
        let raw = [0x30, 0x82, 0x01, 0x00, 0x00, 0x7f];
        assert_eq!(der(&raw).as_deref(), Some(&raw[..]), "DER as it is");
        let pem = format!("junk\n{BEGIN}\nMIIB\nAA==\n{END}\n{BEGIN}\nZZZZ\n{END}\n");
        assert_eq!(
            der(pem.as_bytes()),
            b64::decode("MIIBAA=="),
            "the first certificate"
        );
        let broken = format!("{BEGIN}\nMI!B\n{END}\n{BEGIN}\nYWJj\n{END}");
        assert_eq!(
            der(broken.as_bytes()).as_deref(),
            Some(&b"abc"[..]),
            "the first one that matches"
        );
        assert_eq!(
            der(format!("{BEGIN}\nYQ=\n{END}").as_bytes()),
            None,
            "bad base64"
        );
        assert_eq!(der(b""), None);
        assert_eq!(der(b"hello"), None);
        assert_eq!(
            der(format!("\0{BEGIN}YWJj{END}").as_bytes()),
            None,
            "a NUL ends the text"
        );
    }

    #[test]
    fn fingerprints() {
        assert_eq!(
            fingerprint(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn what_uhttpd_runs() {
        let svc = json!({ "uhttpd": { "instances": {
            "instance1": { "running": true, "command": ["/usr/sbin/uhttpd", "-f", "-p", "0.0.0.0:80", "-s", "0.0.0.0:443", "-s", "[::]:443", "-q"] },
            "instance2": { "running": false, "command": ["-s", "1.2.3.4:443"] },
            "odd": { "running": true, "command": ["-s", 5, "-s"] }
        } } });
        assert_eq!(
            running(Some(&svc)),
            json!({ "running": true, "https": ["0.0.0.0:443", "[::]:443"], "redirect": true })
        );
        assert_eq!(
            running(None),
            json!({ "running": false, "https": [], "redirect": false })
        );
    }

    fn root_with(files: &[(&str, &[u8])]) -> (tempfile::TempDir, Root) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for (path, bytes) in files {
            let p = root.path(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, bytes).unwrap();
        }
        (dir, root)
    }

    fn h(root: Root, runner: FakeRunner) -> Https<FakeRunner> {
        Https {
            root,
            runner: Arc::new(runner),
            later: Duration::ZERO,
            renewing: Arc::new(AtomicBool::new(false)),
        }
    }

    #[tokio::test]
    async fn renewing() {
        use std::os::unix::fs::PermissionsExt as _;
        let (_dir, root) = root_with(&[(OWN_CERT, b"c"), (OWN_KEY, b"k"), ("/usr/sbin/px5g", b"")]);
        let runner = FakeRunner::new();
        let hs = h(root.clone(), runner.clone());
        assert_eq!(
            hs.renew(),
            json!({ "error": "nothing to make a certificate with" })
        );
        std::fs::set_permissions(
            root.path("/usr/sbin/px5g"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        assert_eq!(hs.renew(), json!({ "renewing": true }));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!root.exists(OWN_CERT) && !root.exists(OWN_KEY));
        let seen: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
        assert_eq!(seen, ["/etc/init.d/uhttpd restart"]);
        let (_d2, other) = root_with(&[
            (
                "/etc/config/uhttpd",
                b"config uhttpd 'main'\n\toption cert '/etc/acme/x.crt'\n",
            ),
            ("/usr/sbin/px5g", b""),
        ]);
        assert_eq!(
            h(other, FakeRunner::new()).renew(),
            json!({ "error": "not the router\u{2019}s own certificate" })
        );
    }
}
