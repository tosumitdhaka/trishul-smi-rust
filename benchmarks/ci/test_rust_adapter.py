"""Fast deterministic checks; no downloads, Rust builds or performance measurements."""

import hashlib
import io
import json
import os
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import hosted_rust as h
import report_status as report
import rust_build as b
import rust_stage as s

HERE = Path(__file__).resolve().parent


class StageTest(unittest.TestCase):
    def test_frozen_source_files(self):
        m = json.loads((HERE / "fixtures.json").read_text())
        self.assertEqual(len(m), 6)
        for name, sha in m.items():
            self.assertEqual(
                s.digest(HERE.parent.parent / "tests/fixtures/mibs" / name), sha
            )

    def test_immutable_version(self):
        p = {"name": "trishul-smi", "version": "0.1.2"}
        self.assertEqual(s.version_check(p, None), "0.1.2")
        s.version_check(p, "v0.1.2")
        with self.assertRaises(ValueError):
            s.version_check(p, "v0.1.1")
        with self.assertRaises(ValueError):
            s.version_check({"name": "other", "version": "0.1.2"}, None)

    def test_names(self):
        self.assertEqual(
            str(s.safe_name("demo-1.0.0/src/lib.rs")), "demo-1.0.0/src/lib.rs"
        )
        with self.assertRaises(ValueError):
            s.safe_name("../file")
        with self.assertRaises(ValueError):
            s.safe_name("/root")

    def test_lock(self):
        text = (
            '[[package]]\nname="sample"\nversion="1.0.0"\nsource="'
            + s.REGISTRY
            + '"\nchecksum="'
            + "f" * 64
            + '"\n'
        )
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "lock"
            p.write_text(text)
            self.assertEqual(len(s.packages(p)), 1)
            p.write_text(text.replace(s.REGISTRY, "other registry"))
            with self.assertRaises(ValueError):
                s.packages(p)

    def test_verified_crate(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            a = root / "demo.crate"
            v = root / "out"
            v.mkdir()
            with tarfile.open(a, "w:gz") as w:
                t = tarfile.TarInfo("demo-1.0.0/Cargo.toml")
                t.size = 4
                w.addfile(t, io.BytesIO(b"test"))
            budget = s.Budget(root)
            with patch("rust_stage.shutil.disk_usage") as disk:
                disk.return_value.free = 10 << 30
                with self.assertRaises(ValueError):
                    s.extract_crate(a, v, "demo-1.0.0", "f" * 64, budget)
                self.assertEqual(
                    s.extract_crate(a, v, "demo-1.0.0", s.digest(a), budget), 4
                )
            self.assertGreater(budget.bytes, 4)
            meta = json.loads((v / "demo-1.0.0/.cargo-checksum.json").read_text())
            self.assertEqual(
                meta["files"]["Cargo.toml"], hashlib.sha256(b"test").hexdigest()
            )

    def test_global_budget(self):
        with (
            tempfile.TemporaryDirectory() as d,
            patch("rust_stage.shutil.disk_usage") as disk,
        ):
            disk.return_value.free = 10 << 30
            budget = s.Budget(Path(d))
            budget.reserve(4 << 30, 125000)
            with self.assertRaises(ValueError):
                budget.reserve(1, 1)

    def test_probe_fixture_and_panel_contract(self):
        primary = [p for p in h.PANELS if p["kind"] == "primary"]
        desc = [p for p in h.PANELS if p["kind"] == "descriptive"]
        self.assertEqual((len(primary), len(desc)), (8, 2))
        self.assertEqual(sum(p["smoke"] for p in h.PANELS), 2)
        self.assertNotIn(h.SENTINEL, {p["case"] for p in h.PANELS})
        self.assertEqual({p["reps"] for p in h.PANELS}, {32, 64, 512})

    def test_headline_status(self):
        for rc in (1, 2, 42):
            with self.assertRaises(h.Hold):
                h.check_cli_exit("A", rc)
        with self.assertRaises(h.Invalid):
            h.check_cli_exit("B", 42)
        with self.assertRaises(h.Hold):
            h.check_cli_exit("B", 2)
        for status, rc in (("HOLD", 3), ("PASS", 0), ("DESCRIPTIVE", 0), ("FAIL", 2)):
            h.validate_verdict(rc, status)
        with self.assertRaises(h.Hold):
            h.validate_verdict(0, "HOLD")

    def test_receipts_not_links(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            (root / "summary.json").write_bytes(b"{}")
            self.assertEqual(h.read_bounded(root, "summary.json"), b"{}")
            (root / "events.jsonl").symlink_to(root / "summary.json")
            with self.assertRaises(OSError):
                h.read_bounded(root, "events.jsonl")
            (root / "alias").symlink_to(root, target_is_directory=True)
            with self.assertRaises(OSError):
                h.read_bounded(root, "alias/summary.json")

    def test_transport_stop_verified_before_export(self):
        with (
            patch.object(h, "settled", side_effect=[False, True]),
            patch("hosted_rust.subprocess.run") as stop,
        ):
            self.assertFalse(h.settle("owned-test-unit"))
            stop.assert_called_once()
        with (
            patch.object(h, "settled", side_effect=[False, False]),
            patch("hosted_rust.subprocess.run"),
            self.assertRaises(RuntimeError),
        ):
            h.settle("owned-test-unit")
        with (
            patch.object(h, "settled", side_effect=h.Hold("interrupted")),
            self.assertRaises(RuntimeError),
        ):
            h.settle("owned-test-unit")

    def test_partial_export(self):
        def get(_, s, wd, name):
            if name.endswith("events.jsonl"):
                return b"original partial log\n"
            raise subprocess.SubprocessError()

        with (
            tempfile.TemporaryDirectory() as d,
            patch("hosted_rust.take", side_effect=get),
        ):
            root = Path(d)
            self.assertEqual(h.collect_receipts(root, root, root), {"events.jsonl"})
            self.assertEqual(
                (root / "events.jsonl").read_bytes(), b"original partial log\n"
            )

    def test_status_no_untrusted_markdown(self):
        d = {
            "status": "HOLD",
            "reason": "arbitrary link",
            "panels": {"input not allowed": {}},
        }
        txt = report.render(d)
        self.assertIn("HOLD", txt)
        self.assertNotIn("arbitrary", txt)
        self.assertNotIn("input not", txt)
        m = {
            "arm_medians": [1, 2, 3],
            "C_over_sqrt_A0A1": [1.2, 1, 1.4],
            "gate": "inconclusive",
        }
        d["panels"] = {"cold-small-strict": {"metrics": {"native_cpu_ns": m}}}
        self.assertIn("1.2000", report.render(d))
        m["C_over_sqrt_A0A1"] = [float("inf"), 1, 1.4]
        self.assertNotIn("| cold-small-strict", report.render(d))

    @unittest.skipUnless(hasattr(os, "memfd_create"), "Linux descriptor contract")
    def test_version_output_bound(self):
        self.assertIn("true", b.version_text("/usr/bin/true"))
