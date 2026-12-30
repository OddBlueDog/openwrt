"""Offline regressions for coverage, mutation and size checks in rust/check.sh."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

RUST = Path(__file__).resolve().parent


class SizeTest(unittest.TestCase):
    def check(self, package, size, *, fresh=False, missing=False):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            # A stale binary in the default location must never decide the check.
            stale = root / "target/aarch64-unknown-linux-musl/release" / package
            stale.parent.mkdir(parents=True)
            stale.write_bytes(b"x")
            actual = root / "custom target" / package
            actual.parent.mkdir()
            if not missing:
                with actual.open("wb") as output:
                    output.truncate(size)
            records = [
                {"reason": "compiler-artifact", "target": {"name": "lib"}, "executable": None},
                {"reason": "compiler-artifact", "target": {"name": package},
                 "executable": str(actual), "fresh": fresh},
                {"reason": "build-finished", "success": True},
            ]
            return subprocess.run([sys.executable, RUST / "check_size.py", package],
                                  input="".join(json.dumps(r) + "\n" for r in records),
                                  text=True, cwd=root, capture_output=True)

    def test_uses_cargos_executable_and_checks_every_byte_even_on_a_cache_hit(self):
        for package, limit in (("milkflintd", 8192), ("milkflint-dns", 700)):
            result = self.check(package, limit * 1024)
            self.assertEqual(result.returncode, 0, result)
            self.assertIn(f"{limit} KiB", result.stdout)
            result = self.check(package, limit * 1024 + 1, fresh=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(f"over the {limit} KiB budget by 1 byte", result.stderr)

    def test_missing_or_empty_executable_cannot_pass(self):
        for missing in (False, True):
            self.assertNotEqual(self.check("milkflintd", 0, missing=missing).returncode, 0)

    def test_a_path_from_an_incomplete_or_failed_build_is_not_a_pass(self):
        artifact = {"reason": "compiler-artifact", "target": {"name": "milkflintd"},
                    "executable": str(RUST / "check_size.py")}
        finished = {"reason": "build-finished", "success": True}
        for records in ([artifact], [artifact, dict(finished, success=False)], [finished]):
            result = subprocess.run([sys.executable, RUST / "check_size.py", "milkflintd"],
                                    input="".join(json.dumps(r) + "\n" for r in records),
                                    text=True, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("no successful build", result.stderr)

    def test_the_size_report_does_not_leave_its_debug_binary_in_the_release_directory(self):
        # Exercise the check script's ordering. Only the release build and the
        # size report modify the file in this temporary workspace.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "dns").mkdir()
            (root / "fuzz").mkdir()
            for name in ("check.sh", "check_size.py"):
                shutil.copyfile(RUST / name, root / name)
            (root / "test_checks.py").touch()  # Do not run this test recursively.
            for name in ("coverage", "docker", "dns/check.sh"):
                (root / name).write_text("#!/bin/sh\nexit 0\n")
                (root / name).chmod(0o755)
            (root / "cargo").write_text("""#!/bin/sh
case "$1" in
    bloat)
        echo debug >milkflintd
        exit "$REPORT_EXIT" ;;
    build)
        echo release >milkflintd
        echo '{"reason":"compiler-artifact","target":{"name":"milkflintd"},"executable":"milkflintd"}'
        echo '{"reason":"build-finished","success":true}' ;;
    +nightly) echo Done ;;
esac
""")
            (root / "cargo").chmod(0o755)
            for status in (0, 17):
                env = os.environ | {"PATH": directory + os.pathsep + os.environ["PATH"],
                                    "DEEP": "1", "REPORT_EXIT": str(status)}
                result = subprocess.run(["bash", "check.sh"], cwd=root, env=env, text=True, capture_output=True)
                self.assertEqual(result.returncode, status, result)
                self.assertEqual((root / "milkflintd").read_text(), "release\n")
                self.assertIn("budget 8192 KiB", result.stdout)


class CoverageTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        shutil.copyfile(RUST / "coverage", self.root / "coverage")
        for name in ("first", "second"):
            crate = self.root / "crates" / name
            (crate / "src").mkdir(parents=True)
            (crate / "Cargo.toml").touch()
            (crate / "src/lib.rs").write_text("fn f() {}\n" * 50 + "#[cfg(test)]\nmod tests;\n")

    def record(self, name, covered=50):
        path = self.root / "crates" / name / "src/lib.rs"
        # The last two lines are test code, unrun and excluded from the floor.
        lines = "".join(f"DA:{n},{int(n <= covered)}\n" for n in range(1, 53))
        return f"SF:{path}\n{lines}end_of_record\n"

    def check(self, report, *args):
        (self.root / "lcov").write_text(report)
        return subprocess.run([sys.executable, "coverage", "--lcov", "lcov", "--min", "98", *args],
                              cwd=self.root, text=True, capture_output=True)

    def test_whole_workspace_or_each_requested_package_must_be_present(self):
        report = self.record("first")
        self.assertEqual(self.check(report, "-p", "first").returncode, 0)
        for args in ([], ["-p", "first", "-p", "second"]):
            with self.subTest(args=args):
                result = self.check(report, *args)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("second", result.stderr)

    def test_per_crate_not_aggregate_and_exact_floor_is_enough(self):
        for covered in (48, 49):
            result = self.check(self.record("first") + self.record("second", covered))
            self.assertEqual(result.returncode == 0, covered == 49, result)

    def test_coverage_through_a_symlink_matches_the_workspace(self):
        alias = self.root / "alias"
        alias.symlink_to(self.root.resolve(), target_is_directory=True)
        report = self.record("first").replace(str(self.root), str(alias))
        self.assertEqual(self.check(report, "-p", "first").returncode, 0)

    def test_each_source_file_needs_a_complete_record(self):
        for broken in ("first", "second"):
            report = "".join(self.record(name).replace("end_of_record", "") if name == broken
                             else self.record(name) for name in ("first", "second"))
            result = self.check(report)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("incomplete", result.stderr)

    def test_every_form_of_test_only_code_is_left_out_and_nothing_else(self):
        ships = "fn ships() {}\n"
        for test_only in (
            '#[cfg(test)]\nmod tests;\n',
            '#[cfg(all(test, feature = "schema"))]\nmod tests {\n    fn f() {}\n}\n',
            '#[cfg(all(unix, any(a, b),\n    test))]\nfn f() {}\n',
            '#[cfg(test)]\nfn pair(from: &[u8; 2]) -> [u8; 2] {\n    *from\n}\n',
            '#[cfg(test)]\nmod tests {\n    const A: &[u8] = br#"a" {"#;\n}\n',
            '#[cfg(test)]\nmod tests {\n    const A: &CStr = cr"{\\";\n}\n',
            "#[cfg(test)]\nmod tests {\n    const A: [char; 3] = ['(', '[', '{'];\n}\n",
            '#[cfg(test)]\nfn f() { /* { */ } // {\n',
        ):
            with self.subTest(code=test_only):
                last = test_only.count("\n") + 2
                self.assertEqual(self.unrun(ships + test_only + ships), f"1 {last}")
        for may_ship in ('#[cfg(any(test, feature = "testing"))]\nmod testing {}\n',
                         '#[cfg(all(unix, not(test)))]\nfn f() {}\n', '#[cfg(all(any(test, a), b))]\nfn f() {}\n'):
            with self.subTest(code=may_ship):
                self.assertEqual(self.unrun(may_ship), "1-2")
        # a field: what follows its struct ships
        self.assertEqual(self.unrun("struct S {\n    #[cfg(test)]\n    seen: u32,\n}\n" + ships * 2), "1 5-6")

    def unrun(self, code):
        """The lines of `code` that count, none of them run."""
        path = self.root / "crates/first/src/lib.rs"
        path.write_text(code)
        lines = "".join(f"DA:{n},0\n" for n in range(1, code.count("\n") + 1))
        result = self.check(f"SF:{path}\n{lines}end_of_record\n", "-p", "first")
        return result.stdout.split("lib.rs: ")[1].splitlines()[0]

    def test_no_test_starts_before_the_containers_network_is_whole(self):
        log = self.root / "log"
        for name, script in {
            "docker": 'echo "docker $1" >>log\n[ "$1" != exec ] || { shift 2; exec "$@"; }\n',
            "ip": '[ "$*" != "$IP_REFUSES" ]\n',
            "cargo": "echo cargo >>log\n",
        }.items():
            (self.root / name).write_text("#!/bin/sh\n" + script)
            (self.root / name).chmod(0o755)
        for refused in ("", "link set veth0 name far"):
            with self.subTest(refused=refused):
                log.write_text("")
                env = os.environ | {"PATH": f"{self.root}{os.pathsep}{os.environ['PATH']}", "IP_REFUSES": refused}
                result = subprocess.run([sys.executable, "coverage", "--run"], cwd=self.root, env=env,
                                        text=True, capture_output=True)
                ran = [] if refused else ["cargo"]
                self.assertEqual(log.read_text().splitlines(), ["docker run", "docker exec", *ran, "docker rm"])
                self.assertEqual(result.returncode == 0, not refused, result)

    def test_bad_floor_or_test_only_mode_cannot_skip_the_check(self):
        for args in (["--min", "nan"], ["--run"]):
            self.assertEqual(self.check(self.record("first") + self.record("second"), *args).returncode, 2)


class MutationTest(unittest.TestCase):
    def check(self, status, caught, missed, timed_out=0):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            # Reuse of another crate's results after a tool failure must fail.
            reports = root / "output dir" / "mutants.out"
            reports.mkdir(parents=True)
            for name, count in (("caught", caught), ("missed", missed), ("timeout", timed_out)):
                (reports / f"{name}.txt").write_text("mutation\n" * count)
            cargo = root / "cargo"
            cargo.write_text(f"#!/bin/sh\nexit {status}\n")
            cargo.chmod(0o755)
            env = os.environ | {"PATH": directory + os.pathsep + os.environ["PATH"],
                                "CARGO_MUTANTS_OUTPUT": str(reports.parent)}
            return subprocess.run([RUST / "dns/check-mutations", "mfdns-wire"], cwd=root,
                                  env=env, capture_output=True, text=True)

    def test_tool_and_baseline_failures_even_with_a_previous_passing_report(self):
        for status in (1, 4, 70):
            self.assertEqual(self.check(status, 100, 0).returncode, status)
        self.assertNotEqual(self.check(0, 0, 0).returncode, 0)

    def test_survivors_and_timeouts_use_the_floor(self):
        self.assertEqual(self.check(0, 20, 0).returncode, 0)
        self.assertEqual(self.check(2, 17, 3).returncode, 0)
        self.assertEqual(self.check(3, 16, 3, timed_out=1).returncode, 0)
        self.assertNotEqual(self.check(2, 16, 4).returncode, 0)


if __name__ == "__main__":
    unittest.main()
