"""Stage canonical source and immutable crates as data. Never run candidate code online."""

import argparse
import concurrent.futures
import hashlib
import json
import re
import shutil
import subprocess
import tarfile
import threading
import tomllib
import urllib.request
from pathlib import Path, PurePosixPath

REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
REPO = "tosumitdhaka/trishul-smi-rust"
CAP = 64 << 20
SHA = re.compile(r"[0-9a-f]{64}")


def need(value, message):
    if not value:
        raise ValueError(message)


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def git(repo, *args):
    return subprocess.check_output(
        ["/usr/bin/git", "-C", str(repo), "-c", "core.hooksPath=/dev/null", *args],
        timeout=60,
        env={
            "PATH": "/usr/bin:/bin",
            "HOME": "/nonexistent",
            "GIT_CONFIG_GLOBAL": "/dev/null",
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_NO_REPLACE_OBJECTS": "1",
        },
    )


def safe_name(s):
    parts = s.split("/")
    need(
        s.isascii()
        and len(s) <= 512
        and not any(p in ("", ".", "..", ".git") for p in parts)
        and all(ord(c) >= 32 and c not in "\\:\x7f" for c in s),
        "unsafe archive path",
    )
    return PurePosixPath(*parts)


def snapshot(repo, sha, out):
    need(re.fullmatch("[0-9a-f]{40}", sha), "not an immutable commit")
    listing = git(repo, "ls-tree", "-r", "-l", "-z", sha)
    need(len(listing) < 4 << 20, "source tree listing too large")
    entries = []
    total = 0
    for row in listing.rstrip(b"\x00").split(b"\x00"):
        header, rawname = row.split(b"\t", 1)
        mode, kind, oid, size = header.decode().split()
        n = safe_name(rawname.decode())
        need(
            mode in ("100644", "100755")
            and kind == "blob"
            and re.fullmatch("[0-9a-f]{40}", oid),
            "unsupported source tree entry",
        )
        sz = int(size)
        total += sz
        need(
            sz <= CAP and total <= 256 << 20 and len(entries) < 8192,
            "source size limit",
        )
        need(
            n.name not in ("config", "config.toml") or ".cargo" not in n.parts,
            "untrusted Cargo configuration",
        )
        entries.append((n, oid, sz, mode))
    out.mkdir()
    for n, oid, sz, mode in entries:
        p = out / n
        p.parent.mkdir(parents=True, exist_ok=True)
        data = git(repo, "cat-file", "blob", oid)
        need(len(data) == sz, "source size changed")
        with p.open("xb") as f:
            f.write(data)
        p.chmod(0o755 if mode == "100755" else 0o644)
    return git(repo, "rev-parse", sha + "^{tree}").decode().strip()


def packages(lock):
    rows = tomllib.loads(lock.read_text())["package"]
    need(0 < len(rows) <= 500, "Cargo.lock size limit")
    result = {}
    for p in rows:
        if "source" not in p:
            continue  # workspace/path packages; Cargo resolves them inside the offline unit
        name = p["name"]
        version = p["version"]
        checksum = p["checksum"]
        need(
            p["source"] == REGISTRY
            and re.fullmatch("[A-Za-z0-9][A-Za-z0-9_-]{0,63}", name)
            and re.fullmatch(r"[0-9][0-9A-Za-z.+-]{0,95}", version)
            and SHA.fullmatch(checksum),
            "unsupported registry/lock entry",
        )
        key = name + "-" + version
        need(key not in result, "duplicate crate")
        result[key] = (name, version, checksum)
    need(result, "no registry checksums in lock")
    return result


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        raise ValueError("crate registry redirect refused")


class Budget:
    """Aggregate disk/storage reservations for this entire two-arm stage."""

    def __init__(self, root):
        self.root = root
        self.bytes = 0
        self.files = 0
        self.lock = threading.Lock()

    def reserve(self, n, files=0):
        with self.lock:
            need(
                n >= 0 and self.bytes + n <= 4 << 30 and self.files + files <= 125000,
                "total staging cap",
            )
            need(
                shutil.disk_usage(self.root).free >= (3 << 30) + n,
                "insufficient remaining staging disk",
            )
            self.bytes += n
            self.files += files


def extract_crate(archive, directory, key, checksum, budget):
    need(digest(archive) == checksum, "crate SHA-256 mismatch")
    target = directory / key
    target.mkdir()
    files = {}
    declared = 0
    with tarfile.open(archive, "r|gz") as t:
        for i, m in enumerate(t):
            need(i < 20000, "crate member limit")
            n = safe_name(m.name.rstrip("/"))
            need(n.parts[0] == key, "unexpected crate prefix")
            if len(n.parts) == 1:
                need(m.isdir(), "bad crate root")
                continue
            rel = PurePosixPath(*n.parts[1:])
            p = target / rel
            if m.isdir():
                budget.reserve(0, 1)
                p.mkdir(parents=True, exist_ok=True)
                continue
            need(
                m.isfile()
                and not m.sparse
                and 0 <= m.size <= CAP
                and str(rel) != ".cargo-checksum.json",
                "unsupported crate member",
            )
            declared += m.size
            need(declared <= 384 << 20, "crate unpack limit")
            budget.reserve(m.size, 1)
            p.parent.mkdir(parents=True, exist_ok=True)
            h = hashlib.sha256()
            remaining = m.size
            stream = t.extractfile(m)
            with p.open("xb") as o:
                while remaining:
                    block = stream.read(min(1 << 20, remaining))
                    need(block, "short crate member")
                    o.write(block)
                    h.update(block)
                    remaining -= len(block)
            p.chmod(0o755 if m.mode & 0o111 else 0o644)
            files[str(rel)] = h.hexdigest()
    need("Cargo.toml" in files, "crate manifest missing")
    metadata = json.dumps(
        {"files": files, "package": checksum}, sort_keys=True, separators=(",", ":")
    )
    budget.reserve(len(metadata), 1)
    (target / ".cargo-checksum.json").write_text(metadata)
    return declared


def vendor(lock, directory, blobs, budget):
    used = 0
    directory.mkdir()
    entries = packages(lock)

    def fetch(item):
        key, (n, _v, sha) = item
        p = blobs / sha
        if not p.exists():
            # No implicit auth, redirects, arbitrary registries or source-controlled command.
            req = urllib.request.Request(
                "https://static.crates.io/crates/" + n + "/" + key + ".crate",
                headers={"User-Agent": "trishul-ci-benchmark/1"},
            )
            opener = urllib.request.build_opener(
                urllib.request.ProxyHandler({}), NoRedirect()
            )
            total = 0
            with opener.open(req, timeout=35) as r, p.open("xb") as o:
                while block := r.read(1 << 20):
                    total += len(block)
                    need(total <= CAP, "compressed crate too large")
                    budget.reserve(len(block))
                    o.write(block)
        return key, p, sha

    # Download each lock-pinned archive once. Verify before extracting any file.
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        entries_sorted = sorted(entries.items())
        for offset in range(0, len(entries_sorted), 4):
            for key, p, sha in pool.map(fetch, entries_sorted[offset : offset + 4]):
                used += extract_crate(p, directory, key, sha, budget)
    return len(entries)


def version_check(package, tag):
    version = package.get("version")
    need(
        package.get("name") == "trishul-smi"
        and isinstance(version, str)
        and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:[-+][0-9A-Za-z.+-]+)?", version),
        "invalid source package identity",
    )
    need(
        tag is None or tag.removeprefix("v") == version,
        "release tag and Cargo.toml disagree",
    )
    return version


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("repo", type=Path)
    ap.add_argument("refs", type=Path)
    ap.add_argument("stage", type=Path)
    a = ap.parse_args()
    s = a.stage.resolve(strict=True)
    refs = json.loads(a.refs.read_text())
    need(refs["repo"] == REPO, "wrong canonical repository")
    blobs = s / "downloads"
    blobs.mkdir()
    rows = {}
    locks = {}
    budget = Budget(s)
    for arm, key in [("A", "baseline"), ("B", "candidate")]:
        sha = refs[key]["sha"]
        dest = s / ("src" + arm)
        tree = snapshot(a.repo, sha, dest)
        lock = dest / "Cargo.lock"
        lock_sha = digest(lock)
        v = tomllib.loads((dest / "Cargo.toml").read_text())["package"]
        version_check(v, refs[key].get("tag"))
        probe = dest / "src/bin/trishul_ci_probe.rs"
        need(not probe.exists(), "probe path collision")
        shutil.copyfile(Path(__file__).with_name("native_probe.rs"), probe)
        if lock_sha not in locks:
            locks[lock_sha] = vendor(lock, s / ("vendor-" + lock_sha), blobs, budget)
        rows[arm] = {
            "commit": sha,
            "ref": refs[key],
            "tree": tree,
            "version": v["version"],
            "lock_sha256": lock_sha,
            "registry_crates": locks[lock_sha],
            "harness_sha256": digest(probe),
            "source_kind": "canonical Git snapshot plus identical untracked probe",
        }
    (s / "builds.json").write_text(json.dumps(rows, indent=2, sort_keys=True))
    shutil.rmtree(blobs)


if __name__ == "__main__":
    main()
