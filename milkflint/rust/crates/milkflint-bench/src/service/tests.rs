use super::*;
use std::time::Duration;

use milkflint_sys::{FakeClock, FakeRunner};
use milkflint_ubus::testing::Served;

use crate::links::tests::{lan, vm_like};
use crate::model::{
    HEARTBEAT, MAX_SDP, MEMBER_BYTES, MEMBER_METHODS, NOT_COORDINATOR, NOT_MEMBER, REPORT_BYTES,
    REQUEST, RUNNER, error,
};

/// Bytes that count up: tokens, codes and ids differ, and repeat each run.
#[derive(Debug, Default)]
struct Counting(Mutex<u8>);

impl Entropy for Counting {
    fn bytes(&self, n: usize) -> Option<Vec<u8>> {
        let mut c = self.0.lock().unwrap();
        Some(
            (0..n)
                .map(|_| {
                    *c = c.wrapping_add(1);
                    *c
                })
                .collect(),
        )
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    clock: FakeClock,
    runner: FakeRunner,
    served: Served,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("tmp")).unwrap();
        // up for 5000 s
        let clock = FakeClock::new(1_700_000_000);
        clock.advance(Duration::from_secs(5000));
        let runner = FakeRunner::new();
        let env = Env {
            host: Host::new(Root::at(dir.path()), runner.clone(), clock.clone()),
            entropy: Arc::new(Counting::default()),
            net: Arc::new(vm_like()),
        };
        let served = Served::new(objects_with(env)).await.unwrap();
        Self {
            dir,
            clock,
            runner,
            served,
        }
    }

    async fn call(&self, object: &str, method: &str, args: Value) -> Value {
        self.served.call(object, method, args).await.unwrap()
    }

    /// A member's call, through its session.
    async fn member(&self, sid: &str, method: &str, args: Value) -> Value {
        let mut a = args;
        uv::set(a.as_object_mut().unwrap(), "ubus_rpc_session", json!(sid));
        self.call("milkflint.bench.member", method, a).await
    }

    fn root(&self) -> Root {
        Root::at(self.dir.path())
    }

    fn read(&self, path: &str) -> Option<String> {
        self.root().read(path).unwrap()
    }

    fn started(&self) -> Vec<String> {
        self.runner.seen().iter().map(Cmd::display).collect()
    }

    fn later(&self, ms: f64) {
        self.clock.advance(Duration::from_secs_f64(ms / 1000.0));
    }
}

const SID: &str = "0123456789abcdef0123456789abcdef";
const SID2: &str = "fedcba9876543210fedcba9876543210";

#[tokio::test]
async fn a_member_joins_and_joins_again() {
    let f = Fixture::new().await;
    let b = f
        .call(
            "milkflint.bench",
            "create",
            json!({ "name": "Lab", "replace": true }),
        )
        .await;
    let token = b["bench"]["token"].as_str().unwrap().to_owned();
    assert_eq!(b["bench"]["name"], "Lab");
    assert_eq!(b["bench"]["members"], json!([]));

    // the CGI's checks, then the session it made
    let ok = f
        .call("milkflint.bench.join", "check", json!({ "token": token }))
        .await;
    assert_eq!(ok, json!({ "methods": MEMBER_METHODS, "timeout": 60 }));
    let wrong = f
        .call("milkflint.bench.join", "check", json!({ "token": "nope" }))
        .await;
    assert_eq!(wrong, json!({ "error": "invalid token" }));
    let joined = f
        .call(
            "milkflint.bench.join",
            "commit",
            json!({ "token": token, "sid": SID, "ip": "192.168.1.2", "ua": "UA", "platform": "Mac" }),
        )
        .await;
    assert_eq!(joined["member"], "m1");
    assert_eq!(joined["name"], "Mac");
    let key = joined["key"].as_str().unwrap().to_owned();
    assert_eq!(key.len(), 16);
    // the member again with its key: the same member, its old session ended
    let again = f
        .call(
            "milkflint.bench.join",
            "commit",
            json!({ "member": "m1", "key": key, "sid": SID2, "ip": "192.168.1.2" }),
        )
        .await;
    assert_eq!(again["member"], "m1");
    assert_eq!(
        f.started(),
        [format!("/usr/libexec/milkflint/bench-sessions {SID}")]
    );
    assert_eq!(
        f.member(SID, "sync", json!({})).await,
        json!({ "error": NOT_MEMBER })
    );
    assert_eq!(
        f.member(SID2, "sync", json!({})).await,
        json!({ "now": 5_000_000.0 })
    );
}

/// A bench with one member (`m1`, "Mac", session `SID`).
async fn one_member() -> Fixture {
    let f = Fixture::new().await;
    let b = f
        .call("milkflint.bench", "create", json!({ "name": "Lab" }))
        .await;
    let token = b["bench"]["token"].clone();
    let joined = f
        .call(
            "milkflint.bench.join",
            "commit",
            json!({ "token": token, "sid": SID, "ip": "192.168.1.2", "platform": "Mac" }),
        )
        .await;
    assert_eq!(joined["member"], "m1");
    f
}

#[tokio::test]
async fn a_run_from_its_start_to_the_bench_closing() {
    let f = one_member().await;
    // only the coordinator starts a run
    let plan = json!({ "schedule": { "name": "t", "dry": true, "options": { "endpoint": "dev" },
        "phases": [{ "kind": "idle", "start": 0, "dur": 3000, "roles": {} }] } });
    assert_eq!(
        f.member(SID, "start", plan.clone()).await,
        json!({ "error": NOT_COORDINATOR })
    );
    assert_eq!(
        f.call("milkflint.bench", "coordinate", json!({ "member": "m1" }))
            .await["bench"]["coordinator"],
        "m1"
    );
    let run = f.member(SID, "start", plan.clone()).await;
    let id = run["run"].as_str().unwrap().to_owned();
    assert_eq!(run["t0"], 5_004_000);
    assert_eq!(
        f.started().last().unwrap(),
        "/usr/libexec/milkflint/bench-runner"
    );
    let req: Value = serde_json::from_str(&f.read(REQUEST).unwrap()).unwrap();
    assert_eq!(
        (req["id"].as_str(), &req["t0"], &req["end"]),
        (Some(id.as_str()), &json!(5_004_000), &json!(5_007_000))
    );
    assert_eq!(req["members"], json!([{ "id": "m1", "ip": "192.168.1.2" }]));
    assert_eq!(f.read(HEARTBEAT).as_deref(), Some("5000000"));
    let meta: Value =
        serde_json::from_str(&f.read(&format!("{RUNS}/{id}/meta.json")).unwrap()).unwrap();
    assert_eq!(meta["members"][0]["link"]["kind"], "wired");
    assert_eq!(
        f.member(SID, "start", plan).await,
        json!({ "error": "a run is on" })
    );

    // a member stops it: the runner's stop file
    f.later(1000.0);
    assert_eq!(
        f.member(SID, "stop", json!({})).await,
        json!({ "stopping": true })
    );
    // stopped once more, under another name: the first counts
    let _ = f.member(SID, "rename", json!({ "name": "Mini" })).await;
    let again = f.member(SID, "stop", json!({})).await;
    assert_eq!(again, json!({ "stopping": true }));
    assert_eq!(
        f.read(&format!("{RUNS}/{id}/stop")).as_deref(),
        Some("stopped by Mac")
    );
    std::fs::write(
        f.dir
            .path()
            .join(format!("tmp/milkflint-bench/runs/{id}/end.json")),
        r#"{"reason":"stopped by Mac","at":5001000.5}"#,
    )
    .unwrap();
    let runs = f.call("milkflint.bench", "runs", json!({})).await;
    assert_eq!(runs["runs"][0]["ended"], "stopped by Mac");
    assert_eq!(runs["runs"][0]["dry"], true);

    // it leaves; the bench closes
    assert_eq!(
        f.member(SID, "leave", json!({})).await,
        json!({ "left": true })
    );
    assert_eq!(
        f.started().last().unwrap(),
        &format!("/usr/libexec/milkflint/bench-sessions {SID}")
    );
    assert_eq!(
        f.call("milkflint.bench", "close", json!({})).await,
        json!({ "closed": true })
    );
    assert_eq!(
        f.call("milkflint.bench", "status", json!({})).await["bench"],
        Value::Null
    );
    assert_eq!(f.read(STATE), None);
}

#[tokio::test]
async fn wrong_codes_disable_the_code() {
    let f = Fixture::new().await;
    let b = f
        .call("milkflint.bench", "create", json!({ "name": "Lab" }))
        .await;
    let code = b["bench"]["code"].as_str().unwrap().to_owned();
    // typed as people type it: lower case, a space
    let typed = format!("{} {}", &code[..4], &code[4..]).to_lowercase();
    assert_eq!(
        f.call("milkflint.bench.join", "check", json!({ "code": typed }))
            .await["timeout"],
        60
    );
    for i in 1..10 {
        let r = f
            .call(
                "milkflint.bench.join",
                "check",
                json!({ "code": "AAAAAAAA" }),
            )
            .await;
        assert_eq!(r, json!({ "error": "invalid code" }), "{i}");
    }
    let r = f
        .call(
            "milkflint.bench.join",
            "check",
            json!({ "code": "AAAAAAAA" }),
        )
        .await;
    assert_eq!(r, json!({ "error": "code disabled" }));
    let r = f
        .call("milkflint.bench.join", "check", json!({ "code": code }))
        .await;
    assert_eq!(r, json!({ "error": "code disabled" }));
    // a new code forgives them
    let rotated = f.call("milkflint.bench", "rotate", json!({})).await;
    let code = rotated["bench"]["code"].as_str().unwrap().to_owned();
    assert_eq!(
        f.call("milkflint.bench.join", "check", json!({ "code": code }))
            .await["timeout"],
        60
    );
    // and the bench, read again from its file, is the same
    let state: Value = serde_json::from_str(&f.read(STATE).unwrap()).unwrap();
    assert_eq!(state["code"], json!(code));
}

#[tokio::test]
async fn a_stored_runs_pages() {
    let f = Fixture::new().await;
    let dir = f.dir.path().join("tmp/milkflint-bench/runs/0a1b2c3d4e5f");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("meta.json"), r#"{"id":"0a1b2c3d4e5f","bench_name":"Lab","created_wall":5,"schedule":{"name":"p","length":3000},"members":[{"name":"Mac"}]}"#).unwrap();
    std::fs::write(dir.join("router.jsonl"), "{\"t\":1}\n{\"t\":2}\n{\"t\":3").unwrap();
    let page = f
        .call(
            "milkflint.bench",
            "run_get",
            json!({ "run": "0a1b2c3d4e5f", "part": "router", "from": 0 }),
        )
        .await;
    // whole lines, as the file has them; the page is the whole file
    assert_eq!(
        page,
        json!({ "lines": ["{\"t\":1}", "{\"t\":2}", "{\"t\":3"], "next": null })
    );
    let rest = f
        .call(
            "milkflint.bench",
            "run_get",
            json!({ "run": "0a1b2c3d4e5f", "part": "router", "from": 8 }),
        )
        .await;
    assert_eq!(rest["lines"], json!(["{\"t\":2}", "{\"t\":3"]));
    let bad = f
        .call(
            "milkflint.bench",
            "run_get",
            json!({ "run": "../../etc", "part": "router" }),
        )
        .await;
    assert!(bad["error"].is_string(), "{bad}");
    assert_eq!(
        f.call(
            "milkflint.bench",
            "run_delete",
            json!({ "run": "0a1b2c3d4e5f" })
        )
        .await["deleted"],
        true
    );
    assert!(!dir.exists());
}

/// A bench with a coordinator (`m1`, "Mac", session `SID`) and `m2`
/// ("Phone", `SID2`, on Wi-Fi).
async fn two_members() -> Fixture {
    let f = one_member().await;
    let token = f.admin("coordinate", json!({ "member": "m1" })).await["bench"]["token"].clone();
    let joined = f
        .join(json!({ "token": token, "sid": SID2, "ip": "192.168.1.110", "name": "Phone" }))
        .await;
    assert_eq!(joined["member"], "m2");
    f
}

/// A plan of one phase in which the two members measure each other.
fn plan() -> Value {
    json!({ "schedule": { "name": "t", "phases": [
        { "kind": "d2d", "start": 0, "dur": 10_000, "pair": ["m1", "m2"] }
    ] } })
}

impl Fixture {
    async fn admin(&self, method: &str, args: Value) -> Value {
        self.call("milkflint.bench", method, args).await
    }

    async fn join(&self, args: Value) -> Value {
        self.call("milkflint.bench.join", "commit", args).await
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.dir.path().join(path.trim_start_matches('/'));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// The coordinator starts [`plan`]; the run's folder.
    async fn started_run(&self) -> String {
        let run = self.member(SID, "start", plan()).await;
        let dir = format!("{RUNS}/{}", run["run"].as_str().unwrap());
        self.write(&format!("{dir}/runner.pid"), "77\n");
        self.write("/proc/77/cmdline", RUNNER);
        dir
    }
}

#[tokio::test]
async fn what_the_admin_may_not() {
    let f = Fixture::new().await;
    for method in ["rotate", "coordinate"] {
        let r = f.admin(method, json!({})).await;
        assert_eq!(r, error("no bench is open"), "{method}");
    }
    assert_eq!(
        f.admin("close", json!({})).await,
        json!({ "closed": false })
    );
    assert_eq!(
        f.call("milkflint.bench.join", "check", json!({ "code": "x" }))
            .await,
        error("no bench is open")
    );
    assert_eq!(
        f.admin("create", json!({ "name": "\u{7}" })).await,
        error("invalid name")
    );
    assert_eq!(
        f.admin("create", json!({})).await["bench"]["name"],
        "Test bench"
    );
    assert_eq!(
        f.admin("create", json!({ "name": "x" })).await,
        error("a bench is open")
    );
    for member in ["m1", "../m1"] {
        let r = f.admin("coordinate", json!({ "member": member })).await;
        assert_eq!(r, error("no such member"));
    }
    for (run, why) in [("0a1b2c3d4e5f", "no such run"), ("..", "no such run")] {
        assert_eq!(f.admin("run_get", json!({ "run": run })).await, error(why));
        assert_eq!(
            f.admin("run_delete", json!({ "run": run })).await,
            error(why)
        );
    }
}

#[tokio::test]
async fn no_method_answers_someone_else() {
    let f = two_members().await;
    for method in MEMBER_METHODS {
        assert_eq!(
            f.member("f".repeat(32).as_str(), method, json!({})).await,
            error(NOT_MEMBER),
            "{method}"
        );
    }
    for method in ["start", "handoff", "kick"] {
        assert_eq!(
            f.member(SID2, method, json!({})).await,
            error(NOT_COORDINATOR),
            "{method}"
        );
    }
}

#[tokio::test]
async fn joins_refused() {
    let f = one_member().await;
    let token = f.admin("status", json!({})).await["bench"]["token"].clone();
    let ip = "192.168.1.2";
    for (args, why) in [
        (
            json!({ "token": token, "sid": "x", "ip": ip }),
            "invalid session",
        ),
        (
            json!({ "token": token, "sid": SID2, "ip": "1.2" }),
            "invalid address",
        ),
        (
            json!({ "token": token, "sid": SID2, "ip": ip, "name": "" }),
            "invalid name",
        ),
        (json!({ "sid": SID2, "ip": ip }), "no credentials"),
        (
            json!({ "code": "0", "sid": SID2, "ip": ip }),
            "invalid code",
        ),
        (
            json!({ "member": "m1", "key": "0", "sid": SID2, "ip": ip }),
            NOT_MEMBER,
        ),
        (
            json!({ "member": "m7", "key": "0", "sid": SID2, "ip": ip }),
            NOT_MEMBER,
        ),
    ] {
        assert_eq!(f.join(args).await, error(why), "{why}");
    }
    assert_eq!(
        f.call(
            "milkflint.bench.join",
            "check",
            json!({ "token": token, "platform": " " })
        )
        .await,
        error("invalid platform")
    );
    // a wrong code at the commit isn't counted again
    let b = f.admin("status", json!({})).await["bench"].clone();
    assert_eq!(b["code_disabled"], false);
    // names: the lease's, else its number's; 12 members at most
    f.write("/tmp/dhcp.leases", "1 aa 192.168.1.50 laptop 01\n");
    for i in 2..=12 {
        let sid = format!("{i:032x}");
        let r = f
            .join(json!({ "token": token, "sid": sid, "ip": format!("192.168.1.{}", 48 + i) }))
            .await;
        let name = if i == 2 {
            "laptop".to_owned()
        } else {
            format!("Device {i}")
        };
        assert_eq!(r["name"], json!(name));
    }
    assert_eq!(
        f.join(json!({ "token": token, "sid": SID2, "ip": ip }))
            .await,
        error("the bench is full")
    );
    // a member that joins again keeps its place, with its new browser
    let key = f.state()["members"]["m1"]["key"].clone();
    let again = json!({ "member": "m1", "key": key, "sid": SID2, "ip": ip, "ua": "New" });
    assert_eq!(f.join(again).await["member"], "m1");
    assert_eq!(f.state()["members"]["m1"]["ua"], "New");
}

#[tokio::test]
async fn a_poll_says_and_shows() {
    let f = two_members().await;
    f.write(
        "/etc/config/sqm",
        "config queue\n\toption enabled '0'\n\toption interface 'eth0'\n\nconfig queue\n\toption enabled '1'\n\toption interface 'eth1'\n\toption download '900000'\n\tlist upload '1'\n",
    );
    let mine = json!({ "visible": false, "clock_us": 20_000_000, "phase": 3, "note": "busy", "live": { "r": 5 } });
    let p = f.member(SID, "poll", mine).await;
    assert_eq!((&p["me"], &p["run"]), (&json!("m1"), &Value::Null));
    assert_eq!(p["bench"]["code_disabled"], false);
    assert_eq!(
        p["bench"]["shaper"],
        json!({ "interface": "eth1", "down_kbit": 900_000, "up_kbit": null, "qdisc": null })
    );
    let me = &p["members"][0];
    assert_eq!(
        (
            &me["visible"],
            &me["clock_us"],
            &me["phase"],
            &me["note"],
            &me["live"]
        ),
        (
            &json!(false),
            &json!(10_000_000),
            &json!(3),
            &json!("busy"),
            &json!({ "r": 5 })
        )
    );
    lan(&f.root());
    f.later(5001.0);
    // what makes no sense changes nothing; the code is the coordinator's
    let odd = json!({ "clock_us": -1, "phase": 40, "note": "a\nb" });
    let p = f.member(SID2, "poll", odd).await;
    let me = &p["members"][1];
    assert_eq!(
        (
            &me["clock_us"],
            &me["phase"],
            &me["note"],
            &me["link"]["ssid"]
        ),
        (
            &Value::Null,
            &json!(-1),
            &Value::Null,
            &json!("milkflint-vm")
        )
    );
    assert_eq!(
        (&p["bench"]["token"], &p["bench"]["code_disabled"]),
        (&Value::Null, &Value::Null)
    );
    // saved every 10 s
    assert_eq!(f.state()["members"]["m1"]["note"], Value::Null);
    f.later(10_001.0);
    let _ = f.member(SID2, "poll", json!({})).await;
    assert_eq!(f.state()["members"]["m1"]["note"], "busy");
    f.later(10_001.0);
    let _ = f.admin("status", json!({})).await;
    assert_eq!(f.state()["coordinator_seen"], json!(5_025_003.0));

    // during a run: its schedule once, the files' figures, the heartbeat
    let dir = f.started_run().await;
    f.later(4500.0);
    f.write(&format!("{dir}/live.json"), "{\"t\":1}");
    let p = f.member(SID, "poll", json!({})).await;
    assert_eq!(p["run"]["schedule"]["name"], "t");
    assert_eq!(
        p["run"]["live"],
        json!({ "router": { "t": 1 }, "probes": null })
    );
    assert_eq!(f.read(HEARTBEAT).as_deref(), Some("5029503"));
    let p = f
        .member(SID, "poll", json!({ "run": p["run"]["id"] }))
        .await;
    assert_eq!(p["run"].get("schedule"), None);
}

impl Fixture {
    /// The bench as saved.
    fn state(&self) -> Value {
        serde_json::from_str(&self.read(STATE).unwrap()).unwrap()
    }
}

#[tokio::test]
async fn names() {
    let f = two_members().await;
    for (sid, args, reply) in [
        (
            SID2,
            json!({ "name": " Tablet " }),
            json!({ "name": "Tablet" }),
        ),
        (
            SID2,
            json!({ "member": "m1", "name": "x" }),
            error(NOT_COORDINATOR),
        ),
        (
            SID,
            json!({ "member": "m2", "name": "TV" }),
            json!({ "name": "TV" }),
        ),
        (
            SID,
            json!({ "member": "m9", "name": "TV" }),
            error("no such member"),
        ),
        (SID, json!({ "name": "" }), error("invalid name")),
    ] {
        assert_eq!(f.member(sid, "rename", args).await, reply);
    }
    assert_eq!(f.state()["members"]["m2"]["name"], "TV");
}

#[tokio::test]
async fn the_coordinators_place_and_members_taken_off() {
    let f = two_members().await;
    for (method, member) in [("handoff", "m9"), ("kick", "m9"), ("kick", "m1")] {
        let r = f.member(SID, method, json!({ "member": member })).await;
        assert_eq!(r, error("no such member"), "{method} {member}");
    }
    let r = f.member(SID, "handoff", json!({ "member": "m2" })).await;
    assert_eq!(r, json!({ "coordinator": "m2" }));
    let r = f.member(SID2, "kick", json!({ "member": "m1" })).await;
    assert_eq!(r, json!({ "kicked": "m1" }));
    assert_eq!(f.started(), [format!("{SESSIONS} {SID}")]);
    // another leaves: it stays; the coordinator leaves: nobody is
    let again = json!({ "token": f.state()["token"], "sid": SID, "ip": "192.168.1.2" });
    assert_eq!(f.join(again).await["member"], "m3");
    assert_eq!(f.member(SID, "leave", json!({})).await["left"], true);
    assert_eq!(f.state()["coordinator"], "m2");
    let _ = f.member(SID2, "leave", json!({})).await;
    assert_eq!(f.state()["coordinator"], Value::Null);
}

#[tokio::test]
async fn results_sent_in_order_and_once() {
    let f = two_members().await;
    let send = async |run: &Value, seq: i64, records: Value| {
        let args = json!({ "run": run, "seq": seq, "records": records });
        f.member(SID2, "report", args).await
    };
    assert_eq!(
        send(&json!("0a1b2c3d4e5f"), 0, json!([])).await,
        error("not the current run")
    );
    let dir = f.started_run().await;
    let run = json!(dir.rsplit('/').next().unwrap());
    assert_eq!(send(&run, -1, json!([])).await, error("invalid report"));
    let long = json!(["x".repeat(REPORT_BYTES)]);
    assert_eq!(send(&run, 0, long).await, error("the report is too long"));
    assert_eq!(send(&run, 0, json!([1])).await, json!({ "stored": true }));
    assert_eq!(send(&run, 0, json!([1])).await, json!({ "stored": false }));
    let file = format!("{dir}/m-m2.jsonl");
    assert_eq!(
        f.read(&file).as_deref(),
        Some("{ \"m\": \"m2\", \"seq\": 0, \"records\": [ 1 ] }\n")
    );
    let page = f
        .member(SID, "run_get", json!({ "run": run, "part": "m-m2" }))
        .await;
    assert_eq!(page["lines"][0], json!(f.read(&file).unwrap().trim_end()));
    f.write(&file, &"x".repeat(usize::try_from(MEMBER_BYTES).unwrap()));
    assert_eq!(
        send(&run, 1, json!([])).await,
        error("this member has sent all a run can hold")
    );
    std::fs::remove_dir_all(f.dir.path().join(&dir[1..])).unwrap();
    assert_eq!(send(&run, 1, json!([])).await, error("the run is gone"));
    // ended long ago
    f.later(80_000.0);
    assert_eq!(send(&run, 1, json!([])).await["error"], "the run is gone");
    f.later(COLLECT_MS_AND_MORE);
    assert_eq!(send(&run, 1, json!([])).await, error("not the current run"));
}

const COLLECT_MS_AND_MORE: f64 = 31_000.0;

#[tokio::test]
async fn a_page_opened_again_during_a_run_goes_on_with_its_results() {
    let f = two_members().await;
    let dir = f.started_run().await;
    let run = json!(dir.rsplit('/').next().unwrap());
    let send = async |sid: &str, seq: &Value, what: &str| {
        let args = json!({ "run": run, "seq": seq, "records": [what] });
        f.member(sid, "report", args).await
    };
    // what a page does with a run it doesn't know: it takes the schedule,
    // and its results' first number
    let first = async |sid: &str| {
        let r = f.member(sid, "poll", json!({ "run": "" })).await["run"].clone();
        assert!(r["schedule"].is_object());
        r["next_seq"].clone()
    };
    let key = f.state()["members"]["m2"]["key"].clone();
    let mut at = first(SID2).await;
    assert_eq!(at, 0);
    for what in ["a", "b"] {
        assert_eq!(send(SID2, &at, what).await, json!({ "stored": true }));
        at = uv::plus_one(&at);
    }
    // the page is loaded again: the same member, another session
    let sid = "a".repeat(32);
    let again = json!({ "member": "m2", "key": key, "sid": sid, "ip": "192.168.1.110" });
    assert_eq!(f.join(again).await["member"], "m2");
    let at = first(&sid).await;
    // what the old page still had on its way is nobody's
    assert_eq!(send(SID2, &at, "late").await, error(NOT_MEMBER));
    assert_eq!(send(&sid, &at, "c").await, json!({ "stored": true }));
    let kept = os::tests::lines_of(&f.root(), &format!("{dir}/m-m2.jsonl"));
    let kept: Vec<_> = kept.iter().map(|l| (&l["seq"], &l["records"][0])).collect();
    assert_eq!(
        kept,
        [
            (&json!(0), &json!("a")),
            (&json!(1), &json!("b")),
            (&json!(2), &json!("c"))
        ]
    );
    // a poll that knows the run isn't told again, nor is one after it
    let known = f.member(&sid, "poll", json!({ "run": run })).await;
    assert_eq!(known["run"]["next_seq"], Value::Null);
}

#[tokio::test]
async fn signals_between_paired_members() {
    let f = two_members().await;
    let signal = async |to: &str, pair: &str, kind: &str, sdp: Value| {
        let mut args = json!({ "to": to, "pair": pair, "kind": kind });
        if !sdp.is_null() {
            args["sdp"] = sdp;
        }
        f.member(SID, "signal", args).await
    };
    let none = Value::Null;
    for to in ["m1", "m9"] {
        assert_eq!(
            signal(to, "p", "bye", none.clone()).await,
            error("no such member")
        );
    }
    assert_eq!(
        signal("m2", "P", "bye", none.clone()).await,
        error("invalid signal")
    );
    assert_eq!(
        signal("m2", "p", "hi", none.clone()).await,
        error("invalid signal")
    );
    let long = json!("x".repeat(MAX_SDP + 1));
    assert_eq!(signal("m2", "p", "offer", long).await, error("invalid sdp"));
    assert_eq!(
        signal("m2", "p", "bye", none.clone()).await,
        error("not paired in this run")
    );
    let _ = f.started_run().await;
    assert_eq!(
        signal("m2", "p", "offer", json!("s")).await,
        json!({ "sent": 1 })
    );
    assert_eq!(
        signal("m2", "p", "bye", none.clone()).await,
        json!({ "sent": 2 })
    );
    let p = f.member(SID2, "poll", json!({ "signals": 0 })).await;
    assert_eq!(
        p["signals"][0],
        json!({ "n": 1, "from": "m1", "pair": "p", "kind": "offer", "sdp": "s" })
    );
    // the first is known: it goes
    let p = f.member(SID2, "poll", json!({ "signals": 1 })).await;
    assert_eq!(uv::list(&p["signals"]).len(), 1);
    // full: too many bytes, then too many signals
    let big = json!("x".repeat(MAX_SDP));
    for _ in 0..8 {
        assert!(signal("m2", "p", "offer", big.clone()).await["sent"].is_number());
    }
    let full = error("the member's mailbox is full");
    assert_eq!(signal("m2", "p", "offer", big).await, full);
    for _ in 0..23 {
        assert!(signal("m2", "p", "bye", none.clone()).await["sent"].is_number());
    }
    assert_eq!(signal("m2", "p", "bye", none.clone()).await, full);
}

#[tokio::test]
async fn a_run_that_doesnt_go_as_planned() {
    let f = two_members().await;
    assert_eq!(
        f.member(SID, "stop", json!({})).await,
        json!({ "stopping": false })
    );
    assert_eq!(
        f.member(SID, "start", json!({})).await,
        error("invalid schedule")
    );
    let ended = async || {
        let runs = f.member(SID, "runs", json!({})).await["runs"].clone();
        uv::at(&runs, 0)["ended"].clone()
    };
    // the recorder is killed
    let dir = f.started_run().await;
    let id = json!(dir.rsplit('/').next().unwrap());
    assert_eq!(ended().await, Value::Null);
    assert_eq!(
        f.admin("run_delete", json!({ "run": id })).await,
        error("the run is still going")
    );
    f.write("/proc/77/cmdline", "/bin/sh");
    assert_eq!(ended().await, "the router stopped recording unexpectedly");
    let r = f
        .admin("run_get", json!({ "run": id, "part": "meta" }))
        .await;
    assert_eq!(
        (&r["state"], &r["end"]["at"]),
        (&json!("collecting"), &json!(5_000_000.0))
    );
    assert_eq!(
        f.admin("run_delete", json!({ "run": id })).await,
        json!({ "deleted": true })
    );
    assert_eq!(f.member(SID, "poll", json!({})).await["run"], Value::Null);
    // it never starts
    let _ = f.member(SID, "start", plan()).await;
    f.later(10_001.0);
    assert_eq!(ended().await, "the router's recorder didn't start");
    // it goes on for ever
    f.later(1.0);
    let dir = f.started_run().await;
    f.later(74_001.0);
    assert_eq!(ended().await, "the run went past its end");
    let end: Value = serde_json::from_str(&f.read(&format!("{dir}/end.json")).unwrap()).unwrap();
    assert_eq!(end["reason"], "the run went past its end");
    // the recorder says how it ended, but not when
    f.later(1.0);
    let dir = f.started_run().await;
    f.write(&format!("{dir}/end.json"), "{\"reason\":\"completed\"}");
    assert_eq!(ended().await, "completed");
    assert_eq!(f.state()["run"]["ended"]["at"], json!(5_084_004.0));
    // the bench closes during one: the recorder is told
    let dir = f.started_run().await;
    let _ = f.admin("create", json!({ "replace": true })).await;
    assert_eq!(
        f.read(&format!("{dir}/stop")).as_deref(),
        Some("a new bench opened")
    );
    assert_eq!(
        f.started().last().unwrap(),
        &format!("{SESSIONS} {SID} {SID2}")
    );
    // its stored runs aren't this bench's
    let token = f.admin("status", json!({})).await["bench"]["token"].clone();
    let _ = f
        .join(json!({ "token": token, "sid": SID, "ip": "192.168.1.2" }))
        .await;
    assert_eq!(
        f.member(SID, "runs", json!({})).await,
        json!({ "runs": [] })
    );
    let run = json!({ "run": dir.rsplit('/').next().unwrap(), "part": "meta" });
    assert_eq!(
        f.member(SID, "run_get", run.clone()).await,
        error("no such run")
    );
    assert_eq!(f.admin("run_get", run).await["state"], "done");
}

#[tokio::test]
async fn a_recorder_that_ends_while_its_looked_for_says_how() {
    let f = two_members().await;
    let dir = f.started_run().await;
    // a pipe instead of its command line: whoever looks waits here until the
    // recorder has written how the run ended, and is gone
    let cmdline = f.root().path("/proc/77/cmdline");
    std::fs::remove_file(&cmdline).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&cmdline).status();
    assert!(made.unwrap().success());
    let root = f.root();
    let recorder = std::thread::spawn(move || {
        let mut looked_for = std::fs::OpenOptions::new()
            .write(true)
            .open(cmdline)
            .unwrap();
        let end = json!({ "reason": "completed", "at": 5_000_000.5 });
        os::save_json(&root, &format!("{dir}/end.json"), &end);
        std::io::Write::write_all(&mut looked_for, b"/bin/sh").unwrap();
    });
    let runs = f.member(SID, "runs", json!({})).await;
    recorder.join().unwrap();
    assert_eq!(runs["runs"][0]["ended"], "completed");
}

#[tokio::test]
async fn who_and_what_is_left_alone_goes() {
    // the member long gone, not the coordinator
    let f = two_members().await;
    f.later(AWAY_MS + 1.0);
    let b = f.admin("status", json!({})).await["bench"].clone();
    assert_eq!(uv::list(&b["members"]).len(), 1);
    assert_eq!(b["members"][0]["id"], "m1");
    assert_eq!(f.started(), [format!("{SESSIONS} {SID2}")]);
    // the bench nobody looks after
    f.later(IDLE_MS + 1.0);
    assert_eq!(f.admin("status", json!({})).await["bench"], Value::Null);
    // the bench open for hours, looked after
    let _ = f.admin("create", json!({})).await;
    for _ in 0..8 {
        f.later(IDLE_MS);
        assert!(f.admin("status", json!({})).await["bench"].is_object());
    }
    f.later(1.0);
    assert_eq!(f.admin("status", json!({})).await["bench"], Value::Null);
}

#[tokio::test]
async fn the_newest_runs_are_kept() {
    let f = two_members().await;
    let id = |i: usize| format!("{i:012x}");
    // the newest by the router's own time: the date is set back before each
    for i in 0..7 {
        let day = 9 - i;
        let meta = json!({ "id": id(i), "created": i, "created_wall": day }).to_string();
        f.write(&format!("{RUNS}/{}/meta.json", id(i)), &meta);
    }
    f.write(&format!("{RUNS}/not a run/meta.json"), "{}");
    // nobody can see a run whose description didn't fit in /tmp
    let unseen = format!("{RUNS}/{}", id(99));
    f.write(&format!("{unseen}/router.jsonl"), "x");
    let run = f.member(SID, "start", plan()).await["run"].clone();
    assert!(!f.root().exists(&unseen));
    let left: Vec<Value> = uv::list(&f.admin("runs", json!({})).await["runs"])
        .iter()
        .map(|r| r["id"].clone())
        .collect();
    assert_eq!(
        left,
        [
            run,
            json!(id(6)),
            json!(id(5)),
            json!(id(4)),
            json!(id(3)),
            json!(id(2))
        ]
    );
    for (args, why) in [
        (
            json!({ "run": id(6), "part": "router", "from": -1 }),
            "invalid cursor",
        ),
        (json!({ "run": id(6), "part": "../x" }), "invalid part"),
    ] {
        assert_eq!(f.admin("run_get", args).await, error(why));
    }
    // a part it hasn't
    assert_eq!(
        f.admin("run_get", json!({ "run": id(6), "part": "dns" }))
            .await,
        json!({ "lines": [], "next": null })
    );
}

#[tokio::test]
async fn a_run_keeps_what_it_was_measured_against() {
    let f = two_members().await;
    for (path, text) in [
        (
            "/etc/config/milkflint",
            "config dns 'dns'\n\toption mode 'encrypted'\n",
        ),
        (
            "/etc/config/sqm",
            "config queue\n\toption interface 'eth1'\n\toption enabled '1'\n\toption download '5'\n",
        ),
        (
            "/etc/config/firewall",
            "config defaults\n\toption flow_offloading '1'\n",
        ),
        (
            "/etc/config/wireless",
            "config wifi-device 'radio0'\n\toption band '5g'\n\toption channel '36'\n",
        ),
        (
            "/etc/config/banip",
            "config banip 'global'\n\toption ban_enabled '1'\n\toption ban_feed 'cinsscore debl'\n",
        ),
        (
            "/etc/openwrt_release",
            "DISTRIB_ID='MilkFlint'\nDISTRIB_DESCRIPTION='MilkFlint 1.0'\n",
        ),
        ("/tmp/sysinfo/model", "GL.iNet GL-MT6000\n"),
    ] {
        f.write(path, text);
    }
    let dir = f.started_run().await;
    let settings = async || {
        let meta: Value =
            serde_json::from_str(&f.read(&format!("{dir}/meta.json")).unwrap()).unwrap();
        meta["settings"].clone()
    };
    let s = settings().await;
    assert_eq!(
        s,
        json!({
            "sqm": [{ "interface": "eth1", "enabled": "1", "download": 5, "upload": 0, "qdisc": null,
                "script": null, "use_mq": null, "linklayer": null, "overhead": null }],
            "firewall": { "flow_offloading": "1", "flow_offloading_hw": null, "flow_offloading_bridge": null },
            "wifi": [{ "radio": "radio0", "band": "5g", "channel": "36", "htmode": null, "disabled": null }],
            "dns": "encrypted", "banip": { "enabled": "1", "feeds": ["cinsscore", "debl"] },
            "firmware": "MilkFlint 1.0", "model": "GL.iNet GL-MT6000",
        })
    );
    // banIP's feeds as a list, or none
    for (feeds, read) in [
        ("\tlist ban_feed 'debl'\n", json!(["debl"])),
        ("", json!([])),
    ] {
        f.write(
            "/etc/config/banip",
            &format!("config banip 'global'\n\toption ban_enabled '0'\n{feeds}"),
        );
        let bench = Bench::new(f.env());
        assert_eq!(bench.ctx().settings()["banip"]["feeds"], read);
    }
}

/// No random bytes to be had.
#[derive(Debug)]
struct Dry;

impl Entropy for Dry {
    fn bytes(&self, _n: usize) -> Option<Vec<u8>> {
        None
    }
}

impl Fixture {
    async fn restart(&mut self) {
        self.served = Served::new(objects_with(self.env())).await.unwrap();
    }

    /// Another process's bench, on the same files.
    fn env(&self) -> Env<FakeRunner> {
        Env {
            host: Host::new(self.root(), self.runner.clone(), self.clock.clone()),
            entropy: Arc::new(Dry),
            net: Arc::new(vm_like()),
        }
    }
}

#[tokio::test]
async fn a_restart_between_saves_remembers_reports_already_on_disk() {
    let mut f = two_members().await;
    let dir = f.started_run().await;
    let run = dir.rsplit('/').next().unwrap();
    let report = |seq, what: &str| json!({ "run": run, "seq": seq, "records": [what] });
    // Enough to put the latest report beyond the first page.
    for seq in 0..10 {
        let args = report(seq, &"x".repeat(REPORT_BYTES - 128));
        assert_eq!(
            f.member(SID2, "report", args).await,
            json!({ "stored": true })
        );
    }
    let last = report(10, "sent just before restart");
    assert_eq!(f.member(SID2, "report", last.clone()).await["stored"], true);
    assert!(f.state()["run"]["seq"]["m2"].is_null());
    f.restart().await;

    // A freshly opened page can continue, and one that missed the last
    // acknowledgement can retry without storing those records twice.
    for (sid, next) in [(SID, 0), (SID2, 11)] {
        let poll = f.member(sid, "poll", json!({ "run": "" })).await;
        assert_eq!(poll["run"]["next_seq"], next, "{poll}");
    }
    assert_eq!(f.member(SID2, "report", last).await["stored"], false);
    assert_eq!(
        f.member(SID2, "report", report(11, "next")).await["stored"],
        true
    );
    let kept = os::tests::lines_of(&f.root(), &format!("{dir}/m-m2.jsonl"));
    assert_eq!(kept.len(), 12);
    assert_eq!(kept[11]["records"], json!(["next"]));
}

#[tokio::test]
async fn recovery_keeps_the_newer_sequence_and_only_credits_the_right_member() {
    let f = Fixture::new().await;
    let id = "123456789abc";
    let path = |member| format!("{RUNS}/{id}/m-m{member}.jsonl");
    f.write(&path(1), "{\"m\":\"m1\",\"seq\":3}\n");
    f.write(
        &path(2),
        "{\"m\":\"m2\",\"seq\":4}\n{\"m\":\"m1\",\"seq\":99}\ninvalid\n",
    );
    // A directory where a report should have been must be left alone.
    f.write(&format!("{}/other", path(3)), "kept");
    let mut saved = json!({"run": {"id": id, "seq": {"m1": 7, "m2": 1}}});
    runs::recover_reports(&f.root(), saved.as_object_mut().unwrap());
    assert_eq!(saved["run"]["seq"], json!({"m1": 7, "m2": 4}));
    assert_eq!(f.root().read_or_empty(format!("{}/other", path(3))), "kept");
}

#[tokio::test]
async fn recovery_without_a_current_run_leaves_its_files_alone() {
    let f = Fixture::new().await;
    let path = format!("{RUNS}/old/m-m1.jsonl");
    f.write(&path, "incomplete");
    for mut saved in [json!({}), json!({"run": {"id": "old"}})] {
        let before = saved.clone();
        runs::recover_reports(&f.root(), saved.as_object_mut().unwrap());
        assert_eq!(saved, before);
        assert_eq!(f.root().read_or_empty(&path), "incomplete");
    }
}

#[tokio::test]
async fn a_retry_after_an_interrupted_write_starts_on_its_own_line() {
    let mut f = two_members().await;
    let dir = f.started_run().await;
    let run = dir.rsplit('/').next().unwrap();
    let report = |seq| json!({ "run": run, "seq": seq, "records": [seq] });
    let path = |member| format!("{dir}/m-m{member}.jsonl");
    assert_eq!(f.member(SID, "report", report(0)).await["stored"], true);
    let saved = f.root().read_or_empty(path(1));
    // One member lost the end of its second report, another the end
    // of its very first one. Neither has been acknowledged.
    f.write(
        &path(1),
        &format!("{saved}{{\"m\":\"m1\",\"seq\":1,\"records\":["),
    );
    f.write(&path(2), "{\"m\":\"m2\",\"seq\":0");
    f.restart().await;
    assert_eq!(f.member(SID, "report", report(0)).await["stored"], false);
    assert_eq!(f.member(SID, "report", report(1)).await["stored"], true);
    assert_eq!(f.member(SID2, "report", report(0)).await["stored"], true);
    let rows = |m| os::tests::lines_of(&f.root(), &path(m));
    assert_eq!(rows(1).len(), 2);
    assert_eq!(rows(1)[1]["records"], json!([1]));
    assert_eq!(rows(2)[0]["records"], json!([0]));
}

#[tokio::test]
async fn an_interrupted_write_takes_nothing_else_out_of_a_long_file() {
    let mut f = two_members().await;
    let dir = f.started_run().await;
    let run = dir.rsplit('/').next().unwrap();
    let report = |seq| {
        let most = "x".repeat(REPORT_BYTES - 128);
        json!({ "run": run, "seq": seq, "records": [most] })
    };
    let path = format!("{dir}/m-m1.jsonl");
    for seq in 0..4 {
        assert_eq!(f.member(SID, "report", report(seq)).await["stored"], true);
    }
    // only the end of a file this long is read: the last whole report, and
    // one as long that stops just before its line's end
    let saved = f.root().read_or_empty(&path);
    assert!(saved.len() > 3 * REPORT_BYTES);
    let next = saved.lines().last().unwrap().replace(":3,", ":4,");
    f.write(&path, &format!("{saved}{next}"));
    f.restart().await;
    assert_eq!(f.root().read_or_empty(&path), saved);
    let poll = f.member(SID, "poll", json!({ "run": "" })).await;
    assert_eq!(poll["run"]["next_seq"], 4, "{poll}");
    assert_eq!(f.member(SID, "report", report(4)).await["stored"], true);
    let kept = os::tests::lines_of(&f.root(), &path);
    let seqs: Vec<&Value> = kept.iter().map(|row| &row["seq"]).collect();
    assert_eq!(seqs, [0, 1, 2, 3, 4]);
}

#[tokio::test]
async fn signals_get_through_after_the_bench_starts_again_during_a_run() {
    let mut f = two_members().await;
    let _ = f.started_run().await;
    let signal = json!({ "to": "m2", "pair": "p", "kind": "bye" });
    let mut last = 0;
    for _ in 0..3 {
        last = uv::int_of(&f.member(SID, "signal", signal.clone()).await["sent"]).unwrap();
    }
    let known = json!({ "signals": last });
    assert_eq!(
        f.member(SID2, "poll", known.clone()).await["signals"],
        json!([])
    );
    // its process ends before those numbers were saved: another serves it
    f.restart().await;
    let sent = f.member(SID, "signal", signal).await["sent"].clone();
    let got = f.member(SID2, "poll", known).await["signals"].clone();
    assert_eq!(
        (uv::list(&got).len(), &got[0]["n"]),
        (1, &sent),
        "{sent} after {last}"
    );
}

#[tokio::test]
async fn the_bench_outlives_its_process_and_needs_random_bytes() {
    use std::os::unix::fs::PermissionsExt as _;
    let f = two_members().await;
    let run = f.started_run().await;
    for dir in [DIR, RUNS, &run] {
        let meta = std::fs::metadata(f.root().path(dir)).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o700, "{dir}");
    }
    let bench = Bench::new(f.env());
    assert_eq!(bench.ctx().status()["bench"]["name"], "Lab");
    assert!(bench.ctx().rotate().is_err());
    assert!(bench.ctx().create(&json!({ "replace": true })).is_err());
    // on the router itself
    let names: Vec<String> = objects().iter().map(|o| o.name().to_owned()).collect();
    assert_eq!(
        names,
        [
            "milkflint.bench",
            "milkflint.bench.member",
            "milkflint.bench.join"
        ]
    );
}
