//! The installation owns the generation. Transfer and alert refreshes only
//! republish it. An idle worker need never update the file again.
use super::{STATUS, detect::Hit, watch};
use milkflint_sys::Root;
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub(super) enum Classifier<'a> {
    Installed(&'a str),
    Off,
    Uncertain,
}
impl Classifier<'_> {
    const fn name(self) -> &'static str {
        match self {
            Self::Installed(_) => "active",
            Self::Off => "off",
            Self::Uncertain => "uncertain",
        }
    }
    const fn generation(&self) -> Option<&str> {
        match self {
            Self::Installed(id) => Some(id),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Detection {
    Off,
    Active,
    Unavailable,
    Waiting,
}

/// Where a download gets its connection's mark back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Restored {
    /// In Smart Queue, before it's queued.
    Queue,
    /// On its way out to the local network, after any queue.
    Router,
    /// Nowhere: this kernel can't.
    Nowhere,
    /// Nowhere yet: it should have worked, and is tried again.
    Retrying,
}

impl Restored {
    /// After a table that couldn't be installed. `hooks`: whether the kernel
    /// has the hooks it needs, when that could be asked.
    pub(super) const fn failed(hooks: Option<bool>) -> Self {
        match hooks {
            Some(false) => Self::Nowhere,
            Some(true) | None => Self::Retrying,
        }
    }
}

/// What an installation's marks are used for, as the page explains it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Marks<'a> {
    pub(super) queue: &'a str,
    pub(super) restored: Restored,
    /// What large downloads are measured against, 0 when no speed is known.
    pub(super) line_kbit: u64,
    pub(super) warning: Option<&'a str>,
}

pub(super) fn stopped(root: &Root, classifier: Classifier<'_>, message: Option<&str>) {
    publish(classifier, Detection::Off, root, message, None, &[], None);
}

pub(super) fn publish(
    classifier: Classifier<'_>,
    detector: Detection,
    root: &Root,
    message: Option<&str>,
    marks: Option<Marks<'_>>,
    hits: &[Hit],
    watch: Option<&watch::Report>,
) {
    let mut devices = BTreeMap::new();
    for hit in hits {
        let d = devices
            .entry(hit.flow.src)
            .or_insert((0_usize, 0_usize, 0_usize, 0_usize, 0_u64));
        d.0 = d.0.saturating_add(1);
        d.1 = d.1.saturating_add(usize::from(hit.p2p));
        d.2 = d.2.saturating_add(usize::from(hit.download));
        d.3 = d.3.saturating_add(usize::from(hit.background));
        d.4 = d.4.saturating_add(hit.bytes);
    }
    let rows: Vec<_> = devices
        .iter()
        .take(128)
        .map(|(ip, (count, p2p, downloads, background, bytes))| {
            json!({
                "device":ip, "count":count, "p2p":p2p, "downloads":downloads,
                "background":background, "bytes":bytes
            })
        })
        .collect();
    let data = json!({
        "classifier_state": classifier.name(), "generation": classifier.generation(),
        "detector_state": detector, "message": message,
        "warning": marks.and_then(|m| m.warning),
        "queue": marks.map(|m| m.queue), "restored": marks.map(|m| m.restored),
        "line_kbit": marks.map(|m| m.line_kbit).filter(|k| *k > 0),
        "devices": rows, "total": hits.len(), "more": devices.len().saturating_sub(rows.len()),
        "watch": watch,
    });
    root.write_json(STATUS, &data, 0o600).unwrap_or(());
}

type Counts = BTreeMap<String, u64>;

/// Parse the complete output of nft list counters. Losing one counter can
/// change which saved positions appear to be active. Never return a prefix.
pub(crate) fn counters(text: &str) -> Option<(Counts, Counts)> {
    let mut hits = Counts::new();
    let mut bytes = Counts::new();
    let mut tokens = text.split_ascii_whitespace();
    for expected in ["table", "inet", "mf_priorities", "{"] {
        if tokens.next()? != expected {
            return None;
        }
    }
    loop {
        match tokens.next()? {
            "}" if tokens.next().is_none() => return Some((hits, bytes)),
            "counter" => {
                let name = tokens.next()?;
                if !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                    || tokens.next()? != "{"
                    || tokens.next()? != "packets"
                {
                    return None;
                }
                let count = tokens.next()?.parse().ok()?;
                if tokens.next()? != "bytes" {
                    return None;
                }
                let size = tokens.next()?.parse().ok()?;
                if tokens.next()? != "}" || hits.insert(name.to_owned(), count).is_some() {
                    return None;
                }
                let _previous = bytes.insert(name.to_owned(), size);
            }
            _ => return None,
        }
    }
}

/// One chain a network, `<name>_<n>` in the order of the networks' devices.
#[derive(Clone, Copy)]
pub(super) struct Hook {
    chain: &'static str,
    way: &'static str,
}

pub(super) const CLASSIFY: Hook = Hook {
    chain: "lan",
    way: "ingress",
};
pub(super) const LEARN: Hook = Hook {
    chain: "in",
    way: "ingress",
};
pub(super) const RESTORE: Hook = Hook {
    chain: "out",
    way: "egress",
};

/// Whether a listing of a table still has every network's hook.
///
/// The kernel takes the hook away when its device is unregistered (a bridge
/// or VLAN set up again) and leaves the chain, now on no device, with the
/// table, its sets and the other networks' chains in place.
pub(super) fn hooked<'a>(
    listing: &str,
    hook: Hook,
    devices: impl IntoIterator<Item = &'a String>,
) -> bool {
    devices.into_iter().enumerate().all(|(i, dev)| {
        let chain = format!("chain {}_{i} {{", hook.chain);
        let line = format!("type filter hook {} device \"{dev}\" ", hook.way);
        listing
            .lines()
            .map(str::trim)
            .skip_while(|l| *l != chain)
            .take_while(|l| *l != "}")
            .any(|l| l.starts_with(&line))
    })
}
