//! The Network Quality probe's rounds since the last sample
//! (`/tmp/milkflint/netquality.json`): a `net:` line for the Wi-Fi and
//! debug logs, and trouble when the internet or DNS was lost.

use milkflint_core::uc;
use serde_json::Value;

use super::fmt::{add, fixed, number, s_arg};

/// The probe's rounds already said.
#[derive(Debug, Clone)]
pub struct Net {
    /// The newest round's time.
    seen: f64,
    /// A round since this started had a gateway reply.
    gw_answered: bool,
    /// The gateway said not to answer pings.
    gw_quiet: Option<Value>,
}

/// What the rounds since the last sample make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rounds {
    /// Said once: the gateway doesn't answer pings, so it's left out.
    pub note: Option<String>,
    /// The `net:` line.
    pub text: String,
    /// The internet, DNS or an answering gateway was lost.
    pub lost: bool,
}

/// ucode's `max(...got)`: the first, then each that is bigger.
fn umax(got: &[f64]) -> f64 {
    got.iter()
        .copied()
        .reduce(|cur, next| if next > cur { next } else { cur })
        .unwrap_or(0.0)
}

impl Net {
    /// Rounds after `now` (epoch s) are new.
    #[allow(clippy::cast_precision_loss, reason = "epoch seconds fit a double")]
    pub const fn new(now: i64) -> Self {
        Self {
            seen: now as f64,
            gw_answered: false,
            gw_quiet: None,
        }
    }

    /// The rounds in `nq` (the probe's file) newer than the last seen.
    pub fn rounds(&mut self, nq: &Value) -> Option<Rounds> {
        let samples = nq.get("samples").and_then(Value::as_array)?;
        let at = |r: &Value| number(r.get("t"));
        let newest = at(samples.last()?);
        // the clock was set back: only the last round is surely new
        let seen = if newest < self.seen {
            newest - 1.0
        } else {
            self.seen
        };
        // from the end, so a round from before that isn't new again
        let new = samples.iter().rev();
        let mut rounds: Vec<&Value> = new
            .take_while(|r| at(r) > seen && at(r) <= newest)
            .collect();
        rounds.reverse();
        if rounds.is_empty() {
            return None;
        }
        self.seen = newest;
        if rounds
            .iter()
            .any(|r| r.get("gateway").is_some_and(|g| !g.is_null()))
        {
            self.gw_answered = true;
        }
        let gw = nq
            .get("targets")
            .and_then(|t| t.get("gateway"))
            .filter(|g| !g.is_null());
        let answers = match nq.get("gateway_answers") {
            Some(Value::Bool(b)) => *b,
            _ => self.gw_answered,
        };
        let quiet = gw.is_some() && !answers;
        let note = (quiet && self.gw_quiet.as_ref() != gw).then(|| {
            format!(
                "net: gateway {}: no ping reply (many providers' gateways never answer), so it's left out of these lines",
                uc::template(gw)
            )
        });
        self.gw_quiet = if quiet { gw.cloned() } else { None };

        let count = rounds.len();
        let mut parts = Vec::new();
        let mut lost = false;
        for k in ["gateway", "internet", "dns"] {
            if k == "gateway" && quiet {
                continue;
            }
            let got: Vec<f64> = rounds
                .iter()
                .filter_map(|r| r.get(k).filter(|v| !v.is_null()))
                .map(|v| number(Some(v)))
                .collect();
            if got.len() < count {
                parts.push(format!(
                    "{k} lost {}/{count}",
                    count.saturating_sub(got.len())
                ));
                lost = true;
            } else {
                parts.push(format!("{k} {} ms", fixed(umax(&got), 1)));
            }
        }
        // the UK/Europe/US servers, pinged once a minute: how far the
        // slowness reaches, so not trouble by themselves
        let routed: Vec<&serde_json::Map<String, Value>> = rounds
            .iter()
            .filter_map(|r| r.get("routes").and_then(Value::as_object))
            .collect();
        if !routed.is_empty() {
            let targets = nq
                .get("targets")
                .and_then(|t| t.get("routes"))
                .and_then(Value::as_array);
            for r in targets.into_iter().flatten() {
                let key = r.get("key");
                let name = uc::template(key);
                let got: Vec<f64> = routed
                    .iter()
                    .filter_map(|s| s.get(&name).filter(|v| !v.is_null()))
                    .map(|v| number(Some(v)))
                    .collect();
                if got.is_empty() {
                    parts.push(format!("{} no answer", uc::template(key)));
                } else {
                    parts.push(format!("{} {} ms", s_arg(key), fixed(umax(&got), 1)));
                }
            }
        }
        let mut line = format!("net: {}", parts.join(", "));
        if count > 1 {
            add(&mut line, format_args!(" (worst of {count} rounds)"));
        }
        Some(Rounds {
            note,
            text: line,
            lost,
        })
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use super::*;
    use serde_json::json;

    fn nq(samples: &Value) -> Value {
        json!({
            "targets": { "gateway": "10.0.2.2", "routes": [ { "key": "uk" }, { "key": "eu" } ] },
            "gateway_answers": true,
            "samples": samples
        })
    }

    #[test]
    fn rounds_since_the_last_sample() {
        let mut n = Net::new(100);
        let f = nq(&json!([
            { "t": 90, "gateway": 9.0, "internet": 1, "dns": 1 },
            { "t": 105, "gateway": 0.264, "internet": 8.658, "dns": 3.8 },
            { "t": 110, "gateway": 0.394, "internet": 18.904, "dns": 4.31, "routes": { "uk": 12.25, "eu": null } }
        ]));
        let r = n.rounds(&f).unwrap();
        assert_eq!(
            r.text,
            "net: gateway 0.4 ms, internet 18.9 ms, dns 4.3 ms, uk 12.2 ms, eu no answer (worst of 2 rounds)"
        );
        assert!(!r.lost);
        assert_eq!(r.note, None);
        // nothing newer: no line
        assert_eq!(n.rounds(&f), None);
        let g = nq(&json!([{ "t": 120, "gateway": 1, "internet": null, "dns": 2 }]));
        let r = n.rounds(&g).unwrap();
        assert_eq!(r.text, "net: gateway 1.0 ms, internet lost 1/1, dns 2.0 ms");
        assert!(r.lost);
    }

    #[test]
    fn rounds_after_the_clock_was_set_back() {
        let round = |t: i64, ms: i64| json!({ "t": t, "gateway": 1, "internet": ms, "dns": 2 });
        let mut n = Net::new(5000);
        let before = [round(5005, 50), round(5010, 51)];
        assert!(n.rounds(&nq(&json!(before))).is_some());
        let [a, b] = before;
        let text = |r: Option<Rounds>| r.map(|r| r.text);
        // the rounds from before it aren't new again
        assert_eq!(
            text(n.rounds(&nq(&json!([a, b, round(1400, 8)])))).as_deref(),
            Some("net: gateway 1.0 ms, internet 8.0 ms, dns 2.0 ms")
        );
        assert_eq!(
            text(n.rounds(&nq(&json!([a, b, round(1400, 8), round(1405, 9)])))).as_deref(),
            Some("net: gateway 1.0 ms, internet 9.0 ms, dns 2.0 ms")
        );
        assert_eq!(
            n.rounds(&nq(&json!([a, b, round(1400, 8), round(1405, 9)]))),
            None
        );
    }

    #[test]
    fn a_gateway_that_never_answers_is_said_once() {
        let mut n = Net::new(0);
        let mut f = json!({ "targets": { "gateway": "192.168.0.1" }, "gateway_answers": false,
            "samples": [ { "t": 5, "gateway": null, "internet": 3, "dns": 4 } ] });
        let r = n.rounds(&f).unwrap();
        assert_eq!(
            r.note.as_deref(),
            Some(
                "net: gateway 192.168.0.1: no ping reply (many providers' gateways never answer), so it's left out of these lines"
            )
        );
        assert_eq!(r.text, "net: internet 3.0 ms, dns 4.0 ms");
        f["samples"] = json!([{ "t": 6, "gateway": null, "internet": 3, "dns": 4 }]);
        assert_eq!(n.rounds(&f).unwrap().note, None);
        assert_eq!(n.rounds(&json!({ "samples": 5 })), None);
        assert_eq!(n.rounds(&json!(null)), None);
    }
}
