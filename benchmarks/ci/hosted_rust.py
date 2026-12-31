"""Orchestrate one disposable hosted VM; setup failures are evidence, not green runs."""

import argparse
import hashlib
import json
import os
import re
import shutil
import signal
import stat
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ARCH = "x86_64-unknown-linux-gnu"
RUST = "1.88.0"
REPO = "tosumitdhaka/trishul-smi-rust"
USER = {"A": "trici-a", "B": "trici-b", "M": "trici-measure"}
PANELS = [
    {
        "case": f"{case}-{mode}",
        "kind": "descriptive" if case == "ifmib-real" else "primary",
        "reps": (512 if case == "cold-small" else 32 if case == "ifmib-real" else 64),
        "smoke": (case, mode)
        in [("cold-small", "strict"), ("offline-medium", "permissive")],
    }
    for case in [
        "cold-small",
        "cold-medium",
        "warm-medium",
        "offline-medium",
        "ifmib-real",
    ]
    for mode in ["strict", "permissive"]
]
SENTINEL = "sentinel-warm-permissive"
EXPORT = {
    "summary.md": 1 << 20,
    "summary.json": 2 << 20,
    "rows.csv": 2 << 20,
    "events.jsonl": 32 << 20,
    "build-receipt.json": 8192,
    "tsmi": 64 << 20,
    "trishul_ci_probe": 64 << 20,
}


class Hold(Exception):
    pass


class Invalid(Exception):
    pass


def check(ok, reason):
    if not ok:
        raise Hold(reason)


def cmd(*args, **kwargs):
    return subprocess.run(
        list(map(str, args)), check=True, stdin=subprocess.DEVNULL, **kwargs
    )


def sha(path):
    with Path(path).open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def read_bounded(root, relative):
    """Open each path component without following a symlink; no special files."""
    parts = Path(relative).parts
    check(
        parts
        and all(
            re.fullmatch("[a-zA-Z0-9_.-]+", s) and s not in (".", "..") for s in parts
        ),
        "unsafe file path",
    )
    maxsize = EXPORT[parts[-1]]
    fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        for part in parts[:-1]:
            nxt = os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
            os.close(fd)
            fd = nxt
        f = os.open(parts[-1], os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW, dir_fd=fd)
        with os.fdopen(f, "rb") as data:
            st = os.fstat(f)
            check(
                stat.S_ISREG(st.st_mode)
                and st.st_nlink == 1
                and 0 < st.st_size <= maxsize,
                "invalid receipt size/type",
            )
            b = data.read(maxsize + 1)
            check(len(b) == st.st_size, "receipt changed")
            return b
    finally:
        os.close(fd)


def take(user, s, wd, relative):
    # Read as the restricted producer, not as root; no candidate text is logged.
    return cmd(
        "sudo",
        "-n",
        "-u",
        user,
        "/usr/bin/python3",
        "-I",
        s / "trusted/hosted_rust.py",
        "export",
        wd,
        relative,
        capture_output=True,
        timeout=30,
    ).stdout


def cpus():
    seen = {}
    for i in sorted(os.sched_getaffinity(0)):
        p = Path(f"/sys/devices/system/cpu/cpu{i}/topology")
        k = (
            (p / "physical_package_id").read_text().strip(),
            (p / "core_id").read_text().strip(),
        )
        seen.setdefault(k, i)
    check(len(seen) >= 2, "two observable distinct CPU cores required")
    return ",".join(str(i) for i in list(seen.values())[:2])


def settled(unit):
    state = subprocess.run(
        ["sudo", "-n", "systemctl", "show", "--property=LoadState,ActiveState", unit],
        check=False,
        capture_output=True,
        timeout=10,
    )
    fields = set(state.stdout.splitlines())
    return state.returncode in (0, 4) and bool(
        fields
        & {b"ActiveState=inactive", b"ActiveState=failed", b"LoadState=not-found"}
    )


def settle(unit):
    """Return True if already settled; never export when this cannot be proven."""
    try:
        if settled(unit):
            return True
        subprocess.run(
            ["sudo", "-n", "systemctl", "stop", unit],
            check=False,
            timeout=15,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        if not settled(unit):
            raise RuntimeError("service stop not verified; files not exported")
        return False
    except (OSError, Hold, subprocess.SubprocessError) as e:
        raise RuntimeError("service status unavailable; files not exported") from e


def service(s, arm, work, slots, duration, argv, token):
    user = USER[arm]
    unit = f"trishul-bench-{token}-{arm.lower()}"
    properties = [
        f"User={user}",
        f"Group={user}",
        f"WorkingDirectory={work}",
        f"ReadWritePaths={work}",
        f"AllowedCPUs={slots}",
        "CPUAccounting=yes",
        "CPUQuota=200%",
        "MemoryAccounting=yes",
        "MemoryMax=8G",
        "MemorySwapMax=0",
        "TasksMax=128",
        "PrivateNetwork=yes",
        "PrivateTmp=yes",
        "PrivateDevices=yes",
        "NoNewPrivileges=yes",
        "CapabilityBoundingSet=",
        "AmbientCapabilities=",
        "ProtectSystem=strict",
        "ProtectHome=yes",
        "ProtectProc=invisible",
        "ProtectControlGroups=yes",
        "ProtectKernelTunables=yes",
        "ProtectKernelModules=yes",
        "RestrictNamespaces=yes",
        "RestrictSUIDSGID=yes",
        "RestrictRealtime=yes",
        "LockPersonality=yes",
        "TemporaryFileSystem=/run:ro",
        "RestrictAddressFamilies=AF_UNIX",
        "KillMode=control-group",
        "TimeoutStartSec=30s",
        "TimeoutStopSec=5s",
        f"RuntimeMaxSec={duration}s",
        "UMask=0077",
    ]
    args = (
        [
            "sudo",
            "-n",
            "systemd-run",
            "--quiet",
            "--wait",
            "--collect",
            "--pipe",
            "--unit",
            unit,
        ]
        + [f"--property={p}" for p in properties]
        + [
            "--",
            "/usr/bin/env",
            "-i",
            f"PATH={s}/toolchain/bin:/usr/bin:/bin",
            f"HOME={work}",
            "LANG=C.UTF-8",
            "LC_ALL=C",
            "TZ=UTC",
            "RAYON_NUM_THREADS=1",
            "/usr/bin/python3",
            "-I",
            *map(str, argv),
        ]
    )
    # Output of arbitrary package/build code is never forwarded to Actions commands or shared off-VM.
    try:
        rc = subprocess.run(
            args,
            check=False,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=duration + 30,
        ).returncode
    except (subprocess.TimeoutExpired, Hold):
        settle(unit)
        raise Hold("isolated service expired")
    if rc and not settle(unit):
        # A transport error is not a candidate oracle failure.
        raise Hold("abnormal service transport; stopped before export")
    return rc


def collect_receipts(s, wd, out):
    received = set()
    for n in ("events.jsonl", "rows.csv", "summary.json", "summary.md"):
        try:
            b = take(USER["M"], s, wd, "result/" + n)
            (out / n).write_bytes(b)
            received.add(n)
        except (OSError, ValueError, subprocess.SubprocessError):
            continue
    return received


def validate_verdict(rc, status):
    check(
        status in ("HOLD", "FAIL", "PASS", "DESCRIPTIVE")
        and rc == {"HOLD": 3, "FAIL": 2, "PASS": 0, "DESCRIPTIVE": 0}[status],
        "service result/receipt mismatch",
    )


def check_cli_exit(arm, rc):
    if arm == "B" and rc == 42:
        raise Invalid(
            "candidate failed a known CLI fixture oracle after a valid baseline"
        )
    check(rc == 0, f"arm {arm} locked build or CLI validation unavailable")


def checked_receipt(raw, version):
    r = json.loads(raw)
    check(
        set(r) == {"tool_version", "probe_sha256", "cli_sha256", "cli_correctness"}
        and r["tool_version"] == "trishul-smi/" + version,
        "invalid build receipt",
    )
    for k in ("probe_sha256", "cli_sha256"):
        check(
            isinstance(r[k], str) and re.fullmatch("[0-9a-f]{64}", r[k]),
            "invalid native checksum",
        )
    c = r["cli_correctness"]
    check(
        set(c) == {"strict", "permissive"}
        and all(
            isinstance(c[k], list)
            and len(c[k]) == 3
            and len(set(c[k])) == 1
            and re.fullmatch("[0-9a-f]{64}", c[k][0])
            for k in c
        ),
        "invalid CLI evidence",
    )
    return r


def run(a, out):
    check(
        os.environ.get("GITHUB_REPOSITORY") == REPO
        and os.environ.get("BENCH_RUNNER_ENVIRONMENT") == "github-hosted"
        and os.environ.get("RUNNER_ARCH") == "X64"
        and os.environ.get("RUNNER_OS") == "Linux"
        and os.environ.get("ImageOS") == "ubuntu24"
        and re.fullmatch(r"[0-9A-Za-z._-]{1,80}", os.environ.get("ImageVersion", "")),
        "requires standard GitHub-hosted Ubuntu 24.04 x64",
    )
    check(
        os.geteuid() != 0 and os.environ.get("GITHUB_RUN_ATTEMPT") == "1",
        "one ordinary first attempt only",
    )
    check(a.profile in ("smoke", "full"), "invalid profile")
    repo = Path.cwd().resolve()
    slots = cpus()
    s = Path(
        cmd(
            "sudo",
            "-n",
            "mktemp",
            "-d",
            "/opt/trishul-bench.XXXXXXXX",
            capture_output=True,
            text=True,
        ).stdout.strip()
    )
    check(
        s.parent == Path("/opt")
        and re.fullmatch(r"trishul-bench\.[A-Za-z0-9]{8}", s.name),
        "stage",
    )
    cmd("sudo", "-n", "chown", f"{os.geteuid()}:{os.getegid()}", s)
    s.chmod(0o755)
    check(shutil.disk_usage(s).free >= 8 << 30, "insufficient staging disk")
    tr = s / "trusted"
    tr.mkdir()
    for n in [
        "bench_core.py",
        "bench_refs.py",
        "bench_host.py",
        "rust_stage.py",
        "rust_build.py",
        "hosted_rust.py",
        "native_probe.rs",
    ]:
        check(
            not (HERE / n).is_symlink() and (HERE / n).is_file(),
            "untrusted harness path",
        )
        shutil.copyfile(HERE / n, tr / n)
    real = s / "real-fixtures"
    real.mkdir()
    names = json.loads((HERE / "fixtures.json").read_text())
    check(
        set(names)
        == {
            f"{n}.mib"
            for n in (
                "IF-MIB",
                "SNMPv2-SMI",
                "SNMPv2-TC",
                "SNMPv2-CONF",
                "SNMPv2-MIB",
                "IANAifType-MIB",
            )
        },
        "wrong real fixture manifest",
    )
    source = repo / "tests/fixtures/mibs"
    for name, want in names.items():
        p = source / name
        check(
            p.is_file()
            and not p.is_symlink()
            and p.stat().st_size < 1 << 20
            and sha(p) == want,
            "real fixture hash mismatch",
        )
        shutil.copyfile(p, real / name)
    refs = s / "refs.json"
    try:
        cmd(
            "/usr/bin/python3",
            "-I",
            tr / "bench_refs.py",
            "--git-dir",
            repo,
            "--repo",
            REPO,
            "--default-sha",
            a.default_sha,
            "--candidate",
            a.candidate,
            "--baseline",
            a.baseline,
            "--out",
            refs,
            timeout=180,
        )
    finally:
        # bench_refs emits a typed HOLD receipt on ordinary resolution failures too.
        if refs.is_file() and not refs.is_symlink() and refs.stat().st_size <= 65536:
            shutil.copyfile(refs, out / "refs.json")
    # One-shot only: the canonical resolver must attest a currently published
    # stable baseline, not merely a reachable version tag.
    launch_refs = json.loads(refs.read_text())
    release = launch_refs["baseline"]
    check(
        launch_refs["repo"] == REPO
        and launch_refs["candidate"]["sha"] == "12d8ed51871b58940cbe2d86f0f5fbab34ecc3c9"
        and release["sha"] == "ebd7e975f9b5c1a30745dee707815c9571b47de1"
        and release["tag"] == "v0.1.2"
        and type(release.get("release_id")) is int
        and release["release_id"] > 0
        and isinstance(release.get("published_at"), str)
        and bool(release["published_at"]),
        "one-shot published baseline/candidate identity not established",
    )
    cmd("/usr/bin/python3", "-I", tr / "rust_stage.py", repo, refs, s, timeout=1100)
    meta = json.loads((s / "builds.json").read_text())
    shutil.copyfile(s / "builds.json", out / "staged-sources.json")
    rustc = Path(
        cmd(
            "rustup",
            "which",
            "--toolchain",
            RUST + "-" + ARCH,
            "rustc",
            capture_output=True,
            text=True,
        ).stdout.strip()
    ).resolve(strict=True)
    t = s / "toolchain"
    shutil.copytree(rustc.parent.parent, t, symlinks=True)
    tool = cmd(t / "bin/rustc", "-vV", capture_output=True, text=True).stdout.strip()
    check(
        f"release: {RUST}" in tool and f"host: {ARCH}" in tool,
        "wrong pinned Rust toolchain",
    )
    arms = {}
    proofs = {}
    binaries = s / "bin"
    binaries.mkdir()
    token = s.name.split(".")[-1].lower()
    for arm, u in USER.items():
        cmd(
            "sudo",
            "-n",
            "useradd",
            "--system",
            "--no-create-home",
            "--user-group",
            "--shell",
            "/usr/sbin/nologin",
            u,
        )
        wd = s / ("work" + arm)
        cmd("sudo", "-n", "install", "-d", "-o", u, "-g", u, "-m", "0700", wd)
        if arm == "M":
            continue
        rc = service(s, arm, wd, slots, 1300, [tr / "rust_build.py", s, arm], token)
        check_cli_exit(arm, rc)
        pr = checked_receipt(take(u, s, wd, "build-receipt.json"), meta[arm]["version"])
        data = take(u, s, wd, "trishul_ci_probe")
        check(
            data.startswith(b"\x7fELF")
            and hashlib.sha256(data).hexdigest() == pr["probe_sha256"],
            "built probe mismatch",
        )
        binary = binaries / ("probe-" + arm)
        binary.write_bytes(data)
        binary.chmod(0o555)
        arms[arm] = {"argv": [str(binary), "--fixtures", str(s / "real-fixtures")]}
        proofs[arm] = pr
        (out / ("built-" + arm + ".json")).write_text(json.dumps(pr, sort_keys=True))
    if proofs["A"]["cli_correctness"] != proofs["B"]["cli_correctness"]:
        raise Hold("CLI output differs; classify changed work before timing")
    refs_data = json.loads(refs.read_bytes())
    fixture = hashlib.sha256(
        json.dumps(
            {"probe": sha(tr / "native_probe.rs"), "real": names},
            sort_keys=True,
            separators=(",", ":"),
        ).encode()
    ).hexdigest()
    provenance = {
        "refs": refs_data,
        "artifact_sha256": {k: v["probe_sha256"] for k, v in proofs.items()},
        "fixture_sha256": fixture,
        "toolchain": {
            "rustc": tool,
            "rustc_sha256": sha(t / "bin/rustc"),
            "cargo": cmd(
                t / "bin/cargo", "-V", capture_output=True, text=True
            ).stdout.strip(),
            "cargo_sha256": sha(t / "bin/cargo"),
            "python": sys.version.split()[0],
        },
        "image": os.environ["ImageVersion"],
        "runner_label": "ubuntu-24.04",
        "stage": meta,
        "build": proofs,
        "cohort": "rust-smi-native-ci-v1",
        "features": "--no-default-features --features cli",
        "native_cpu": "Linux single-thread schedstat runtime",
        "native_wall": "Rust Instant around compile_modules only",
        "units": "resolved object/index entries emitted",
        "rss": "fresh measured worker VmHWM including setup, cache witness and verification; native cache primed by a separate process",
        "actual_fixtures": names,
        "probe_sha256": sha(tr / "native_probe.rs"),
        "harness": {n: sha(tr / n) for n in sorted(p.name for p in tr.iterdir())},
    }
    manifest = {
        "schema": 1,
        "arms": arms,
        "provenance": provenance,
        "panels": PANELS,
        "sentinel": SENTINEL,
    }
    mf = s / "stage.json"
    mf.write_text(json.dumps(manifest, sort_keys=True))
    (out / "provenance.json").write_text(
        json.dumps(provenance, indent=2, sort_keys=True)
    )
    wd = s / "workM"
    try:
        rc = service(
            s,
            "M",
            wd,
            slots,
            4010 if a.profile == "full" else 860,
            [
                tr / "bench_core.py",
                "--manifest",
                mf,
                "--profile",
                a.profile,
                "--out",
                wd / "result",
            ],
            token,
        )
    except Hold:
        # service() has confirmed it stopped. If that cannot be verified, it
        # raises RuntimeError instead and we deliberately avoid partial export.
        collect_receipts(s, wd, out)
        raise
    received = collect_receipts(s, wd, out)
    check(
        received == {"events.jsonl", "rows.csv", "summary.json", "summary.md"},
        "incomplete terminal receipts",
    )
    final = json.loads((out / "summary.json").read_text())
    check(
        final.get("events_sha256") == sha(out / "events.jsonl"),
        "event log hash mismatch",
    )
    validate_verdict(rc, final["status"])
    return rc


def main():
    if len(sys.argv) == 4 and sys.argv[1] == "export":
        sys.stdout.buffer.write(read_bounded(Path(sys.argv[2]), sys.argv[3]))
        return 0
    ap = argparse.ArgumentParser()
    ap.add_argument("--default-sha", required=True)
    ap.add_argument("--candidate", default="auto")
    ap.add_argument("--baseline", default="previous")
    ap.add_argument("--profile", choices=["full", "smoke"], required=True)
    ap.add_argument("--out", required=True, type=Path)
    a = ap.parse_args()
    a.out.mkdir(mode=0o700)
    status = "HOLD"
    reason = "setup unavailable"
    rc = 3

    def deadline(*_):
        raise Hold("job budget exhausted or cancelled")

    signal.signal(signal.SIGALRM, deadline)
    signal.signal(signal.SIGTERM, deadline)
    signal.signal(signal.SIGINT, deadline)
    signal.alarm(5100 if a.profile == "full" else 2100)
    try:
        return run(a, a.out)
    except Invalid as e:
        status = "FAIL"
        reason = str(e)
        rc = 2
    except Hold as e:
        reason = str(e)
    except (
        OSError,
        ValueError,
        KeyError,
        TypeError,
        RuntimeError,
        subprocess.SubprocessError,
    ) as e:
        reason = "setup_or_export_" + type(e).__name__
    finally:
        signal.alarm(0)
    # Never echo raw exception content from candidate commands.
    # Keep original worker receipts and partial rows even on wrapper HOLD.
    if (a.out / "summary.json").exists():
        (a.out / "summary.json").rename(a.out / "worker-summary.json")
    if (a.out / "summary.md").exists():
        (a.out / "summary.md").rename(a.out / "worker-summary.md")
    (a.out / "summary.json").write_text(
        json.dumps({"status": status, "reason": reason, "performance_claim": False})
        + "\n"
    )
    (a.out / "summary.md").write_text(
        f"# Hosted Rust benchmark\n\n**{status}**: {reason}. No valid performance conclusion.\n"
    )
    return rc


if __name__ == "__main__":
    raise SystemExit(main())
