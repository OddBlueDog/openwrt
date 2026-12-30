//! MilkFlint's published releases, looked up on GitHub only when asked, and
//! which of two versions is the later one.

use std::cmp::Ordering;

use serde::Deserialize;

use super::wire::{Direction, Firmware, Release};

/// The public repository's releases, newest first. GitHub sees this
/// router's internet address, as any website does; nothing else is sent.
pub(super) const API: &str = "https://api.github.com/repos/OddBlueDog/openwrt/releases?per_page=10";
/// Where every file of a release is.
const DOWNLOADS: &str = "https://github.com/OddBlueDog/openwrt/releases/download/";
const NOTES: &str = "https://github.com/OddBlueDog/openwrt/releases/tag/";
/// The biggest file worth downloading (they're 42 MB).
const MAX_SIZE: u64 = 128 << 20;

/// A MilkFlint version, in parts that compare: `1.0.0b9`, `1.0.0`, `1.1`
/// (which is `1.1.0`), and the first ones' `0.861a`, whose digits after the
/// dot were a decimal fraction (0.861a came before 0.87a).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Version {
    numbers: [u64; 3],
    /// `a` before `b` before a release without a letter.
    letter: u8,
    count: u64,
}

pub(super) fn version(text: &str) -> Option<Version> {
    let split = text
        .find(|c: char| c.is_ascii_lowercase())
        .unwrap_or(text.len());
    let (digits, suffix) = text.split_at_checked(split)?;
    let number = |s: &str| {
        (!s.is_empty() && s.len() <= 9 && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u64>().ok())
            .flatten()
    };
    let parts: Vec<&str> = digits.split('.').collect();
    let numbers = match parts.as_slice() {
        ["0", fraction] if (1..=6).contains(&fraction.len()) => {
            [0, number(&format!("{fraction:0<6}"))?, 0]
        }
        [major, minor] => [number(major)?, number(minor)?, 0],
        [major, minor, patch] => [number(major)?, number(minor)?, number(patch)?],
        _ => return None,
    };
    let mut rest = suffix.chars();
    let (letter, count) = match rest.next() {
        None => (u8::MAX, 0),
        Some(c @ ('a' | 'b')) => {
            let n = rest.as_str();
            (
                u8::try_from(c).ok()?,
                if n.is_empty() { 1 } else { number(n)? },
            )
        }
        Some(_) => return None,
    };
    Some(Version {
        numbers,
        letter,
        count,
    })
}

/// The number of commits a build has (`r33513-2781973f34`).
fn commits(revision: &str) -> Option<u64> {
    let build = revision.strip_prefix('r')?;
    let end = build.find(['-', '+']).unwrap_or(build.len());
    build.get(..end)?.parse().ok()
}

/// Which of two firmwares is the later one: by version, then, for builds of
/// one version, by how many commits they have.
pub(super) fn direction(now: &Firmware, next: &Firmware) -> Direction {
    let order = |o: Ordering| {
        if o.is_lt() {
            Direction::Newer
        } else {
            Direction::Older
        }
    };
    if now.distribution != next.distribution {
        return Direction::Unknown;
    }
    let (Some(old), Some(new)) = (now.version.as_deref(), next.version.as_deref()) else {
        return Direction::Unknown;
    };
    let by_version = match (version(old), version(new)) {
        (Some(a), Some(b)) => a.cmp(&b),
        _ if old == new => Ordering::Equal,
        _ => return Direction::Unknown,
    };
    if by_version != Ordering::Equal {
        return order(by_version);
    }
    let (Some(from), Some(to)) = (now.revision.as_deref(), next.revision.as_deref()) else {
        return Direction::Unknown;
    };
    if from == to {
        return Direction::Same;
    }
    match (commits(from), commits(to)) {
        (Some(a), Some(b)) if a != b => order(a.cmp(&b)),
        _ => Direction::Unknown,
    }
}

#[derive(Debug, Deserialize)]
struct Asset {
    #[serde(default)]
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Listed {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default, rename = "published_at")]
    published: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

/// A release with a file for this router.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Found {
    pub(super) release: Release,
    /// Its image's name.
    pub(super) file: String,
    /// Where it and the text file with its SHA-256 are.
    pub(super) url: String,
    pub(super) sum_url: String,
    /// Where that text file's signature is, if the release has one.
    pub(super) signature_url: Option<String>,
    /// The SHA-256 GitHub worked out when it was uploaded, in hex.
    pub(super) digest: Option<String>,
}

/// 64 hex digits, lower case.
pub(super) fn sha256_hex(text: &str) -> Option<String> {
    (text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| text.to_ascii_lowercase())
}

/// The SHA-256 a published `.sha256` file gives for `file`: one line, the
/// sum, then the name.
pub(super) fn published_sum(text: &str, file: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut words = line.split_ascii_whitespace();
        let sum = sha256_hex(words.next()?)?;
        let name = words.next()?;
        (name.trim_start_matches('*') == file).then_some(sum)
    })
}

fn plain(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 200
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._~+-".contains(&b))
}

/// The newest release with an image for `board` (`glinet,gl-mt6000`) in
/// GitHub's answer. Every address is made here from the release's tag and
/// the file's name: one that leads elsewhere is passed over.
///
/// # Errors
/// The answer isn't GitHub's list of releases.
pub(super) fn newest(json: &str, board: &str, now: &Firmware) -> Result<Option<Found>, ()> {
    let list: Vec<Listed> = serde_json::from_str(json).map_err(drop)?;
    let ending = format!(
        "-mediatek-filogic-{}-squashfs-sysupgrade.bin",
        board.replace(',', "_")
    );
    let mut found: Vec<(Version, Found)> = list
        .into_iter()
        .filter(|r| !r.draft && plain(&r.tag_name))
        .filter_map(|r| {
            let name = r.tag_name.strip_prefix("milkflint-")?.to_owned();
            let order = version(&name)?;
            let image = r.assets.iter().find(|a| {
                plain(&a.name)
                    && a.name.starts_with(&format!("milkflint-{name}-"))
                    && a.name.ends_with(&ending)
            })?;
            let address = |file: &str| format!("{DOWNLOADS}{}/{file}", r.tag_name);
            let listed = |file: &str| {
                let mut all = r.assets.iter();
                all.any(|a| a.name == file && a.browser_download_url == address(file))
            };
            let sum = format!("{}.sha256", image.name);
            let signature = format!("{sum}.sig");
            if image.browser_download_url != address(&image.name)
                || !listed(&sum)
                || !(1..=MAX_SIZE).contains(&image.size)
            {
                return None;
            }
            let next = Firmware {
                distribution: now.distribution.clone(),
                version: Some(name.clone()),
                revision: image
                    .name
                    .strip_prefix(&format!("milkflint-{name}-"))
                    .and_then(|rest| rest.strip_suffix(&ending))
                    .map(str::to_owned),
                kernel: None,
            };
            let direction = if now.distribution.as_deref() == Some("MilkFlint") {
                direction(now, &next)
            } else {
                Direction::Unknown
            };
            Some((
                order,
                Found {
                    release: Release {
                        version: name,
                        published: r.published.clone().unwrap_or_default(),
                        prerelease: r.prerelease,
                        size: image.size,
                        notes: format!("{NOTES}{}", r.tag_name),
                        direction,
                    },
                    url: address(&image.name),
                    sum_url: address(&sum),
                    signature_url: listed(&signature).then(|| address(&signature)),
                    digest: image
                        .digest
                        .as_deref()
                        .and_then(|d| d.strip_prefix("sha256:"))
                        .and_then(sha256_hex),
                    file: image.name.clone(),
                },
            ))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found.pop().map(|(_, f)| f))
}

#[cfg(test)]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn milkflint(version: &str, revision: &str) -> Firmware {
        Firmware {
            distribution: Some("MilkFlint".to_owned()),
            version: Some(version.to_owned()),
            revision: Some(revision.to_owned()),
            kernel: None,
        }
    }

    #[test]
    fn versions_in_the_order_they_came_out() {
        let order = [
            "0.85a", "0.861a", "0.87a", "0.9a", "0.91a", "1.0.0a", "1.0.0b1", "1.0.0b2", "1.0.0b9",
            "1.0.0b10", "1.0.0", "1.0.1b1", "1.0.1", "1.1b1", "1.1", "1.1.1", "1.2", "1.10.0",
            "2.0.0a",
        ];
        for pair in order.windows(2) {
            let (old, new) = (version(pair[0]).unwrap(), version(pair[1]).unwrap());
            assert!(old < new, "{pair:?}");
        }
        assert_eq!(version("1.1"), version("1.1.0"));
        for bad in [
            "",
            "1",
            "1.0.0c1",
            "1.0.0b1x",
            "v1.0.0",
            "1..0",
            "0.",
            "0.a",
            "25.12-SNAPSHOT",
            "1.0.0b-1",
            "1.0.0.0",
            "9999999999.0.0",
        ] {
            assert_eq!(version(bad), None, "{bad}");
        }
    }

    #[test]
    fn newer_same_or_older() {
        let now = milkflint("1.0.0b9", "r33513-2781973f34");
        let against = |v, r| direction(&now, &milkflint(v, r));
        assert_eq!(against("1.0.0b10", "r33600-a"), Direction::Newer);
        assert_eq!(against("1.0.0b8", "r33700-a"), Direction::Older);
        assert_eq!(against("1.0.0b9", "r33513-2781973f34"), Direction::Same);
        // two builds of one version: by their commits
        assert_eq!(against("1.0.0b9", "r33514-a"), Direction::Newer);
        assert_eq!(against("1.0.0b9", "r33512-a"), Direction::Older);
        assert_eq!(against("1.0.0b9", "r33513-other"), Direction::Unknown);
        assert_eq!(against("something", "r1-a"), Direction::Unknown);
        let openwrt = Firmware {
            distribution: Some("OpenWrt".to_owned()),
            ..milkflint("25.12.7", "r33513-2781973f34")
        };
        assert_eq!(direction(&now, &openwrt), Direction::Unknown);
        let unnamed = |version: Option<&str>| Firmware {
            version: version.map(str::to_owned),
            revision: None,
            ..now.clone()
        };
        for next in [Firmware::default(), unnamed(None), unnamed(Some("1.0.0b9"))] {
            assert_eq!(direction(&now, &next), Direction::Unknown, "{next:?}");
        }
    }

    const BOARD: &str = "glinet,gl-mt6000";

    fn asset(tag: &str, file: &str) -> Value {
        json!({ "name": file, "size": 42_000_000, "browser_download_url": format!("{DOWNLOADS}{tag}/{file}") })
    }

    fn release(version: &str) -> Value {
        let tag = format!("milkflint-{version}");
        let file = format!(
            "milkflint-{version}-r33600-abc-mediatek-filogic-glinet_gl-mt6000-squashfs-sysupgrade.bin"
        );
        json!({ "tag_name": tag, "draft": false, "prerelease": true, "published_at": "2026-12-20T10:00:00Z",
            "assets": [asset(&tag, &file), asset(&tag, &format!("{file}.sha256")), asset(&tag, &format!("{file}.sha256.sig"))] })
    }

    fn found(list: &[Value]) -> Option<String> {
        newest(
            &serde_json::to_string(list).unwrap(),
            BOARD,
            &milkflint("1.0.0b9", "r33513-a"),
        )
        .unwrap()
        .map(|f| f.release.version)
    }

    #[test]
    fn the_newest_release_with_a_file_for_this_router() {
        // by version, not by the order GitHub gives them in
        assert_eq!(
            found(&[release("1.0.0b9"), release("1.0.0b10"), release("1.0.0b2")]).as_deref(),
            Some("1.0.0b10")
        );
        let with = |place: &str, value: Value| {
            let mut r = release("1.0.0b11");
            *r.pointer_mut(place).unwrap() = value;
            found(&[release("1.0.0b10"), r]).unwrap()
        };
        assert_eq!(with("/published_at", json!(null)), "1.0.0b11");
        let other = "milkflint-1.0.0b11-r1-mediatek-filogic-other-squashfs-sysupgrade.bin";
        for (place, value) in [
            ("/draft", json!(true)),
            ("/tag_name", json!("milkflint-1.0.0b11/../../other")),
            ("/tag_name", json!("nightly")),
            // another router's file, none at all, or no published SHA-256
            ("/assets/0/name", json!(other)),
            ("/assets", json!([])),
            ("/assets/1", json!({})),
            // an address that leads elsewhere, a size that can't be
            (
                "/assets/0/browser_download_url",
                json!("https://example.com/x.bin"),
            ),
            (
                "/assets/1/browser_download_url",
                json!("http://github.com/x.sha256"),
            ),
            ("/assets/0/size", json!(0)),
            ("/assets/0/size", json!(1_u64 << 40)),
        ] {
            assert_eq!(with(place, value), "1.0.0b10", "{place}");
        }
        assert_eq!(found(&[]), None);
    }

    #[test]
    fn a_release_without_a_signature_is_still_the_newest() {
        let signature = |r: &Value| {
            let list = serde_json::to_string(&[r]).unwrap();
            let found = newest(&list, BOARD, &Firmware::default()).unwrap();
            found.unwrap().signature_url
        };
        let mut r = release("1.0.0b11");
        assert_eq!(
            signature(&r).unwrap(),
            r["assets"][2]["browser_download_url"]
        );
        // one that's somewhere else is none
        r["assets"][2]["browser_download_url"] = json!("https://example.com/x.sha256.sig");
        assert_eq!(signature(&r), None);
        r["assets"].as_array_mut().unwrap().truncate(2);
        assert_eq!(signature(&r), None);
    }

    #[test]
    fn an_answer_that_isnt_the_list() {
        for text in ["", "null", "{\"message\":\"Not Found\"}", "<html>"] {
            assert!(newest(text, BOARD, &Firmware::default()).is_err(), "{text}");
        }
    }

    #[test]
    fn the_published_sum_is_the_files_own_line() {
        let sum = "AB".repeat(32);
        let low = "ab".repeat(32);
        assert_eq!(
            published_sum(&format!("{sum} *x.bin\n"), "x.bin"),
            Some(low.clone())
        );
        assert_eq!(
            published_sum(&format!("{low}  x.bin"), "x.bin"),
            Some(low.clone())
        );
        for bad in [
            format!("{low} *other.bin"),
            low.clone(),
            format!("{} *x.bin", &low[1..]),
            "<html>".to_owned(),
            String::new(),
        ] {
            assert_eq!(published_sum(&bad, "x.bin"), None, "{bad}");
        }
    }
}
