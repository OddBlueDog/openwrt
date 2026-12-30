//! The catalogue of apps that can be blocked, as Device control's service
//! and the DNS filter's monitor both read it. An app's place in the file is
//! its bit, in the policies and in the statistics.

use std::collections::BTreeMap;

use milkflint_sys::Root;
use serde::{Deserialize, Serialize};

pub const CATALOG_PATH: &str = "/usr/share/milkflint/apps.json";
/// A bit each.
pub const APPS_MAX: usize = 64;
/// Who is kept from which apps: written by Device control's service, read by
/// the DNS filter's monitor.
pub const KEPT_PATH: &str = "/var/run/milkflint/device-control-apps.json";

/// One person's or network's apps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Kept {
    /// Blocked now.
    pub apps: u64,
    /// Let have for now, of the apps some network is kept from.
    pub allowed: u64,
    /// Blocked from `soon_at` (Unix time) on, when that is near.
    pub soon: u64,
    /// 0 with nothing coming.
    pub soon_at: i64,
}

impl Kept {
    /// Whether it says anything.
    pub const fn is_some(&self) -> bool {
        self.apps | self.allowed | self.soon != 0
    }
}

/// By the target's section name.
pub type KeptFile = BTreeMap<String, Kept>;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct App {
    pub id: String,
    pub name: String,
    pub category: String,
    /// Each covers the names under it; one may be several apps'.
    pub domains: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Catalog {
    pub apps: Vec<App>,
}

impl Catalog {
    /// The router's file; no apps if it can't be read.
    pub fn load(root: &Root) -> Self {
        root.read(CATALOG_PATH)
            .ok()
            .flatten()
            .map_or_else(Self::default, |text| Self::parse(&text))
    }

    pub fn parse(text: &str) -> Self {
        let mut catalog: Self = serde_json::from_str(text).unwrap_or_default();
        catalog.apps.truncate(APPS_MAX);
        catalog
    }

    /// The bit of app `id`; none for one there isn't.
    pub fn bit(&self, id: &str) -> u64 {
        self.numbered()
            .find(|(_, app)| app.id == id)
            .map_or(0, |(bit, _)| bit)
    }

    /// The bits of the apps `ids`.
    pub fn bits<'a>(&self, ids: impl IntoIterator<Item = &'a String>) -> u64 {
        ids.into_iter().fold(0, |bits, id| bits | self.bit(id))
    }

    /// The ids of the apps in `bits`.
    pub fn ids(&self, bits: u64) -> Vec<String> {
        self.numbered()
            .filter(|(bit, _)| bits & bit != 0)
            .map(|(_, app)| app.id.clone())
            .collect()
    }

    /// Every domain of the apps in `bits`, with the apps of `bits` it is.
    pub fn domains(&self, bits: u64) -> Vec<(&str, u64)> {
        self.numbered()
            .filter(|(bit, _)| bits & bit != 0)
            .flat_map(|(bit, app)| app.domains.iter().map(move |d| (d.as_str(), bit)))
            .collect()
    }

    fn numbered(&self) -> impl Iterator<Item = (u64, &App)> {
        self.apps
            .iter()
            .zip(0..u64::BITS)
            .map(|(app, at)| (1_u64.wrapping_shl(at), app))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use std::collections::HashSet;

    use super::*;

    const SHIPPED: &str = include_str!(
        "../../../../../package/milkflint/milkflint-ui/files/features/device-control/apps.json"
    );

    /// Domains that carry far more than one app: blocking one breaks the
    /// rest of the web with it.
    const SHARED: [&str; 34] = [
        "google.com",
        "googleapis.com",
        "gstatic.com",
        "googleusercontent.com",
        "apple.com",
        "icloud.com",
        "microsoft.com",
        "live.com",
        "windows.com",
        "office.com",
        "azureedge.net",
        "amazon.com",
        "amazonaws.com",
        "cloudfront.net",
        "cloudflare.com",
        "cloudflare.net",
        "akamai.net",
        "akamaized.net",
        "akamaiedge.net",
        "edgekey.net",
        "edgesuite.net",
        "fastly.net",
        "fastlylb.net",
        "fastly-edge.com",
        "akamaihd.net",
        "storage.googleapis.com",
        "s3.amazonaws.com",
        "warnermediacdn.com",
        "arkoselabs.com",
        "livekit.cloud",
        "live-video.net",
        "easyanticheat.net",
        "ggpht.com",
        "openwrt.org",
    ];

    #[test]
    fn the_shipped_catalogue_is_sound() {
        let catalog = Catalog::parse(SHIPPED);
        let all: Vec<App> = serde_json::from_str::<Catalog>(SHIPPED).unwrap().apps;
        assert!(catalog.apps.len() >= 25);
        assert_eq!(catalog.apps, all, "more apps than there are bits");
        let mut ids = HashSet::new();
        for app in &catalog.apps {
            assert!(ids.insert(&app.id), "{} twice", app.id);
            assert!(app.id.bytes().all(|b| b.is_ascii_lowercase()), "{}", app.id);
            assert!(
                !app.name.is_empty() && !app.domains.is_empty(),
                "{}",
                app.id
            );
            assert!(
                ["social", "messaging", "video", "music", "games", "other"]
                    .contains(&app.category.as_str()),
                "{}",
                app.id
            );
            let mut own = HashSet::new();
            for domain in &app.domains {
                assert!(own.insert(domain.as_str()), "{domain} twice in {}", app.id);
                let labels: Vec<&str> = domain.split('.').collect();
                // a name of two labels or more, and not a registry's part
                assert!(labels.len() >= 2, "{domain}");
                assert!(
                    !(labels.len() == 2
                        && ["co", "com", "net", "org"].contains(&labels[0])
                        && labels[1].len() == 2),
                    "{domain}"
                );
                assert!(
                    labels.iter().all(|label| !label.is_empty()
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')),
                    "{domain}"
                );
                assert!(!SHARED.contains(&domain.as_str()), "{domain}");
            }
            // nor one under another of its own, which covers it already
            for domain in &own {
                assert!(
                    !own.iter()
                        .any(|other| domain.ends_with(&format!(".{other}"))),
                    "{domain} is covered already"
                );
            }
        }
    }

    /// Addresses the first selection had missed: an app has several names
    /// for its servers, and works on with one that isn't blocked.
    #[test]
    fn an_apps_other_servers_are_in_the_shipped_catalogue() {
        let catalog = Catalog::parse(SHIPPED);
        for (id, name) in [
            ("tiktok", "api.tiktokw.us"),
            ("tiktok", "api.tiktokw.eu"),
            ("tiktok", "lf16.ttwstatic.com"),
            ("tiktok", "v16.tiktokrow-cdn.com"),
            ("roblox", "ecs.rbxinfra.net"),
            ("roblox", "metrics.rbxtrk.com"),
            ("discord", "1.discordsays.com"),
            ("reddit", "matrix.redditspace.com"),
            ("youtube", "youtubeembeddedplayer.googleapis.com"),
            ("hbomax", "default.discomax.com"),
            ("steam", "steamcdn-a.akamaihd.net"),
        ] {
            assert!(
                catalog
                    .domains(catalog.bit(id))
                    .iter()
                    .any(|(d, _)| name == *d || name.ends_with(&format!(".{d}"))),
                "{name} isn't {id}'s"
            );
        }
    }

    #[test]
    fn an_apps_place_is_its_bit() {
        let catalog = Catalog::parse(
            r#"{"apps":[{"id":"a","name":"A","category":"other","domains":["a.example","cdn.example"]},
                        {"id":"b","name":"B","category":"other","domains":["cdn.example"]}]}"#,
        );
        assert_eq!(
            (catalog.bit("a"), catalog.bit("b"), catalog.bit("c")),
            (1, 2, 0)
        );
        assert_eq!(catalog.bits(&["b".to_owned(), "c".to_owned()]), 2);
        assert_eq!(catalog.ids(3), ["a", "b"]);
        assert_eq!(catalog.domains(2), [("cdn.example", 2)]);
        assert_eq!(Catalog::parse("nonsense"), Catalog::default());
    }
}
