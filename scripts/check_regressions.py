import argparse
import csv
import json
import math
from collections import defaultdict
from pathlib import Path

REQUIRED = ("total", "elapsed_ms")
OPTIONAL = ("shell", "events", "later_shell_calls", "model_requests", "retries", "repeated_lookups", "cost_usd", "lost_diagnostics")
ROUTES = {"status", "diff", "find", "files", "read", "logs", "search", "check", "test", "navigation"}


def number(row, name):
    if row.get(name) in (None, "") and name in OPTIONAL:
        return None
    value = float(row[name])
    if not math.isfinite(value) or value < 0:
        raise ValueError(f"invalid {name}")
    return value


def pair_rows(rows):
    pairs = defaultdict(dict)
    for row in rows:
        key = (row["family"], row["task"], row["repeat"])
        arm = row["arm"]
        if not all(key) or arm not in ("baseline", "ye") or arm in pairs[key]:
            raise ValueError(f"invalid or duplicate attempt {key} {arm}")
        if not row["verdict"].strip():
            raise ValueError("invalid verdict")
        pairs[key][arm] = {k: number(row, k) for k in REQUIRED + OPTIONAL}
        pairs[key][arm]["passed"] = row["verdict"] == "pass"
    if not pairs or any(len(pair) != 2 for pair in pairs.values()):
        raise ValueError("expected nonempty matched baseline and ye attempts")
    return pairs


def summarize(pairs, tolerance):
    result = {"pairs": len(pairs)}
    for arm in ("baseline", "ye"):
        rows = [p[arm] for p in pairs]
        passed = sum(r["passed"] for r in rows)
        totals = {}
        for name in REQUIRED + OPTIONAL:
            values = [row[name] for row in rows]
            totals[name] = None if None in values else sum(values)
        result[arm] = {
            "passes": passed,
            "accuracy": passed / len(rows),
            "per_pass": {k: v / passed if v is not None and passed else None for k, v in totals.items()},
        }
    base, ye = result["baseline"], result["ye"]
    errors = []
    result["lost_passes"] = sum(p["baseline"]["passed"] and not p["ye"]["passed"] for p in pairs)
    if not base["passes"] or not ye["passes"] or result["lost_passes"]:
        errors.append("accuracy")
    if any((p["ye"]["lost_diagnostics"] or 0) > 0 for p in pairs):
        errors.append("lost_diagnostics")
    for key in REQUIRED + ("cost_usd",):
        a, b = base["per_pass"][key], ye["per_pass"][key]
        if a is not None and b is not None and b > a * (1 + tolerance):
            errors.append(key)
    result["regressions"] = errors
    return result


def evaluate(rows, tolerance=0.1):
    pairs = pair_rows(rows)
    groups = defaultdict(list)
    for (family, _, _), pair in pairs.items():
        groups[family].append(pair)
    report = summarize(list(pairs.values()), tolerance)
    report["lost_cases"] = [
        dict(family=family, task=task, repeat=repeat)
        for (family, task, repeat), pair in pairs.items()
        if pair["baseline"]["passed"] and not pair["ye"]["passed"]
    ]
    report["families"] = {}
    native = []
    for family, group in sorted(groups.items()):
        summary = summarize(group, tolerance)
        report["families"][family] = summary
        if len(group) < 3 or family not in ROUTES:
            continue
        for metric in summary["regressions"]:
            if metric in ("accuracy", "lost_diagnostics"):
                native.append(family)
                break
            losses = sum(p["ye"][metric] > p["baseline"][metric] * (1 + tolerance) for p in group)
            if losses * 3 >= len(group) * 2:
                native.append(family)
                break
    report["policy"] = {"version": 1, "native": native}
    return report


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("attempts", type=Path)
    parser.add_argument("--policy", type=Path, help="Write an opt-in policy for YE_ROUTE_POLICY")
    parser.add_argument("--tolerance", type=float, default=0.1)
    args = parser.parse_args()
    if not 0 <= args.tolerance <= 1:
        parser.error("tolerance must be a fraction from zero to one")
    with args.attempts.open(encoding="utf-8-sig", newline="") as stream:
        report = evaluate(csv.DictReader(stream), args.tolerance)
    if args.policy:
        if args.policy.resolve() == args.attempts.resolve():
            parser.error("policy output must differ from attempts")
        args.policy.write_text(json.dumps(report["policy"]) + "\n", encoding="utf-8")
    print(json.dumps(report, indent=2, allow_nan=False))
    return int(bool(report["regressions"] or any(s["regressions"] for s in report["families"].values())))


if __name__ == "__main__":
    raise SystemExit(main())
