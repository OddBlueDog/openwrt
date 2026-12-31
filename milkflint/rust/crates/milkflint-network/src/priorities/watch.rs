//! Bounded, advisory detection. Only packets still using CS4 or EF after
//! classification enter these kernel counters. No flow or payload inspection.
use std::collections::BTreeMap;

use milkflint_sys::Runner;
use serde::Serialize;

use super::{Env, NFT, Result, nft::TABLE, policy::mac, run};

const SAMPLE_MS: u64 = 4000;
const MIN_MS: u64 = 12000;
const MIN_BPS: u64 = 2_000_000;

#[derive(Debug, Serialize, Default)]
pub(super) struct Report {
    pub(super) alerts: Vec<Alert>,
    pub(super) unavailable: bool,
    pub(super) full: bool,
}

#[derive(Debug, Serialize)]
pub(super) struct Alert {
    pub(super) device: String,
    pub(super) priority: &'static str,
    pub(super) bps: u64,
    pub(super) seconds: u64,
}

#[derive(Debug, Default)]
struct Reading {
    bytes: u64,
    sustained: u64,
}

type Key = (&'static str, String);
#[derive(Debug, Default)]
pub(super) struct Watch {
    last: Option<u64>,
    previous: BTreeMap<Key, Reading>,
    pub(super) report: Report,
}

// nft on OpenWrt may lack JSON support. A set contains only validated
// MAC keys and kernel counters. Treat a partial read as a missing sample.
fn parse(text: &str, class: &'static str, counts: &mut BTreeMap<Key, u64>) -> Option<bool> {
    if !text.trim_end().ends_with('}') || !text.contains("type ether_addr") {
        return None;
    }
    let Some((_, entries)) = text.split_once("elements = {") else {
        return Some(false);
    };
    let mut n = 0_usize;
    for entry in entries.split_once('}')?.0.split(',') {
        let mut words = entry.split_ascii_whitespace();
        let device = words.next()?;
        if !mac(device) || !words.any(|word| word == "bytes") {
            return None;
        }
        let bytes = words.next()?.parse().ok()?;
        let _old = counts.insert((class, device.to_owned()), bytes);
        n = n.saturating_add(1);
    }
    Some(n >= 256)
}

async fn read<R: Runner>(env: &Env<R>) -> Result<(BTreeMap<Key, u64>, bool)> {
    let mut counts = BTreeMap::new();
    let mut full = false;
    for (name, class) in [("watch_game", "gaming"), ("watch_voice", "voice")] {
        let args = ["-n", "list", "set", "inet", TABLE, name];
        let output = run(env, name, NFT, &args, None).await?;
        full |= parse(&output, class, &mut counts).ok_or("Incomplete device counters")?;
    }
    Ok((counts, full))
}

impl Watch {
    pub(super) async fn sample<R: Runner>(&mut self, env: &Env<R>, ms: u64) {
        if self
            .last
            .is_some_and(|last| ms.saturating_sub(last) < SAMPLE_MS.saturating_sub(500))
        {
            return;
        }
        // No slow or failed diagnostic read may stall the transfer detector.
        if let Ok(Ok((counts, full))) =
            tokio::time::timeout(std::time::Duration::from_millis(500), read(env)).await
        {
            self.update(ms, counts, full);
        } else {
            self.last = Some(ms);
            self.previous.clear();
            self.report = Report {
                unavailable: true,
                ..Report::default()
            };
        }
    }

    fn update(&mut self, ms: u64, counts: BTreeMap<Key, u64>, full: bool) {
        let elapsed = ms.saturating_sub(self.last.replace(ms).unwrap_or(ms));
        let mut next = BTreeMap::new();
        let mut alerts = Vec::new();
        for (key, bytes) in counts {
            let mut sustained = 0;
            if (3000..=5500).contains(&elapsed)
                && let Some(old) = self.previous.get(&key)
            {
                let bps = bytes
                    .saturating_sub(old.bytes)
                    .saturating_mul(8000)
                    .checked_div(elapsed)
                    .unwrap_or(0);
                if bps >= MIN_BPS {
                    sustained = old.sustained.saturating_add(elapsed);
                    if sustained >= MIN_MS {
                        alerts.push(Alert {
                            device: key.1.clone(),
                            priority: key.0,
                            bps,
                            seconds: sustained / 1000,
                        });
                    }
                }
            }
            let _old = next.insert(key, Reading { bytes, sustained });
        }
        alerts.sort_unstable_by_key(|a| std::cmp::Reverse(a.bps));
        let at_capacity = full || alerts.len() > 16;
        alerts.truncate(16);
        self.previous = next;
        self.report = Report {
            alerts,
            full: at_capacity,
            unavailable: false,
        };
    }
}

#[cfg(test)]
mod tests {
    use milkflint_sys::{FakeClock, FakeRunner, Host, Output, Root};

    use super::*;

    #[tokio::test]
    async fn a_full_set_is_said_whichever_it_is() {
        let set = |name: &str, devices: usize| {
            let one = |i| format!("02:00:00:00:00:{i:02x} counter packets 1 bytes 2");
            let all: Vec<_> = (0..devices).map(one).collect();
            Output::ok(format!(
                "set {name} {{ type ether_addr\n elements = {{ {} }} }}",
                all.join(", ")
            ))
        };
        for (game, voice, full) in [(256, 1, true), (1, 256, true), (255, 255, false)] {
            let list = |name| format!("{NFT} -n list set inet {TABLE} {name}");
            let runner = FakeRunner::new()
                .answer(&list("watch_game"), set("watch_game", game))
                .answer(&list("watch_voice"), set("watch_voice", voice));
            let env = Env::new(Host::new(Root::system(), runner, FakeClock::new(0)));
            let mut watch = Watch::default();
            watch.sample(&env, 0).await;
            assert_eq!(watch.report.full, full, "{game} {voice}");
        }
    }

    /// Sixteen devices that use a priority for bulk, and `more`.
    fn sixteen_and(more: u64) -> Watch {
        let mut watch = Watch::default();
        for sample in 0_u64..=3 {
            let mut data = BTreeMap::new();
            for id in 0_u64..16_u64.saturating_add(more) {
                let device = format!("02:00:00:00:00:{id:02x}");
                for (class, rate) in [
                    ("gaming", 1_000_000_u64.saturating_add(id)),
                    ("voice", 999_999),
                ] {
                    let _previous =
                        data.insert((class, device.clone()), sample.saturating_mul(rate));
                }
            }
            watch.update(sample.saturating_mul(4000), data, false);
        }
        watch
    }

    #[test]
    fn limit_alerts_and_keep_the_busiest_independent_of_class() {
        // as many as are shown is all of them
        assert!(!sixteen_and(0).report.full);
        let mut watch = sixteen_and(1);
        assert!(watch.report.full);
        assert_eq!(watch.report.alerts.len(), 16);
        assert!(
            watch
                .report
                .alerts
                .iter()
                .all(|a| a.priority == "gaming" && a.seconds == 12)
        );
        assert_eq!(
            watch.report.alerts.first().map(|a| a.device.as_str()),
            Some("02:00:00:00:00:10")
        );
        watch.update(16000, BTreeMap::new(), false);
        assert!(!watch.report.full);
        assert!(watch.report.alerts.is_empty());
    }

    #[test]
    fn separate_devices_classes_and_reset_after_gaps() {
        let mut watch = Watch::default();
        let mut tick = |ms, bytes| {
            let mut data = BTreeMap::new();
            let text = format!(
                "set watch_game {{ type ether_addr\n elements = {{ 02:00:00:00:00:11 expires 55s counter packets 90 bytes {bytes}, 02:00:00:00:00:12 counter packets 2 bytes 30 }} }}"
            );
            assert_eq!(parse(&text, "gaming", &mut data), Some(false));
            assert_eq!(
                parse("set watch_voice { type ether_addr }", "voice", &mut data),
                Some(false)
            );
            watch.update(ms, data, false);
            watch.report.alerts.len()
        };
        assert_eq!(tick(0, 50_000_000), 0);
        assert_eq!(tick(4000, 51_000_000), 0);
        assert_eq!(tick(8000, 52_000_000), 0);
        assert_eq!(tick(12000, 53_000_000), 1);
        assert_eq!(tick(16000, 53_999_999), 0);
        assert_eq!(tick(20000, 60_000_000), 0);
        assert_eq!(tick(24000, 62_000_000), 0);
        assert_eq!(tick(40000, 90_000_000), 0);
        assert_eq!(tick(44000, 1), 0);
        // cut short, or something else's
        for bad in ["set watch_voice { type ether_addr", "set x { type mark }"] {
            assert_eq!(parse(bad, "voice", &mut BTreeMap::new()), None, "{bad}");
        }
        assert!(
            parse(
                "type ether_addr elements = { broken }",
                "voice",
                &mut BTreeMap::new()
            )
            .is_none()
        );
    }
}
