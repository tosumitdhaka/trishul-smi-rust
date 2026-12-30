"""Runner-side typed summary. Never display arbitrary workload text or links."""

import json
import math
import sys
from pathlib import Path

METRICS = ("native_wall_ns", "native_cpu_ns", "whole_wall_ns", "peak_rss_bytes")
CASES = [
    f"{panel}-{mode}"
    for panel in (
        "cold-small",
        "cold-medium",
        "warm-medium",
        "offline-medium",
        "ifmib-real",
    )
    for mode in ("strict", "permissive")
]
GATES = {"pass", "descriptive", "hold_noise", "material_hold", "inconclusive"}


def render(d):
    status = d.get("status")
    if status not in {"HOLD", "FAIL", "PASS", "DESCRIPTIVE"}:
        return "HOLD: No verified terminal status."
    lines = [
        f"**Benchmark: {status}**. See the run artifact for immutable references, raw receipts and limitations."
    ]
    if status == "HOLD":
        lines.append("No performance conclusion. Do not rerun to obtain a pass.")
    panels = d.get("panels", {})
    if not isinstance(panels, dict):
        return "\n".join(lines)
    rows = []
    for case in CASES:
        for metric in METRICS:
            try:
                record = panels[case]["metrics"][metric]
                gate = record["gate"]
                numbers = [*record["arm_medians"], *record["C_over_sqrt_A0A1"]]
                if (
                    gate not in GATES
                    or len(numbers) != 6
                    or any(
                        type(x) not in (int, float)
                        or not math.isfinite(x)
                        or not 0 < x < 1e20
                        for x in numbers
                    )
                ):
                    continue
                a, b, c, r, lo, hi = numbers
                rows.append(
                    f"| {case} | {metric} | {a:.1f} | {b:.1f} | {c:.1f} | {r:.4f} [{lo:.4f}, {hi:.4f}] | {gate} |"
                )
            except (KeyError, IndexError, TypeError, ValueError, OverflowError):
                continue
    if rows:
        lines.extend(
            [
                "",
                "| Case | Metric | A0 | A1 | Candidate | Paired ratio [95% interval] | Gate |",
                "|---|---|---:|---:|---:|---:|---|",
                *rows,
            ]
        )
    return "\n".join(lines)


if __name__ == "__main__":
    try:
        p = Path(sys.argv[1]) / "summary.json"
        with p.open("rb") as f:
            b = f.read((2 << 20) + 1)
        if len(b) > 2 << 20:
            raise ValueError("too large")
        print(render(json.loads(b)))
    except (
        TypeError,
        IndexError,
        KeyError,
        AttributeError,
        OverflowError,
        OSError,
        ValueError,
    ):
        print("HOLD: No verified terminal receipt; no performance conclusion.")
