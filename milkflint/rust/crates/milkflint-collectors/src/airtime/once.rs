//! `airtime once`: a test's passes.

use milkflint_core::uc::truthy;
use serde_json::{Map, Value};

use super::driver::{Ap, Driver};
use super::num::Num;
use super::pass::{Airtime, PassInput};
use super::policy::Band;
use super::wire::Json;

/// A test's input: `{ bands, radio_of, names, settings, steps: [{ t, aps,
/// (bands, settings, watched, files) }] }`.
struct Fixture {
    input: Value,
}

impl Fixture {
    fn read(path: &str) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        let input = serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
        Ok(Self { input })
    }

    fn map(&self, key: &str) -> Map<String, Value> {
        self.input
            .get(key)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    fn steps(&self) -> &[Value] {
        self.input
            .get("steps")
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }
}

fn bands_of(v: Option<&Value>) -> [bool; 3] {
    Band::ALL.map(|b| v.and_then(|v| v.get(b.name())).is_some_and(truthy))
}

fn aps_of(step: &Value) -> Vec<Ap> {
    step.get("aps")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |l| l.iter().map(Ap::from_json).collect())
}

/// `airtime once FILE`: the passes in FILE, nothing set on the router (and
/// nothing read of it that FILE gives), the last state as `%.J` writes it.
///
/// # Errors
/// FILE can't be read, or isn't JSON.
pub fn once(path: &str, drv: &mut impl Driver) -> Result<String, String> {
    let f = Fixture::read(path)?;
    let (radio_of, known) = (f.map("radio_of"), f.map("names"));
    let settings = f.input.get("settings").and_then(Value::as_object);
    let on = bands_of(f.input.get("bands"));
    let mut a = Airtime::default();
    let mut last = None;
    for step in f.steps() {
        let aps = aps_of(step);
        let now = Num::field(step, "t");
        let p = PassInput {
            aps: &aps,
            radio_of: &radio_of,
            on,
            known: &known,
            now,
            steady: now,
            dry: true,
            watched: true,
            wifi: settings,
        };
        last = Some((now, a.pass(&p, drv)));
    }
    let mut j = Json::new(true);
    match last {
        Some((now, rows)) => a.write_state(&mut j, now.trunc(), &rows),
        None => j.null(),
    }
    j.raw("\n");
    Ok(j.as_str().to_owned())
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
    use super::super::num::uc_text;
    use super::super::pass::HISTORY;
    use super::super::tests::{Logged, devices, write};
    use super::*;
    use milkflint_sys::Root;
    use proptest::prelude::*;
    use serde_json::json;

    const FIXTURE: &str = include_str!("testdata/airtime-fixture.json");

    /// The passes in FILE applied as the service applies them, every write
    /// logged.
    ///
    /// The devices' driver files are under `root` (`step.files`, written
    /// first). Printed: the last state, every write and weight in order, and
    /// how many of those came before the final release.
    fn trace(root: &Root, path: &str) -> Result<String, String> {
        let f = Fixture::read(path)?;
        let (radio_of, known) = (f.map("radio_of"), f.map("names"));
        let mut drv = Logged::new(root.clone());
        let mut a = Airtime::default();
        let mut last = None;
        for step in f.steps() {
            for (file, text) in step
                .get("files")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                let at = root.path(file);
                if let Some(dir) = at.parent() {
                    drop(std::fs::create_dir_all(dir));
                }
                drop(std::fs::write(at, uc_text(text)));
            }
            let pick = |k: &str| {
                step.get(k)
                    .filter(|v| !v.is_null())
                    .or_else(|| f.input.get(k))
            };
            let aps = aps_of(step);
            let now = Num::field(step, "t");
            let p = PassInput {
                aps: &aps,
                radio_of: &radio_of,
                on: bands_of(pick("bands")),
                known: &known,
                now,
                steady: now,
                dry: false,
                watched: step
                    .get("watched")
                    .filter(|v| !v.is_null())
                    .is_none_or(truthy),
                wifi: pick("settings").and_then(Value::as_object),
            };
            last = Some((now, a.pass(&p, &mut drv)));
        }
        let before = drv.log.len();
        a.release_all(&mut drv);
        let mut j = Json::new(true);
        j.obj();
        let state = j.key("state");
        match last {
            Some((now, rows)) => a.write_state(state, now.trunc(), &rows),
            None => state.null(),
        }
        j.key("writes")
            .value(&Value::Array(std::mem::take(&mut drv.log)));
        j.key("released")
            .int(i64::try_from(before).unwrap_or(i64::MAX));
        j.end_obj();
        j.raw("\n");
        Ok(j.as_str().to_owned())
    }

    /// `airtime once` on a fixture (nothing read of the router: an empty
    /// root).
    fn once_of(fixture: &Value) -> (String, Value) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f.json");
        std::fs::write(&path, fixture.to_string()).unwrap();
        let mut drv = Logged::new(Root::at(dir.path().join("root")));
        let text = once(&path.to_string_lossy(), &mut drv).unwrap();
        assert!(drv.log.is_empty(), "a dry pass sets nothing");
        let v = serde_json::from_str(&text).unwrap();
        (text, v)
    }

    fn fixture() -> Value {
        serde_json::from_str(FIXTURE).unwrap()
    }

    fn with_settings(settings: Value) -> Value {
        let mut f = fixture();
        f["settings"] = settings;
        f
    }

    #[test]
    fn once_is_the_ucode_services_byte_for_byte() {
        let (text, _) = once_of(&fixture());
        assert_eq!(text, include_str!("testdata/once-fixture.ucode.txt"));
        let (text, _) = once_of(&with_settings(json!({ "airtime_5g_auto": "balanced" })));
        assert_eq!(text, include_str!("testdata/once-auto.ucode.txt"));
    }

    /// The service's own file is `%J`, one line: the same passes written
    /// so are ucode's `%J` of the state its `once` printed.
    #[test]
    fn the_state_file_is_ucodes_compact_json() {
        let f = fixture();
        let mut a = Airtime::default();
        let mut drv = Logged::new(Root::at("/nonexistent"));
        let (radio_of, known) = (
            f["radio_of"].as_object().cloned().unwrap(),
            f["names"].as_object().cloned().unwrap(),
        );
        let mut last = None;
        for step in f["steps"].as_array().unwrap() {
            let aps = aps_of(step);
            let p = PassInput {
                aps: &aps,
                radio_of: &radio_of,
                on: bands_of(f.get("bands")),
                known: &known,
                now: Num::field(step, "t"),
                steady: Num::field(step, "t"),
                dry: true,
                watched: true,
                wifi: None,
            };
            last = Some((p.now, a.pass(&p, &mut drv)));
        }
        let (now, rows) = last.unwrap();
        let mut j = Json::new(false);
        a.write_state(&mut j, now.trunc(), &rows);
        let golden: Value =
            serde_json::from_str(include_str!("testdata/once-fixture.ucode.txt")).unwrap();
        assert_eq!(j.as_str(), milkflint_core::ucjson::to_string(&golden));
    }

    /// airtime.sh's checks of the policy on the made-up devices.
    #[test]
    fn the_policy_on_made_up_devices() {
        let (_, s) = once_of(&fixture());
        // full, slow (its rate dips in the last second: its share doesn't
        // follow one second), weak, lost, a good one whose frames only fail
        // while it sleeps, and a slow one below the very slow rate
        assert_eq!(
            devices(&s, "class"),
            r#""full" "slow" "weak" "lost" "full" "slow""#
        );
        assert_eq!(devices(&s, "weight"), "256 192 48 32 256 128");
        assert_eq!(devices(&s, "narrowed"), "false false true true false false");
        assert_eq!(devices(&s, "tries"), "0 0 6 2 0 0");
        // pacing: the weak, the lost and the slowest of the slow, each its
        // class's goal; the weak one held for 0.4 s of the last second
        assert_eq!(s["radios"][0]["pacing"], true);
        assert_eq!(devices(&s, "paced"), "false false true true false true");
        assert_eq!(devices(&s, "pace"), "0 0 120 50 0 170");
        assert_eq!(devices(&s, "held"), "0.0 0.0 0.4 0.0 0.0 0.0");
        assert_eq!(
            s["radios"][0]["rates"],
            json!({ "full": 60, "pace": 30, "weak": 12 })
        );
        assert_eq!(
            s["radios"][0]["goals"],
            json!({ "slow": 17, "weak": 12, "lost": 5 })
        );
        // the channel's second: busy 95%, the radio sending 86% and its
        // devices heard 2%: 7% other networks and noise, in the history too
        let r = &s["radios"][0];
        assert_eq!(
            format!(
                "{:.2} {:.2}",
                r["busy"].as_f64().unwrap(),
                r["other"].as_f64().unwrap()
            ),
            "0.95 0.07"
        );
        let last = r["history"].as_array().unwrap().last().unwrap();
        assert_eq!(format!("{:.2}", last["other"].as_f64().unwrap()), "0.07");
        // 160 MHz around 5250 MHz: channels 36 to 64
        assert_eq!((&r["channel"], &r["width"]), (&json!(36), &json!(160)));
        assert_eq!(r["channels"], json!([36, 40, 44, 48, 52, 56, 60, 64]));
        // a device's link in detail, and the radio's noise
        let d0 = &r["devices"][0];
        assert_eq!(r["noise"], -92);
        assert_eq!(
            d0["tx_phy"],
            json!({ "rate": 1_200_900, "mhz": 80, "he": true, "mcs": 11, "nss": 2 })
        );
        assert_eq!(
            (&d0["rx_phy"]["vht"], &d0["rx_phy"]["mhz"]),
            (&json!(true), &json!(160))
        );
        assert_eq!(
            (&d0["chains"], &d0["connected"]),
            (&json!([-58, -61]), &json!(3723))
        );
        assert_eq!(
            r["devices"][1]["tx_phy"],
            json!({ "rate": 130_000, "mhz": 40, "ht": true, "mcs": 15, "nss": 2 })
        );
        // nothing known of one: none
        assert_eq!(
            (&r["devices"][2]["tx_phy"], &r["devices"][2]["chains"]),
            (&Value::Null, &Value::Null)
        );
        assert_eq!(
            (&d0["name"], &r["devices"][1]["name"]),
            (&json!("laptop"), &Value::Null)
        );
    }

    #[test]
    fn counters_that_count_nothing_are_judged_as_none() {
        let strip = |counted: bool| {
            let mut f = fixture();
            for step in f["steps"].as_array_mut().unwrap() {
                for s in step["aps"][0]["stations"].as_array_mut().unwrap() {
                    let s = s.as_object_mut().unwrap();
                    if counted {
                        for k in ["1", "2", "3-4", "5-8", "9+"] {
                            s["attempts"][k] = json!(0);
                        }
                    } else {
                        let _ = s.remove("attempts");
                    }
                }
            }
            f
        };
        let (wed, none) = (strip(true), strip(false));
        let judged = |s: &Value| {
            format!(
                "{} {} {}",
                devices(s, "class"),
                devices(s, "weight"),
                devices(s, "tries")
            )
        };
        let (_, w) = once_of(&wed);
        let (_, n) = once_of(&none);
        assert_eq!(judged(&w), judged(&n));
        assert_ne!(judged(&w), "");
    }

    #[test]
    fn a_bands_settings_and_the_auto_shares() {
        let settings = |s: &Value| {
            let r = &s["radios"][0];
            format!(
                "{} {} {} {}",
                r["rates"],
                r["goals"],
                devices(s, "pace"),
                devices(s, "aim")
            )
        };
        let (_, s) = once_of(&with_settings(
            json!({ "airtime_5g_pace": "50", "airtime_5g_goal_slow": "25", "airtime_5g_goal_lost": "3" }),
        ));
        assert_eq!(
            settings(&s),
            r#"{"full":60,"pace":50,"weak":12} {"slow":25,"weak":12,"lost":3} 0 250 120 30 0 250 0 0 0 0 0 0"#
        );
        let (_, s) = once_of(&with_settings(
            json!({ "airtime_5g_weak": "100", "airtime_5g_goal_weak": "500", "airtime_5g_full": "abc" }),
        ));
        assert_eq!(
            settings(&s),
            r#"{"full":60,"pace":30,"weak":12} {"slow":17,"weak":12,"lost":5} 0 0 120 50 0 170 0 0 0 0 0 0"#
        );
        let auto = |s: &Value| {
            let r = &s["radios"][0];
            format!(
                "{} {} {} {} {} {}",
                r["auto"],
                r["competing"],
                r["rates"]["pace"],
                devices(s, "paced"),
                devices(s, "pace"),
                devices(s, "aim")
            )
        };
        for (strength, want) in [
            (
                "balanced",
                r#""balanced" 1 40.0 false true true true false true 0 317 50 50 0 159 0 317 50 50 0 159"#,
            ),
            (
                "gentle",
                r#""gentle" 2 26.7 false false true true false true 0 0 91 50 0 217 0 0 91 50 0 217"#,
            ),
            (
                "strict",
                r#""strict" 1 45.8 false true true true false true 0 300 50 50 0 106 0 300 50 50 0 106"#,
            ),
        ] {
            let (_, s) = once_of(&with_settings(json!({ "airtime_5g_auto": strength })));
            assert_eq!(auto(&s), want, "{strength}");
        }
        let (_, s) = once_of(&with_settings(json!({ "airtime_5g_auto": "loud" })));
        assert_eq!(
            format!(
                "{} {} {}",
                s["radios"][0]["rates"]["pace"],
                devices(&s, "pace"),
                devices(&s, "aim")
            ),
            "30 0 0 120 50 0 170 0 0 0 0 0 0"
        );
        let (_, s) = once_of(&with_settings(
            json!({ "airtime_5g_auto": "balanced", "airtime_5g_pace": "5" }),
        ));
        assert_eq!(
            auto(&s),
            r#""balanced" 1 40.0 false true true true false true 0 317 50 50 0 159 0 317 50 50 0 159"#
        );
        // the band off: auto changes nothing and says nothing of shares
        let mut f = with_settings(json!({ "airtime_5g_auto": "balanced" }));
        f["bands"]["5g"] = json!(false);
        let (_, s) = once_of(&f);
        assert_eq!(
            format!(
                "{} {} {}",
                s["radios"][0]["on"],
                devices(&s, "pace"),
                devices(&s, "aim")
            ),
            "false 0 0 0 0 0 0 0 0 0 0 0 0"
        );
        assert_eq!(devices(&s, "weight"), "256 256 256 256 256 256");
    }

    /// A device with traffic waiting wants its share, though it took
    /// little of the last second.
    #[test]
    fn traffic_waiting_counts_among_the_auto_shares() {
        let mut f = with_settings(json!({ "airtime_5g_auto": "balanced" }));
        let (_, without) = once_of(&f);
        for step in f["steps"].as_array_mut().unwrap() {
            for ap in step["aps"].as_array_mut().unwrap() {
                for sta in ap["stations"].as_array_mut().unwrap() {
                    sta["backlog"] = json!(sta["mac"] == "aa:00:00:00:00:05");
                }
            }
        }
        let (_, with) = once_of(&f);
        let competing = |s: &Value| s["radios"][0]["competing"].clone();
        assert_eq!(
            (competing(&without), competing(&with)),
            (json!(1), json!(2))
        );
        assert_ne!(devices(&with, "aim"), devices(&without, "aim"));
    }

    #[test]
    fn a_driver_without_pacing() {
        let text = FIXTURE.replace("\"pace\"", "\"nopace\"");
        let (_, s) = once_of(&serde_json::from_str(&text).unwrap());
        assert_eq!(s["radios"][0]["pacing"], false);
        assert_eq!(devices(&s, "paced"), "false false true true false true");
        assert_eq!(devices(&s, "pace"), "0 0 0 0 0 0");
        assert_eq!(devices(&s, "weight"), "256 192 48 32 256 128");
    }

    /// The passes applied, as the service applies them: the ucode service's
    /// own pass (its writes logged, in the VM) answered this, byte for
    /// byte: weights, AQL limits, tries and pacing set, the band switched
    /// off (each given back) and on, and the release at the end.
    #[test]
    fn applying_writes_what_the_ucode_service_wrote() {
        let text = include_str!("testdata/trace.json");
        let f: Value = serde_json::from_str(text).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path().join("root"));
        for (path, content) in f["initial"].as_object().unwrap() {
            write(&root, path, content.as_str().unwrap());
        }
        let path = dir.path().join("trace.json");
        std::fs::write(&path, text).unwrap();
        let out = trace(&root, &path.to_string_lossy()).unwrap();
        assert_eq!(out, include_str!("testdata/trace.ucode.txt"));
        let v: Value = serde_json::from_str(&out).unwrap();
        let writes = v["writes"].as_array().unwrap();
        assert!(writes.iter().any(|w| {
            w[1].as_str()
                .is_some_and(|t| t.starts_with("limit 2 1500 2500"))
        }));
        // given back: the radio's own limits, from aql_txq_limit
        assert!(writes.iter().any(|w| w[1] == "limit 2 2500 5000\n"));
        assert!(writes.iter().any(|w| w[0] == "weight" && w[3] == 256));
    }

    #[test]
    fn once_without_a_file_or_with_a_bad_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut drv = Logged::new(Root::at(dir.path()));
        assert!(once(&dir.path().join("none").to_string_lossy(), &mut drv).is_err());
        let bad = dir.path().join("bad.json");
        std::fs::write(&bad, "{").unwrap();
        assert!(once(&bad.to_string_lossy(), &mut drv).is_err());
        std::fs::write(&bad, "[1]").unwrap();
        assert_eq!(once(&bad.to_string_lossy(), &mut drv).unwrap(), "null\n");
        std::fs::write(&bad, r#"{ "steps": [ { "t": 5 } ] }"#).unwrap();
        assert_eq!(
            once(&bad.to_string_lossy(), &mut drv).unwrap(),
            "{\n\t\"t\": 5,\n\t\"radios\": [\n\t]\n}\n"
        );
    }

    #[test]
    fn missing_hostapd_status_uses_a_sibling_on_the_same_radio() {
        for at in [0, 1] {
            let mut f = fixture();
            for step in f["steps"].as_array_mut().unwrap() {
                let aps = step["aps"].as_array_mut().unwrap();
                let missing = json!({"phy": aps[0]["phy"], "dev": "phy1-ap1",
                                     "freq": 0, "stations": []});
                aps.insert(at, missing);
            }
            assert_eq!(once_of(&f), once_of(&fixture()));
        }
    }

    #[test]
    fn a_minute_of_history() {
        let mut f = fixture();
        let step = f["steps"][0].clone();
        f["steps"] = (0..70)
            .map(|t| {
                let mut s = step.clone();
                s["t"] = json!(t);
                s
            })
            .collect();
        // (a radio's own list that isn't one: nobody)
        f["steps"][0]["aps"][0]["stations"] = json!("x");
        let (_, s) = once_of(&f);
        let history = s["radios"][0]["history"].as_array().unwrap();
        assert_eq!(history.len(), HISTORY);
    }

    fn any_json() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::Bool),
            any::<i64>().prop_map(|n| json!(n)),
            (-1e12_f64..1e12).prop_map(|f| json!(f)),
            "[a-z0-9:. -]{0,8}".prop_map(Value::String),
        ];
        leaf.prop_recursive(4, 40, 6, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
                prop::collection::btree_map(
                    prop_oneof![
                        Just("t".to_owned()),
                        Just("aps".to_owned()),
                        Just("stations".to_owned()),
                        Just("mac".to_owned()),
                        Just("rate".to_owned()),
                        Just("tx_packets".to_owned()),
                        Just("air_tx".to_owned()),
                        Just("attempts".to_owned()),
                        Just("pace".to_owned()),
                        Just("survey".to_owned()),
                        Just("iface".to_owned()),
                        Just("freq".to_owned()),
                        Just("phy".to_owned()),
                        Just("dev".to_owned()),
                        Just("weight".to_owned()),
                        Just("1".to_owned()),
                        Just("failed".to_owned()),
                        Just("time".to_owned()),
                        Just("busy".to_owned()),
                        Just("dozed".to_owned()),
                        Just("held".to_owned()),
                        Just("tx_bitrate".to_owned()),
                        Just("mcs".to_owned()),
                        Just("channel_width".to_owned())
                    ],
                    inner,
                    0..6,
                )
                .prop_map(|m| Value::Object(m.into_iter().collect())),
            ]
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        /// Whatever a fixture holds, the passes never panic (applying too).
        #[test]
        fn passes_never_panic(steps in prop::collection::vec(any_json(), 0..5), bands in any_json()) {
            let input = json!({ "bands": bands, "steps": steps, "settings": { "airtime_5g_auto": "balanced" } });
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("f.json");
            std::fs::write(&path, input.to_string()).unwrap();
            let root = Root::at(dir.path().join("root"));
            let _ = once(&path.to_string_lossy(), &mut Logged::new(root.clone()));
            let _ = trace(&root, &path.to_string_lossy());
            let mut a = Airtime::default();
            a.adopt(Some(&json!({ "radios": [ { "devices": steps } ] }).to_string()));
            a.release_all(&mut Logged::new(root));
        }
    }
}
