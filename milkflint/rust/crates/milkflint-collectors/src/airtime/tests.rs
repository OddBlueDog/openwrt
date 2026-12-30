//! What the airtime tests share, and the command line's own.

use super::driver::{Air, Driver, Given, Iface, Station};
use super::num::Num;
use super::*;
use proptest::prelude::*;
use serde_json::{Value, json};

/// A [`Driver`] for a test that applies: files read under a root, every
/// write and weight logged (not made), nothing asked of nl80211.
#[derive(Debug)]
pub(super) struct Logged {
    pub(super) root: Root,
    pub(super) log: Vec<Value>,
}

impl Logged {
    /// Files under `root`.
    pub(super) const fn new(root: Root) -> Self {
        Self {
            root,
            log: Vec::new(),
        }
    }
}

impl Driver for Logged {
    fn stations(&mut self, _dev: &str) -> Option<Vec<Station>> {
        Some(Vec::new())
    }

    fn survey(&mut self, _dev: &str, _freq: Num) -> Option<Air> {
        None
    }

    fn interface(&mut self, _dev: &str) -> Option<Iface> {
        None
    }

    fn set_weight(&mut self, dev: &str, mac: &str, weight: Num) {
        self.log
            .push(json!(["weight", dev, mac, weight.to_value()]));
    }

    fn read(&mut self, path: &str) -> Option<String> {
        self.root.read(path).ok().flatten()
    }

    fn write(&mut self, path: &str, text: &str) -> bool {
        // (as the ucode harness's stand-in for `open(path, 'w')`)
        let ok = self.root.path(path).is_file();
        if ok {
            self.log.push(json!([path, text]));
        }
        ok
    }
}

pub(super) fn write(root: &Root, path: &str, text: &str) {
    let at = root.path(path);
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, text).unwrap();
}

/// The values at a field of every device of the first radio, as
/// jsonfilter prints them (airtime.sh's checks).
pub(super) fn devices(state: &Value, field: &str) -> String {
    state["radios"][0]["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d[field].to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Stations the test sets, files under a root, what was asked logged.
#[derive(Debug)]
pub(super) struct Fake {
    pub(super) files: Logged,
    pub(super) stations: Vec<Station>,
    pub(super) dump_failed: bool,
    pub(super) refuse: Option<String>,
    pub(super) asked: usize,
    pub(super) weights: Vec<(String, String, Num)>,
}

impl Fake {
    pub(super) fn new(root: &Root) -> Self {
        Self {
            files: Logged::new(root.clone()),
            stations: Vec::new(),
            dump_failed: false,
            refuse: None,
            asked: 0,
            weights: Vec::new(),
        }
    }
}

impl Driver for Fake {
    fn stations(&mut self, _dev: &str) -> Option<Vec<Station>> {
        self.asked += 1;
        (!self.dump_failed).then(|| self.stations.clone())
    }

    fn survey(&mut self, _dev: &str, _freq: Num) -> Option<Air> {
        self.asked += 1;
        Some(Air {
            time: Num::Int(100),
            busy: Num::Int(10),
            tx: Num::Null,
            noise: json!(-95),
        })
    }

    fn interface(&mut self, _dev: &str) -> Option<Iface> {
        self.asked += 1;
        Some(Iface {
            channel_width: json!(3),
            center_freq1: Num::Int(5210),
        })
    }

    fn set_weight(&mut self, dev: &str, mac: &str, weight: Num) {
        self.weights.push((dev.to_owned(), mac.to_owned(), weight));
    }

    fn read(&mut self, path: &str) -> Option<String> {
        self.files.read(path)
    }

    fn write(&mut self, path: &str, text: &str) -> bool {
        if self
            .refuse
            .as_deref()
            .is_some_and(|prefix| text.starts_with(prefix))
        {
            return false;
        }
        let ok = self.files.write(path, text);
        if ok {
            std::fs::write(self.files.root.path(path), text).unwrap();
        }
        ok
    }
}

pub(super) fn station(mac: &str, rate: f64, packets: i64, weight: Option<i64>) -> Station {
    Station::from_json(&json!({
        "mac": mac, "signal": -60, "rate": rate, "rx_rate": rate,
        "tx_packets": packets, "tx_retries": 0, "tx_failed": 0, "tx_bytes": packets * 1500,
        "rx_bytes": 0, "air_tx": packets * 100, "air_rx": 0, "weight": weight,
    }))
    .tap_given()
}

trait TapGiven {
    fn tap_given(self) -> Self;
}

impl TapGiven for Station {
    // a station dump gives the driver's files nothing: they're read
    fn tap_given(mut self) -> Self {
        self.given = Given::default();
        self
    }
}

#[test]
fn once_from_the_command_line() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("f.json");
    std::fs::write(&file, r#"{ "steps": [ { "t": 5 } ] }"#).unwrap();
    let file = file.into_os_string();
    let run = |args: &[OsString]| {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = once_main(args, &mut out, &mut err);
        let text = |b| String::from_utf8(b).unwrap();
        (code, text(out), text(err))
    };
    let (code, out, err) = run(&["once".into(), file]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert_eq!(out, "{\n\t\"t\": 5,\n\t\"radios\": [\n\t]\n}\n");
    assert_eq!(
        run(&["once".into()]),
        (
            Some(254),
            String::new(),
            "airtime: once: no file given\n".into()
        )
    );
    let missing = run(&["once".into(), "/none/f.json".into()]);
    assert_eq!(missing.0, Some(254));
    assert!(
        missing.2.starts_with("airtime: /none/f.json: "),
        "{missing:?}"
    );
    // anything else is the service
    assert_eq!(run(&[]).0, None);
    assert_eq!(run(&["twice".into()]).0, None);
}

pub(super) fn any_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(|n| json!(n)),
        any::<f64>()
            .prop_filter("finite", |f| f.is_finite())
            .prop_map(|f| json!(f)),
        "[0-9a-z. +-]{0,8}".prop_map(Value::String),
    ];
    leaf.prop_recursive(3, 24, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            prop::collection::btree_map("[a-z0-9_]{1,24}", inner, 0..6)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}
