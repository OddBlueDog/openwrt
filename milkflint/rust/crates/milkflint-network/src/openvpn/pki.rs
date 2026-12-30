//! The remote access server's certificates, made with the `openssl` tool
//! (openssl-util, 3.5) and OpenVPN's own key generator.
//!
//! EC P-256 keys everywhere (every OpenVPN client takes them), a CA of the
//! server's own (`CA:TRUE`, `keyCertSign, cRLSign`), the server's
//! certificate (`serverAuth`; `digitalSignature, keyAgreement`, which
//! `remote-cert-tls server` accepts) and one per device (`clientAuth`),
//! each valid 10 years with a random serial (`req -x509` picks one), and
//! tls-crypt-v2 keys: the server's, and one per device wrapped by it.
//!
//! Every program writes to its stdout and this process writes the files
//! (a temporary file renamed over the old, with its mode from the start),
//! so a key is never left half-written or readable by others. Under
//! `/etc/openvpn/<server>/`: the folder 0711 (OpenVPN drops to `nobody`
//! and must still reach `ccd/`), `ca.crt`, `server.crt` 0644, `ca.key`,
//! `server.key`, `tc2-server.key` 0600, `devices/` 0700 with
//! `<device>.{crt,key,tc2}` 0600, `ccd/` 0755 (`ovpn-sync` writes it).

use std::os::unix::fs::PermissionsExt as _;

use milkflint_sys::{Cmd, Root, Runner};
use zeroize::Zeroizing;

use super::names::{self, OPENSSL, OPENVPN};
use super::service::Env;

/// The `openssl req` settings: the extensions of each kind of
/// certificate. Written to [`CNF_PATH`] before each use.
pub const CNF: &str = "\
[ req ]
distinguished_name = dn
prompt = no
[ dn ]
[ ca ]
basicConstraints = critical, CA:TRUE
keyUsage = critical, keyCertSign, cRLSign
subjectKeyIdentifier = hash
[ server ]
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature, keyAgreement
extendedKeyUsage = serverAuth
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
[ client ]
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature, keyAgreement
extendedKeyUsage = clientAuth
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
";

/// Where [`CNF`] is written.
pub const CNF_PATH: &str = "/var/run/milkflint/openvpn-pki.cnf";

/// How long the certificates last (10 years).
const DAYS: &str = "3650";

/// Why the certificates couldn't be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failed {
    /// The server has no CA yet (`server_setup` first).
    NoServer,
    /// `openssl` or `openvpn` failed or gave nothing usable.
    Program,
    /// A file couldn't be written.
    Write,
}

impl Failed {
    /// The reply's code.
    pub const fn code(self) -> &'static str {
        match self {
            Self::NoServer => "no-server",
            Self::Program => "openssl",
            Self::Write => "write-failed",
        }
    }
}

/// A new EC P-256 private key (PKCS#8 PEM on stdout).
pub fn genkey() -> Cmd {
    Cmd::new(OPENSSL).args([
        "genpkey",
        "-algorithm",
        "EC",
        "-pkeyopt",
        "ec_paramgen_curve:P-256",
    ])
}

/// The CA's certificate, signed by its own key (`<dir>/ca.key`).
pub fn ca_cert(dir: &str, server: &str) -> Cmd {
    Cmd::new(OPENSSL).args([
        "req".to_owned(),
        "-new".to_owned(),
        "-x509".to_owned(),
        "-config".to_owned(),
        CNF_PATH.to_owned(),
        "-extensions".to_owned(),
        "ca".to_owned(),
        "-key".to_owned(),
        format!("{dir}/ca.key"),
        "-subj".to_owned(),
        format!("/CN=MilkFlint {server} CA"),
        "-days".to_owned(),
        DAYS.to_owned(),
        "-sha256".to_owned(),
    ])
}

/// A certificate for `key` with common name `cn`, of kind `ext`
/// (`server`, `client`), signed by the CA in `dir`.
pub fn signed_cert(dir: &str, key: &str, cn: &str, ext: &str) -> Cmd {
    Cmd::new(OPENSSL).args([
        "req".to_owned(),
        "-new".to_owned(),
        "-x509".to_owned(),
        "-config".to_owned(),
        CNF_PATH.to_owned(),
        "-extensions".to_owned(),
        ext.to_owned(),
        "-key".to_owned(),
        key.to_owned(),
        "-subj".to_owned(),
        format!("/CN={cn}"),
        "-days".to_owned(),
        DAYS.to_owned(),
        "-sha256".to_owned(),
        "-CA".to_owned(),
        format!("{dir}/ca.crt"),
        "-CAkey".to_owned(),
        format!("{dir}/ca.key"),
    ])
}

/// The server's tls-crypt-v2 key (on stdout).
pub fn tc2_server() -> Cmd {
    Cmd::new(OPENVPN).args(["--genkey", "tls-crypt-v2-server"])
}

/// A device's tls-crypt-v2 key, wrapped by the server's in `dir`.
pub fn tc2_client(dir: &str) -> Cmd {
    Cmd::new(OPENVPN).args([
        "--tls-crypt-v2".to_owned(),
        format!("{dir}/tc2-server.key"),
        "--genkey".to_owned(),
        "tls-crypt-v2-client".to_owned(),
    ])
}

/// The PEM block of `kind` in a program's output (`PRIVATE KEY`,
/// `CERTIFICATE`, `OpenVPN tls-crypt-v2 server key` …), with its
/// newline; `None` when there isn't exactly one whole block.
pub fn pem_block(out: &str, kind: &str) -> Option<Zeroizing<String>> {
    let begin = format!("-----BEGIN {kind}-----");
    let end = format!("-----END {kind}-----");
    let start = out.find(&begin)?;
    let stop = out.get(start..)?.find(&end)?.checked_add(start)?;
    let stop = stop.checked_add(end.len())?;
    if out.get(stop..)?.contains(&begin) {
        return None;
    }
    let mut block = Zeroizing::new(out.get(start..stop)?.to_owned());
    block.push('\n');
    Some(block)
}

/// A folder made if missing, and given `mode` either way.
///
/// # Errors
/// The folder couldn't be made, or its mode set.
pub fn ensure_dir(root: &Root, path: &str, mode: u32) -> std::io::Result<()> {
    let p = root.path(path);
    match std::fs::create_dir(&p) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode))
}

/// A program's stdout as a secret (keys pass here), `None` when it failed.
async fn secret_output<R: Runner>(env: &Env<R>, cmd: Cmd) -> Option<Zeroizing<String>> {
    let out = env.runner.run(cmd).await.ok()?;
    let ok = out.success();
    let text = Zeroizing::new(String::from_utf8(out.stdout).ok()?);
    ok.then_some(text)
}

/// Runs `cmd` and takes the PEM block `kind` from its output.
async fn made<R: Runner>(env: &Env<R>, cmd: Cmd, kind: &str) -> Result<Zeroizing<String>, Failed> {
    let out = secret_output(env, cmd).await.ok_or(Failed::Program)?;
    pem_block(&out, kind).ok_or(Failed::Program)
}

/// The PEM block `kind` that `cmd` makes, written to `path` with `mode`.
async fn make<R: Runner>(
    env: &Env<R>,
    cmd: Cmd,
    kind: &str,
    path: &str,
    mode: u32,
) -> Result<(), Failed> {
    let block = made(env, cmd, kind).await?;
    env.root
        .write_atomic(path, block.as_bytes(), mode)
        .map_err(|_| Failed::Write)
}

/// A new private key at `path`. The certificates made with the one before
/// (`of_old`) go just before it's written: wherever this ends, a power cut
/// included, the next run makes them again and doesn't take them for the new
/// key's.
async fn new_key<R: Runner>(env: &Env<R>, path: &str, of_old: &[&str]) -> Result<(), Failed> {
    let key = made(env, genkey(), "PRIVATE KEY").await?;
    for cert in of_old {
        env.root.remove(cert);
    }
    env.root
        .write_atomic(path, key.as_bytes(), 0o600)
        .map_err(|_| Failed::Write)
}

/// The folders, and `openssl`'s settings written.
fn prepare(env: &Env<impl Runner>, dir: &str) -> Result<(), Failed> {
    let w = |r: std::io::Result<()>| r.map_err(|_| Failed::Write);
    w(ensure_dir(&env.root, names::ETC, 0o755))?;
    w(ensure_dir(&env.root, dir, 0o711))?;
    w(ensure_dir(&env.root, &format!("{dir}/devices"), 0o700))?;
    w(ensure_dir(&env.root, &format!("{dir}/ccd"), 0o755))?;
    w(ensure_dir(&env.root, names::RUN_DIR, 0o755))?;
    w(env.root.write_atomic(CNF_PATH, CNF.as_bytes(), 0o600))
}

/// `server_setup`: the CA, the server's certificate and its tls-crypt-v2
/// key, each made only when missing (a CA made again makes the server's
/// certificate again too). Whether anything was made.
///
/// # Errors
/// A program failed, or a file couldn't be written.
pub async fn server_setup<R: Runner>(env: &Env<R>, server: &str) -> Result<bool, Failed> {
    let dir = names::server_dir(server);
    prepare(env, &dir)?;
    let has = |f: &str| env.root.exists(format!("{dir}/{f}"));
    let crt = format!("{dir}/server.crt");
    let new_ca = !(has("ca.key") && has("ca.crt"));
    if new_ca {
        let ca = format!("{dir}/ca.crt");
        new_key(env, &format!("{dir}/ca.key"), &[&ca, &crt]).await?;
        make(env, ca_cert(&dir, server), "CERTIFICATE", &ca, 0o644).await?;
    }
    let new_cert = new_ca || !(has("server.key") && has("server.crt"));
    if new_cert {
        let key = format!("{dir}/server.key");
        new_key(env, &key, &[&crt]).await?;
        let cn = names::server_cn(server);
        let cmd = signed_cert(&dir, &key, &cn, "server");
        make(env, cmd, "CERTIFICATE", &crt, 0o644).await?;
    }
    let new_tc2 = !has("tc2-server.key");
    if new_tc2 {
        let kind = "OpenVPN tls-crypt-v2 server key";
        make(
            env,
            tc2_server(),
            kind,
            &format!("{dir}/tc2-server.key"),
            0o600,
        )
        .await?;
    }
    Ok(new_cert || new_tc2)
}

/// A device's files: `devices/<device>.{key,crt,tc2}`.
pub fn device_files(server: &str, device: &str) -> [String; 3] {
    let d = format!("{}/devices/{device}", names::server_dir(server));
    [format!("{d}.key"), format!("{d}.crt"), format!("{d}.tc2")]
}

/// `device_new`: a key, a certificate signed by the server's CA (common
/// name `device`) and a tls-crypt-v2 key for a device; nothing when it
/// has them all already.
///
/// # Errors
/// No CA yet, a program failed, or a file couldn't be written.
pub async fn device_new<R: Runner>(env: &Env<R>, server: &str, device: &str) -> Result<(), Failed> {
    let dir = names::server_dir(server);
    let has = |f: &str| env.root.exists(f);
    if !["ca.crt", "ca.key", "tc2-server.key"]
        .iter()
        .all(|f| has(&format!("{dir}/{f}")))
    {
        return Err(Failed::NoServer);
    }
    let [key, crt, tc2] = device_files(server, device);
    if has(&key) && has(&crt) && has(&tc2) {
        return Ok(());
    }
    prepare(env, &dir)?;
    new_key(env, &key, &[&crt]).await?;
    make(
        env,
        signed_cert(&dir, &key, device, "client"),
        "CERTIFICATE",
        &crt,
        0o600,
    )
    .await?;
    let kind = "OpenVPN tls-crypt-v2 client key";
    make(env, tc2_client(&dir), kind, &tc2, 0o600).await
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use milkflint_sys::{FakeClock, Host, Output};

    use super::*;
    use crate::tests::Answers;

    fn pem(kind: &str, text: &str) -> String {
        format!("-----BEGIN {kind}-----\n{text}\n-----END {kind}-----\n")
    }

    /// The router's openssl and openvpn: a key is a number of its own, and a
    /// certificate says whose it is and who signed it. As the real one, it
    /// signs with a CA only when that is its key. The `broken`-th program
    /// run fails.
    fn programs(root: &Root, broken: &Arc<AtomicU32>) -> Answers {
        let (root, broken, made) = (root.clone(), Arc::clone(broken), AtomicU32::new(0));
        let inside = move |path: &str| {
            let text = root.read_or_empty(path);
            text.lines().nth(1).unwrap_or_default().to_owned()
        };
        Answers::new(move |cmd| {
            if broken.fetch_sub(1, Ordering::Relaxed) == 1 {
                return Some(Output::failed(1, ""));
            }
            let line = cmd.display();
            let after = |option: &str| {
                let mut words = line.split(' ').skip_while(|w| *w != option);
                words.nth(1).map(&inside)
            };
            Some(if line.contains("genpkey") {
                let n = made.fetch_add(1, Ordering::Relaxed);
                Output::ok(pem("PRIVATE KEY", &format!("key{n}")))
            } else if let (Some(ca), Some(ca_key)) = (after("-CA"), after("-CAkey")) {
                if ca != format!("{ca_key} by {ca_key}") {
                    return Some(Output::failed(
                        1,
                        "Issuer CA certificate and key do not match",
                    ));
                }
                let key = after("-key").unwrap();
                Output::ok(pem("CERTIFICATE", &format!("{key} by {ca_key}")))
            } else if let Some(key) = after("-key") {
                Output::ok(pem("CERTIFICATE", &format!("{key} by {key}")))
            } else if line.ends_with("server") {
                Output::ok(pem("OpenVPN tls-crypt-v2 server key", "t"))
            } else {
                Output::ok(pem("OpenVPN tls-crypt-v2 client key", "t"))
            })
        })
    }

    /// Whichever file was lost, and wherever the run that makes it again
    /// stops, the next one leaves certificates that belong together.
    #[tokio::test]
    async fn a_run_cut_short_is_finished_by_the_next() {
        const SERVER: &str = "/etc/openvpn/ovpn_in";
        for lost in ["ca.key", "ca.crt", "server.key", "devices/phone.key"] {
            for step in 1..=4 {
                let dir = tempfile::tempdir().unwrap();
                let root = Root::at(dir.path());
                root.mkdir_all("/etc");
                root.mkdir_all("/var/run");
                let broken = Arc::new(AtomicU32::new(0));
                let runner = programs(&root, &broken);
                let env = Env(Host::new(root.clone(), runner, FakeClock::new(0)));
                let make_all = async || {
                    let _made = server_setup(&env, "ovpn_in").await?;
                    device_new(&env, "ovpn_in", "phone").await
                };
                make_all().await.unwrap();
                root.remove(format!("{SERVER}/{lost}"));
                broken.store(step, Ordering::Relaxed);
                let _cut_short = make_all().await;
                broken.store(0, Ordering::Relaxed);
                assert_eq!(make_all().await, Ok(()), "{lost}, step {step}");
                let of = |file: &str| {
                    let text = root.read_or_empty(format!("{SERVER}/{file}"));
                    text.lines().nth(1).unwrap().to_owned()
                };
                for (cert, key, ca) in [
                    ("ca.crt", "ca.key", of("ca.key")),
                    ("server.crt", "server.key", of("ca.key")),
                    // a device that has its files keeps them
                    ("devices/phone.crt", "devices/phone.key", String::new()),
                ] {
                    let wanted = format!("{} by {ca}", of(key));
                    let made = of(cert);
                    assert!(
                        made.starts_with(&wanted),
                        "{lost}, step {step}: {cert} is {made}"
                    );
                }
            }
        }
    }

    #[test]
    fn command_lines() {
        assert_eq!(
            genkey().display(),
            "/usr/bin/openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256"
        );
        assert_eq!(
            ca_cert("/etc/openvpn/ovpn_in", "ovpn_in").display(),
            "/usr/bin/openssl req -new -x509 -config /var/run/milkflint/openvpn-pki.cnf -extensions ca \
             -key /etc/openvpn/ovpn_in/ca.key -subj /CN=MilkFlint ovpn_in CA -days 3650 -sha256"
        );
        assert_eq!(
            signed_cert("/etc/openvpn/ovpn_in", "/k", "ovpn_in_ab", "client")
                .arg_list()
                .len(),
            18
        );
        assert_eq!(
            signed_cert("/etc/openvpn/ovpn_in", "/k", "ovpn_in_ab", "client").display(),
            "/usr/bin/openssl req -new -x509 -config /var/run/milkflint/openvpn-pki.cnf -extensions client \
             -key /k -subj /CN=ovpn_in_ab -days 3650 -sha256 -CA /etc/openvpn/ovpn_in/ca.crt \
             -CAkey /etc/openvpn/ovpn_in/ca.key"
        );
        assert_eq!(
            tc2_server().display(),
            "/usr/sbin/openvpn --genkey tls-crypt-v2-server"
        );
        assert_eq!(
            tc2_client("/etc/openvpn/ovpn_in").display(),
            "/usr/sbin/openvpn --tls-crypt-v2 /etc/openvpn/ovpn_in/tc2-server.key --genkey tls-crypt-v2-client"
        );
    }

    #[test]
    fn one_whole_pem_block() {
        let k = "-----BEGIN PRIVATE KEY-----\nAAA\n-----END PRIVATE KEY-----";
        assert_eq!(
            pem_block(&format!("noise\n{k}\ntrailer\n"), "PRIVATE KEY")
                .as_deref()
                .map(String::as_str),
            Some(format!("{k}\n").as_str())
        );
        assert!(pem_block("-----BEGIN PRIVATE KEY-----\nAAA\n", "PRIVATE KEY").is_none());
        assert!(pem_block(&format!("{k}\n{k}\n"), "PRIVATE KEY").is_none());
        assert!(pem_block(k, "CERTIFICATE").is_none());
        assert!(pem_block("", "CERTIFICATE").is_none());
    }
}
