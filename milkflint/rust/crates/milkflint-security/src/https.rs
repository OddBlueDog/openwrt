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
use std::time::{Duration, UNIX_EPOCH};

use milkflint_core::b64;
use milkflint_core::uc::truthy;
use milkflint_sys::uci::UciValue;
use milkflint_sys::{Cmd, Host, Runner};
use milkflint_ubus::{Bus, Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::sync::Mutex;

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

/// What the running uhttpd serves.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Serving {
    pub running: bool,
    pub https: Vec<String>,
    pub redirect: bool,
}

/// From every instance's command line (one per uhttpd section).
pub fn serving(services: Option<&Value>) -> Serving {
    let mut now = Serving::default();
    let instances = services
        .and_then(|s| s.get("uhttpd"))
        .and_then(|u| u.get("instances"))
        .and_then(Value::as_object);
    for inst in instances.into_iter().flat_map(|i| i.values()) {
        if !inst.get("running").is_some_and(truthy) {
            continue;
        }
        now.running = true;
        let cmd = inst
            .get("command")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let mut i = 0;
        while let Some(arg) = cmd.get(i) {
            match (arg.as_str(), cmd.get(i.saturating_add(1))) {
                (Some("-s"), Some(Value::String(addr))) => {
                    now.https.push(addr.clone());
                    i = i.saturating_add(1);
                }
                (Some("-q"), _) => now.redirect = true,
                _ => {}
            }
            i = i.saturating_add(1);
        }
    }
    now
}

#[derive(Debug)]
struct Https<R> {
    host: Host<R>,
    later: Duration,
    /// Locked from a renewal's start until uhttpd has been restarted.
    renewing: Arc<Mutex<()>>,
}

impl<R: Runner + 'static> Https<R> {
    fn files(&self) -> (Option<String>, Option<String>) {
        let uhttpd = self.host.uci("uhttpd");
        let get = |o: &str| uhttpd.as_ref().and_then(|p| p.get("main", o));
        (path_of(get("cert"), OWN_CERT), path_of(get("key"), OWN_KEY))
    }

    fn own(files: &(Option<String>, Option<String>)) -> bool {
        files.0.as_deref() == Some(OWN_CERT) && files.1.as_deref() == Some(OWN_KEY)
    }

    fn generator(&self) -> bool {
        let root = &self.host.root;
        root.is_executable("/usr/sbin/px5g") || root.is_executable("/usr/bin/openssl")
    }

    fn cert(&self, path: &str) -> Option<Value> {
        let root = &self.host.root;
        let bytes = der(&root.read_bytes(path).ok().flatten()?)?;
        let modified = std::fs::metadata(root.path(path)).and_then(|m| m.modified());
        let modified = modified
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok());
        Some(json!({
            "der": b64::encode(&bytes),
            "sha256": fingerprint(&bytes),
            "modified": modified.map(|d| d.as_secs()),
        }))
    }

    async fn status(&self, bus: &Bus) -> Value {
        let files = self.files();
        let services: Option<Value> = bus
            .call("service", "list", &json!({ "name": "uhttpd" }))
            .await
            .ok();
        let now = serving(services.as_ref());
        json!({
            "tls": self.host.root.exists("/lib/libustream-ssl.so"),
            "generator": self.generator(),
            "own": Self::own(&files),
            "cert": files.0.as_deref().and_then(|path| self.cert(path)),
            "running": now.running,
            "https": now.https,
            "redirect": now.redirect,
        })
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
        if let Ok(renewing) = Arc::clone(&self.renewing).try_lock_owned() {
            let (host, later) = (self.host.clone(), self.later);
            drop(tokio::spawn(async move {
                tokio::time::sleep(later).await;
                for f in [OWN_CERT, OWN_KEY] {
                    // gone already is fine
                    host.root.remove(f);
                }
                let restart = Cmd::new("/etc/init.d/uhttpd").arg("restart");
                if let Err(e) = host.runner.start(restart) {
                    tracing::error!("couldn't restart uhttpd: {e}");
                }
                drop(renewing);
            }));
        }
        json!({ "renewing": true })
    }
}

/// `milkflint.https`.
pub fn objects_with<R: Runner + 'static>(host: Host<R>, later: Duration) -> Vec<Object> {
    let h = Arc::new(Https {
        host,
        later,
        renewing: Arc::default(),
    });
    vec![
        Object::new("milkflint.https")
            .method_on(&h, "status", NO_ARGS, |h, call: Call, (): ()| async move {
                Ok::<_, HandlerError>(h.status(call.bus()).await)
            })
            .method_on(&h, "renew", NO_ARGS, |h, _: Call, (): ()| async move {
                Ok::<_, HandlerError>(h.renew())
            }),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Host::system(), Duration::from_secs(1))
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
    use milkflint_sys::{FakeClock, FakeRunner, Root};
    use milkflint_ubus::ArgType;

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
            serving(Some(&svc)),
            Serving {
                running: true,
                https: vec!["0.0.0.0:443".to_owned(), "[::]:443".to_owned()],
                redirect: true
            }
        );
        assert_eq!(serving(None), Serving::default());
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
            host: Host::new(root, runner, FakeClock::new(0)),
            later: Duration::ZERO,
            renewing: Arc::default(),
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

    /// Asked for twice, it is made once; and again once that is done, also
    /// after a restart that failed.
    #[tokio::test]
    async fn one_renewal_at_a_time() {
        use std::os::unix::fs::PermissionsExt as _;
        let (_dir, root) = root_with(&[("/usr/bin/openssl", b"")]);
        let run = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(root.path("/usr/bin/openssl"), run).unwrap();
        let runner = FakeRunner::new()
            .fail_start(std::io::ErrorKind::NotFound)
            .fail_start(std::io::ErrorKind::NotFound);
        let hs = h(root, runner.clone());
        for (times, restarts) in [(3, 1), (1, 2)] {
            for _ in 0..times {
                assert_eq!(hs.renew(), json!({ "renewing": true }));
            }
            drop(hs.renewing.lock().await);
            assert_eq!(runner.seen().len(), restarts);
        }
    }

    #[tokio::test]
    async fn what_the_page_is_told() {
        let der = [0x30, 0x01, 0x02];
        let (_dir, root) = root_with(&[(OWN_CERT, &der), ("/lib/libustream-ssl.so", b"")]);
        let at = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let file = std::fs::File::options();
        let file = file.clone().write(true).open(root.path(OWN_CERT)).unwrap();
        file.set_modified(at).unwrap();
        let procd = Object::new("service").method(
            "list",
            &[("name", ArgType::String)],
            |_: Call, _: Value| async move {
                Ok::<Value, HandlerError>(json!({ "uhttpd": { "instances": { "instance1": {
                "running": true, "command": ["/usr/sbin/uhttpd", "-s", "[::]:443", "-q"] } } } }))
            },
        );
        let host = Host::new(root.clone(), FakeRunner::new(), FakeClock::new(0));
        let mut objects = objects_with(host, Duration::ZERO);
        objects.push(procd);
        let (_fake, _server, client) = crate::tests::served(objects).await;
        let call = async |method: &str| -> Value {
            let reply = client.call("milkflint.https", method, &json!({})).await;
            reply.unwrap()
        };
        let cert = json!({ "der": "MAEC", "sha256": fingerprint(&der), "modified": 1_700_000_000 });
        let mut told = json!({
            "tls": true, "generator": false, "own": true, "cert": cert,
            "running": true, "https": ["[::]:443"], "redirect": true,
        });
        assert_eq!(call("status").await, told);
        let error = json!({ "error": "nothing to make a certificate with" });
        assert_eq!(call("renew").await, error);
        // several files: none is the router's, as uhttpd wouldn't start
        root.mkdir_all("/etc/config");
        let several = "config uhttpd 'main'\n\tlist cert '/etc/uhttpd.crt'\n";
        std::fs::write(root.path("/etc/config/uhttpd"), several).unwrap();
        told["own"] = json!(false);
        told["cert"] = Value::Null;
        assert_eq!(call("status").await, told);
    }
}
