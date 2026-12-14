#![allow(
    clippy::indexing_slicing,
    clippy::panic_in_result_fn,
    reason = "test fixture assertions"
)]
use super::*;
use crate::priorities::{NFT, STATUS};
use milkflint_sys::{FakeClock, FakeRunner, Output};

#[tokio::test]
async fn failed_or_malformed_reads_are_distinct_from_no_cake() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    for (out, ok) in [
        (Output::ok("[]"), true),
        (Output::ok(r#"[{"dev":"lo","kind":"noqueue"}]"#), true),
        (Output::ok("garbage"), false),
        (Output::ok("[{}]"), false),
        (
            Output {
                code: Some(1),
                ..Output::ok("[]")
            },
            false,
        ),
        (
            Output {
                truncated: true,
                ..Output::ok("[]")
            },
            false,
        ),
    ] {
        let s = Sys {
            root: Root::at(dir.path()),
            runner: FakeRunner::new().answer("/sbin/tc", out),
            clock: FakeClock::new(0),
        };
        let reply = s.sqm_status().await;
        assert_eq!(reply["qdiscs_ok"], ok);
        assert_eq!(reply["qdiscs"], json!([]));
        assert_eq!(s.runner.seen().len(), 1);
    }
    Ok(())
}

#[tokio::test]
async fn independent_worker_counter_and_kernel_evidence() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::at(dir.path());
    for path in [
        "/sys/module/nf_conntrack/parameters",
        "/sys/module/sch_cake/parameters",
        "/var/run/milkflint",
    ] {
        std::fs::create_dir_all(root.path(path))?;
    }
    let flag = "/sys/module/nf_conntrack/parameters/dscp_learn";
    root.write_json(
        STATUS,
        &json!({"generation":"g", "classifier_state":"active","detector_state":"unavailable"}),
        0o600,
    )?;
    root.write_atomic(flag, b"Y\n", 0o600)?;
    root.write_atomic(
        "/sys/module/sch_cake/parameters/dscp_restore",
        b"0\n",
        0o600,
    )?;
    let table = "table inet mf_priorities { counter rule_2 { packets 0 bytes 0 } }";
    let s = Sys {
        root,
        runner: FakeRunner::new()
            .answer(NFT, Output::ok(table))
            .answer(NFT, Output::ok("table inet mf_priorities { }"))
            .answer(
                NFT,
                Output::ok("table inet mf_priorities { counter bad { packets 9 } }"),
            )
            .answer(
                NFT,
                Output {
                    truncated: true,
                    ..Output::ok(table)
                },
            )
            .answer(
                NFT,
                Output {
                    code: Some(1),
                    ..Output::ok(table)
                },
            ),
        clock: FakeClock::new(0),
    };
    let state = s.priority_status().await;
    assert_eq!(state["counters_ok"], true);
    assert_eq!(state["hits"], json!({"rule_2":0}));
    assert_eq!(state["dscp_learn"], true);
    assert_eq!(state["dscp_restore"], false);
    assert_eq!(state["detector_state"], "unavailable");
    assert_eq!(state["generation"], "g");
    s.root.write_atomic(flag, b"yes please", 0o600)?;
    for ok in [true, false, false, false, false] {
        let reply = s.priority_status().await;
        assert_eq!(reply["counters_ok"], ok);
        assert_eq!(reply["hits"], json!({}));
        assert!(reply["dscp_learn"].is_null());
    }
    assert_eq!(s.runner.seen().len(), 6);
    Ok(())
}

#[test]
fn classifier_replacement_invalidates_a_read_but_a_new_detector_report_does_not() {
    let active = json!({"generation":"a", "classifier_state":"active","total":0});
    assert!(same_installation(
        &active,
        &json!({"generation":"a", "classifier_state":"active","total":13})
    ));
    assert!(!same_installation(
        &active,
        &json!({"generation":"b", "classifier_state":"active"})
    ));
    assert!(!same_installation(
        &active,
        &json!({"generation":null, "classifier_state":"uncertain"})
    ));
    assert!(!same_installation(&active, &json!({})));
    assert!(same_installation(&json!({"total":1}), &json!({"total":2})));
}

#[tokio::test]
async fn missing_status_and_parameters_never_confirm_an_installation() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let s = Sys {
        root: Root::at(dir.path()),
        runner: FakeRunner::new(),
        clock: FakeClock::new(0),
    };
    let reply = s.priority_status().await;
    assert_eq!(reply["classifier_state"], "uncertain");
    assert_eq!(reply["counters_ok"], false);
    for key in ["dscp_learn", "dscp_restore"] {
        assert_eq!(reply.get(key), Some(&Value::Null));
    }
    Ok(())
}

#[derive(Debug)]
struct RacingRunner {
    root: Root,
    next_status: Value,
    output: Output,
}

impl Runner for RacingRunner {
    fn run(&self, _cmd: Cmd) -> impl Future<Output = std::io::Result<Output>> + Send {
        std::future::ready(
            self.root
                .write_json(STATUS, &self.next_status, 0o600)
                .map(|()| self.output.clone()),
        )
    }

    fn lines(&self, _cmd: Cmd) -> std::io::Result<milkflint_sys::Lines> {
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "test"))
    }

    fn raw_lines(&self, _cmd: Cmd) -> std::io::Result<milkflint_sys::RawLines> {
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "test"))
    }

    fn start(&self, _cmd: Cmd) -> std::io::Result<()> {
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "test"))
    }
}

#[tokio::test]
async fn mid_read_classifier_replacement_returns_newer_state_without_stale_counters()
-> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::at(dir.path());
    std::fs::create_dir_all(root.path("/var/run/milkflint"))?;
    root.write_json(
        STATUS,
        &json!({"generation": "g1", "classifier_state": "active"}),
        0o600,
    )?;
    let s = Sys {
        root: root.clone(),
        runner: RacingRunner {
            root,
            next_status: json!({"generation": "g2", "classifier_state": "active"}),
            output: Output::ok(
                "table inet mf_priorities { counter rule_0 { packets 42 bytes 8400 } }",
            ),
        },
        clock: FakeClock::new(0),
    };
    let reply = s.priority_status().await;
    assert_eq!(reply["generation"], "g2");
    assert_eq!(reply["classifier_state"], "active");
    assert_eq!(reply["counters_ok"], false);
    assert_eq!(reply["hits"], json!({}));
    assert_eq!(reply["bytes"], json!({}));
    Ok(())
}
