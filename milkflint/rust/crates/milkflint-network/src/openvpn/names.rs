//! The names the feature takes from a caller or the settings, and the
//! paths they lead to.
//!
//! A name is checked before it becomes part of any
//! path or argument: only `[a-z0-9_]`, so none can climb out of its
//! folder or be read as an option.

/// OpenVPN.
pub const OPENVPN: &str = "/usr/sbin/openvpn";
/// The `openssl` tool (openssl-util).
pub const OPENSSL: &str = "/usr/bin/openssl";
/// The system log.
pub const LOGREAD: &str = "/sbin/logread";
/// The system log's writer.
pub const LOGGER: &str = "/usr/bin/logger";
/// The VPN's service (its forwarder reads a tunnel's pushed DNS servers).
pub const VPN_INIT: &str = "/etc/init.d/milkflint-vpn";
/// `ovpn-sync`, as installed.
pub const SYNC_TOOL: &str = "/usr/libexec/milkflint/ovpn-sync";
/// OpenVPN's folder (kept over a sysupgrade: the package's keep list).
pub const ETC: &str = "/etc/openvpn";
/// Where imported provider files are kept.
pub const STORE: &str = "/etc/openvpn/milkflint";
/// MilkFlint's state folder.
pub const RUN_DIR: &str = "/var/run/milkflint";
/// The kernel's OpenVPN offload module, when it's loaded.
pub const DCO_MODULE: &str = "/sys/module/ovpn";

/// `ovpn_in`, `ovpn_in2` … `ovpn_in99`: a remote access server.
pub fn is_server(name: &str) -> bool {
    name.strip_prefix("ovpn_in").is_some_and(|rest| {
        rest.len() <= 2 && rest.bytes().all(|b| b.is_ascii_digit()) && !rest.starts_with('0')
    })
}

/// A device of a server (its section's name, and its certificate's
/// common name): a lower-case letter, then up to 47 of `[a-z0-9_]`.
pub fn is_device(name: &str) -> bool {
    let mut b = name.bytes();
    b.next().is_some_and(|c| c.is_ascii_lowercase())
        && name.len() <= 48
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

/// `ovpn_out`, `ovpn_out2` … `ovpn_out16`: an OpenVPN client tunnel.
pub fn is_tunnel(name: &str) -> bool {
    match name.strip_prefix("ovpn_out") {
        Some("") => true,
        Some(n) => {
            n.bytes().all(|b| b.is_ascii_digit())
                && !n.starts_with('0')
                && matches!(n.parse::<u8>(), Ok(2..=16))
        }
        None => false,
    }
}

/// A server's folder: `/etc/openvpn/<server>`.
pub fn server_dir(server: &str) -> String {
    format!("{ETC}/{server}")
}

/// The server's common name, which device files check
/// (`verify-x509-name <cn> name`).
pub fn server_cn(server: &str) -> String {
    format!("milkflint-{server}")
}

/// A client tunnel's state, written by `ovpn-event`.
pub fn client_state(tunnel: &str) -> String {
    format!("{RUN_DIR}/ovpn-{tunnel}.json")
}

/// The status file OpenWrt's init gives an instance.
pub fn default_status_file(instance: &str) -> String {
    format!("/var/run/openvpn.{instance}.status")
}

/// The credentials files OpenWrt's init writes for an instance:
/// `--auth-user-pass` and `--askpass`.
pub fn credential_files(instance: &str) -> (String, String) {
    (
        format!("/var/run/openvpn.{instance}.userpass"),
        format!("/var/run/openvpn.{instance}.pass"),
    )
}

/// Whether `path` is one of the stored provider files
/// (`/etc/openvpn/milkflint/<tunnel>-<12 hex>.conf`).
pub fn is_stored_file(file: &str) -> bool {
    let Some(stem) = file.strip_suffix(".conf") else {
        return false;
    };
    let Some((tunnel, hash)) = stem.rsplit_once('-') else {
        return false;
    };
    is_tunnel(tunnel)
        && hash.len() == 12
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers() {
        for ok in ["ovpn_in", "ovpn_in2", "ovpn_in99"] {
            assert!(is_server(ok), "{ok}");
        }
        for bad in [
            "",
            "ovpn_in_x",
            "ovpn_in0",
            "ovpn_in100",
            "ovpn_in/..",
            "ovpn_ina",
            "wg_in",
            "OVPN_IN",
        ] {
            assert!(!is_server(bad), "{bad}");
        }
    }

    #[test]
    fn devices() {
        for ok in ["ovpn_in_ab12cd34", "ovpn_in_device1", "a", &"a".repeat(48)] {
            assert!(is_device(ok), "{ok}");
        }
        for bad in [
            "",
            "1abc",
            "_x",
            "a-b",
            "a.b",
            "../x",
            "a/b",
            "A",
            "x\0",
            &"a".repeat(49),
            "ovpn_in_é",
        ] {
            assert!(!is_device(bad), "{bad:?}");
        }
    }

    #[test]
    fn tunnels() {
        for ok in [
            "ovpn_out",
            "ovpn_out2",
            "ovpn_out9",
            "ovpn_out10",
            "ovpn_out16",
        ] {
            assert!(is_tunnel(ok), "{ok}");
        }
        for bad in [
            "ovpn_out1",
            "ovpn_out0",
            "ovpn_out17",
            "ovpn_out02",
            "ovpn_out+2",
            "ovpn_out_2",
            "wg_out",
            "ovpn_out/../x",
            "",
        ] {
            assert!(!is_tunnel(bad), "{bad}");
        }
    }

    #[test]
    fn stored_files() {
        assert!(is_stored_file("ovpn_out-0123456789ab.conf"));
        assert!(is_stored_file("ovpn_out12-0123456789ab.conf"));
        assert!(!is_stored_file("ovpn_out-0123456789AB.conf"));
        assert!(!is_stored_file("ovpn_out-0123456789a.conf"));
        assert!(!is_stored_file("ovpn_out-0123456789ab.ovpn"));
        assert!(!is_stored_file("x-0123456789ab.conf"));
        assert!(!is_stored_file(".ovpn_out-0123456789ab.conf.1.0.tmp"));
    }
}
