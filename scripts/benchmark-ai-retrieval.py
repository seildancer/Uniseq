"""Repeat the Rust synthetic measurements. No network or user data required."""
import argparse
import math
from pathlib import Path
import re
import statistics
import subprocess


CASES = [
    ("uniseq-backend", "large_workspace_has_bounded_and_chronological_evidence",
     ("cold: ", "timeline search: ")),
    ("uniseq-app", "local_cache_edit_cost",
     ("SQLite reopen + load ", "warm replace one ")),
    ("uniseq-app", "scopes_and_bounded_recall_survive_large_histories",
     ("disk read and FTS: ", "warm recall: ")),
]


def measure(package, test, labels, runs):
    samples = {label: [] for label in labels}
    for _ in range(runs):
        run = subprocess.run(
            ["cargo", "test", "--locked", "--quiet", "-p", package, "--lib", test,
             "--", "--include-ignored", "--nocapture"],
            cwd=Path(__file__).resolve().parents[1],
            check=True, stdout=subprocess.PIPE, encoding="utf-8",
        )
        for label in labels:
            match = re.search(re.escape(label) + r"([\d.]+)(ms|s|µs|ns)", run.stdout)
            if not match or "1 passed" not in run.stdout:
                raise RuntimeError(f"Missing timing for {test}: {label}")
            value, unit = match.groups()
            samples[label].append(float(value) * {"s": 1000, "ms": 1, "µs": .001, "ns": .000001}[unit])
    for label, values in samples.items():
        p95 = sorted(values)[math.ceil(.95 * runs) - 1]
        print(f"{label.strip(': '):25} {statistics.median(values):9.2f} {p95:9.2f}", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runs", type=int, default=20)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    print(f"Debug timings in ms ({args.runs} samples per case)")
    print(f"{'stage':25} {'median':>9} {'p95':>9}")
    for package, test, labels in CASES:
        measure(package, test, labels, args.runs)
