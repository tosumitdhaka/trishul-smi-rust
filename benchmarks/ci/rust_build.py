"""Offline single-arm compile and CLI correctness check. Runs as an unprivileged unit."""

import argparse
import fcntl
import hashlib
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

LABEL = "trishul-smi"


def need(ok, msg):
    if not ok:
        raise ValueError(msg)


class CliOracle(Exception):
    """Successful known-input CLI invocation returned provably incorrect semantics."""


def oracle(ok, msg):
    if not ok:
        raise CliOracle(msg)


def version_text(cli):
    # A child cannot enlarge this descriptor; no arbitrary command output reaches Actions.
    with os.fdopen(
        os.memfd_create("trishul-version", os.MFD_ALLOW_SEALING), "w+b"
    ) as f:
        f.truncate(512)
        fcntl.fcntl(
            f,
            getattr(fcntl, "F_ADD_SEALS", 1033),
            getattr(fcntl, "F_SEAL_GROW", 4)
            | getattr(fcntl, "F_SEAL_SHRINK", 2)
            | getattr(fcntl, "F_SEAL_SEAL", 1),
        )
        subprocess.run(
            [str(cli), "--version"],
            stdin=subprocess.DEVNULL,
            stdout=f,
            stderr=subprocess.DEVNULL,
            check=True,
            timeout=10,
        )
        f.seek(0)
        return f.read(512).rstrip(b"\0").decode("ascii").strip()


def sha(p):
    with p.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def cli_check(binary, cwd, version):
    """Two modes × fresh/warm/source-absent. Rebuild outputs each time."""
    results = {}
    for mode in ["strict", "permissive"]:
        work = cwd / mode
        work.mkdir()
        sources = work / "sources"
        sources.mkdir()
        f = sources / "CI-PROBE.mib"
        f.write_text(
            "CI-PROBE DEFINITIONS ::= BEGIN\nprobe OBJECT IDENTIFIER ::= { enterprises 424243 }\nEND\n"
        )
        cache = work / "cache"
        evidence = []
        for state in ["cold", "warm", "offline"]:
            if state == "offline":
                f.unlink()
                need(not list(sources.iterdir()), "source removal failed")
            out = work / state
            cmd = [
                str(binary),
                "compile",
                "CI-PROBE",
                "-d",
                str(sources),
                "-o",
                str(out),
                "--emit-manifest",
                "--emit-oid-index",
                "--reproducible",
                "--cache-dir",
                str(cache),
                "--cache-ttl-days",
                "0",
                "--jobs",
                "1",
            ]
            if mode == "permissive":
                cmd += ["--permissive"]
            subprocess.run(
                cmd,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=30,
                check=True,
            )
            need(
                sorted(p.name for p in out.iterdir())
                == ["CI-PROBE.json", "manifest.json", "oid_index.json"],
                "CLI unexpected bundle",
            )
            docs = {}
            for p in sorted(out.iterdir()):
                need(
                    p.is_file() and not p.is_symlink() and p.stat().st_size < 1 << 20,
                    "CLI invalid artifact",
                )
                v = json.loads(p.read_bytes())
                need(
                    v.pop("producer_version") == f"{LABEL}/{version}"
                    and v["generated_at"] == "1970-01-01T00:00:00Z"
                    and v["generated_by"] == LABEL,
                    "CLI provenance",
                )
                docs[p.name] = v
            oid = "1.3.6.1.4.1.424243"
            oracle(
                docs["CI-PROBE.json"]["objects"]["probe"]["oid"] == oid
                and list(docs["oid_index.json"]["oids"]) == [oid]
                and docs["oid_index.json"]["oids"][oid]["object"] == "probe"
                and [m["module"] for m in docs["manifest.json"]["modules"]]
                == ["CI-PROBE"],
                "CLI incorrect numeric OID/closure",
            )
            evidence.append(
                hashlib.sha256(
                    json.dumps(
                        docs, sort_keys=True, separators=(",", ":"), allow_nan=False
                    ).encode()
                ).hexdigest()
            )
        oracle(len(set(evidence)) == 1, "CLI warm/offline semantic drift")
        results[mode] = evidence
    return results


def main():
    p = argparse.ArgumentParser()
    p.add_argument("stage", type=Path)
    p.add_argument("arm", choices=["A", "B"])
    a = p.parse_args()
    s = a.stage
    arm = a.arm
    metadata = json.loads((s / "builds.json").read_text())[arm]
    src = s / ("src" + arm)
    build = Path.cwd()
    cargo = build / "cargo"
    cargo.mkdir()
    target = build / "target"
    home = build / "home"
    home.mkdir()
    lock = src / "Cargo.lock"
    need(sha(lock) == metadata["lock_sha256"], "lock differs")
    vendor = s / ("vendor-" + metadata["lock_sha256"])
    (cargo / "config.toml").write_text(
        '[source.crates-io]\nreplace-with="immutable-vendor"\n[source.immutable-vendor]\ndirectory='
        + json.dumps(str(vendor))
        + "\n[net]\noffline=true\n"
    )
    os.environ.update(
        CARGO_HOME=str(cargo),
        CARGO_TARGET_DIR=str(target),
        HOME=str(home),
        RAYON_NUM_THREADS="1",
        CARGO_INCREMENTAL="0",
        LC_ALL="C",
        TZ="UTC",
    )
    subprocess.run(
        [
            str(s / "toolchain/bin/cargo"),
            "build",
            "--release",
            "--frozen",
            "--package",
            LABEL,
            "--no-default-features",
            "--features",
            "cli",
            "--bin",
            "tsmi",
            "--bin",
            "trishul_ci_probe",
            "--jobs",
            "2",
            "--manifest-path",
            str(src / "Cargo.toml"),
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        timeout=1200,
        check=True,
    )
    cli = target / "release/tsmi"
    probe = target / "release/trishul_ci_probe"
    version = version_text(cli)
    need(version == LABEL + "/" + metadata["version"], "wrong CLI build version")
    try:
        m = cli_check(cli, build, metadata["version"])
    except CliOracle:
        sys.exit(42)

    shutil.copyfile(probe, build / "trishul_ci_probe")
    proofs = {
        "tool_version": version,
        "probe_sha256": sha(probe),
        "cli_sha256": sha(cli),
        "cli_correctness": m,
    }
    (build / "build-receipt.json").write_text(json.dumps(proofs, sort_keys=True))


if __name__ == "__main__":
    main()
