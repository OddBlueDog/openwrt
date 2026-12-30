"""Check the binary Cargo reported, including cached and custom-target builds."""
import json
from pathlib import Path
import sys


LIMIT_KIB = {"milkflintd": 8 * 1024, "milkflint-dns": 700}


def check(name, messages):
    # Both check.sh scripts use pipefail. Require the build to finish even
    # when a partial message stream already named an executable.
    binaries = set()
    finished = False
    for line in messages:
        record = json.loads(line)
        if record.get("reason") == "build-finished":
            finished = record.get("success") is True
        if (record.get("reason") == "compiler-artifact" and record.get("executable")
                and record["target"]["name"] == name):
            binaries.add(Path(record["executable"]))
    if not finished or len(binaries) != 1:
        sys.exit(f"error: no successful build of a single {name} executable")
    binary = binaries.pop()
    if not binary.is_file() or not (size := binary.stat().st_size):
        sys.exit(f"error: missing or empty executable {binary}")
    limit_kib = LIMIT_KIB[name]
    print(f"    {name} {size // 1024} KiB ({size} bytes), budget {limit_kib} KiB")
    over = size - limit_kib * 1024
    if over > 0:
        unit = "byte" if over == 1 else "bytes"
        sys.exit(f"error: {name} is over the {limit_kib} KiB budget by {over} {unit}")


if __name__ == "__main__":
    check(sys.argv[1], sys.stdin)
