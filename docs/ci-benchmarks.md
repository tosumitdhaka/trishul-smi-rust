# Compare two Rust SMI versions on one GitHub-hosted Linux VM

Use **Actions → Hosted Rust benchmark → Run workflow**, from `main`. Start with **smoke** to check the harness; choose **full** for a reviewed release candidate. This workflow is informational while it is calibrated. It does not replace package, security, Linux, Windows or macOS correctness CI and cannot release a crate.

| Input | Default | What it selects |
|---|---|---|
| Candidate | `auto` | Current exact commit; alternatively an explicit reviewed, canonical version tag or 40-character commit SHA |
| Baseline | `previous` | Highest **published, non-draft, non-prerelease**, lower stable version that is an ancestor of the candidate; alternatively an explicit canonical version tag or 40-character SHA |
| Profile | `smoke` | Two descriptive cells; `full` compares the complete prospective Rust cohort below |

For example, select candidate `auto`, baseline `v0.1.2` to compare reviewed main with that release source. An explicit SHA need not be a release and is labeled accordingly. Branch names, ambiguous versions, mismatched remote tags/package versions, unrelated default baselines, and identical commits are refused. If an old source doesn't support the required CLI or API, its result is **HOLD**, not zero work. Links: [workflow](../.github/workflows/benchmark.yml), [shared protocol](../benchmarks/ci/bench_core.py), [Rust probe](../benchmarks/ci/native_probe.rs).

## What runs, and what stays fixed

- One standard public [GitHub-hosted Ubuntu 24.04 x64 runner](https://docs.github.com/en/actions/reference/runners/github-hosted-runners), not self-hosted, larger, or paid. The label is an **image family**, not a fixed machine. Baseline A0, baseline A1 and candidate B all run on that same disposable VM. A future VM can have a different CPU, image, kernel or host load.
- The effective sandbox must expose two distinct cores, a hard **8 GiB** cgroup, CPU/throttle and pressure counters, a loopback-only network namespace and a clean unprivileged identity. Measurement children use one pinned CPU. Missing visibility or insufficient free disk ends the run without claiming equivalence.
- Source commits, trees, release IDs, lockfile hashes and actual CLI/probe fingerprints are retained. A release arm is **built from the official tag** to link the exact same in-crate probe; this is not the prebuilt GitHub executable or a measured download from crates.io. Each arm uses its own Cargo home and target, its own shipped lockfile, the same pinned Rust **1.88.0**, release flags and CLI-only feature profile (`--no-default-features --features cli`, no Rayon). Different lockfiles represent the shipped dependency changes too; they do not isolate a compiler optimization.
- The online stage reads source as data and verifies crates.io archives against the lock. Actual compilation and measurement have no external network, Git credentials, shared writable cross-arm caches, or runner privileges. Standard Actions permissions are read-only; there is no `pull_request_target`, benchmark result promotion, artifact download, publishing credential, or writeback.
- Main source pushes and weekly schedules request a bounded smoke. Drafts and forks only run the offline unit contract; a ready, same-repository PR by a maintainer may request an informational smoke using the base revision's trusted harness. A new workflow is available for manual dispatch only after merging onto the default branch. The PR workflow file itself can change: **never treat a PR-produced receipt as trusted release evidence**. Use a separately reviewed default-branch run. No automatic repeat-to-green; a new scheduled observation is not a replacement for an earlier hold.

## Correctness first

Each arm builds both the actual `tsmi` and a non-shipped native Rust helper. The CLI must emit the known OID, module, manifest and index in both modes across fresh, warm and **source-removed offline** runs. Each native worker verifies its full expected dependency closure, compiled/cache status, warning/error set, source origin, complete artifact documents and numeric OIDs. It rejects an obviously invalid MIB in both modes. Only the top-level producer version is omitted from cross-version digests, **after** checking it against the actual package. Legitimately different artifacts or diagnostics require classification, not a faster timing claim.

Warm/offline inputs are primed with **that arm's own native compiler in a separate process**. Source fingerprints, declared cache names, mode, complete cache membership and original entry bytes are verified; offline then removes all source files. Each measured operation constructs a fresh compiler/FileReader and emits new output files. “Cold” means native application cache disabled, **not** a cold Linux page cache or a fresh OS per compile. This lane does not compare cache namespaces/bytes across versions or test upgrades from another producer.

## Fixed Rust cohort

Each cell runs strict **and** permissive mode. One unit is one verified resolved object/index entry emitted; rates are not vendor-MIB/s or general compiler throughput.

| Case | Per native compile call | Fixed compile calls per fresh worker | Full triplets per mode |
|---|---|---:|---:|
| Cold small | Synthetic provider + one leaf, 27 OIDs | 512 | 12 |
| Cold medium | Provider + 10 dependent leaves, 261 OIDs | 64 | 12 |
| Warm medium | Same 261 OIDs, primed cache and sources present | 64 | 12 |
| Offline medium | Same 261 OIDs, primed cache and no sources | 64 | 12 |
| IF-MIB closure | Six repository fixtures with checked SHA-256, 178 OIDs including `ifOperStatus` at `1.3.6.1.2.1.2.2.1.8` | 32 | 6 (descriptive) |

Full: **96 primary + 12 descriptive = 108 balanced A0/A1/B triplets**. Smoke selects cold-small strict and offline-medium permissive, six descriptive triplets each. Both use idle qualification, same-work checks and a separate **12 A0/A1 baseline-only pairs × 512 warm-medium calls per child** before comparisons. No adaptive batch sizes, omitted noisy rows, or reruns to pass. Smoke and full have respective end-to-end controller ceilings of 35 and 85 minutes (measurement ceilings 12½ and 65 minutes); they can stop much earlier.

## Reading a result

- `native_wall_ns` and `native_cpu_ns` cover actual Rust `compile_modules` calls only (Instant and single-thread schedstat). Setup, per-call compiler construction and output verification are outside that clock. `whole_wall_ns` includes worker startup, any priming, verification and teardown. `peak_rss_bytes` is the **measured worker's own** post-exec Linux VmHWM, including fixture setup, native cache witnessing and verification; it is not pure compile-call RSS, the priming process's peak, a cgroup memory peak or allocator accounting.
- A stable A/A negative control is required. Active steal (>2%), CPU PSI, throttling, too-short windows, insufficient observable cores/limits or unstable A/A cause **HOLD**. Reported candidate median paired ratios and 95% bootstrap intervals use both baseline arms, not a quotient of independent medians. Time budgets allow at most a 5% throughput drop (time ratio ≤1/0.95); RSS ratio ≤1.10. Small descriptive panels, insufficient power, and changed-work comparisons grant no release clearance.
- **PASS** means all full primary gates held on this VM/fixture mix, not universal speedup. **DESCRIPTIVE** means completed smoke, not release clearance. **FAIL** is a known wrong candidate result against a valid baseline fixture; infrastructure failure, unknown API/format, changed work or unverifiable measurements are **HOLD**. Don't round a hold into a pass.
- Download the **rust-bench** run artifact within 30 days: `summary.json`, `summary.md`, `rows.csv`, hash-linked `events.jsonl`, and staged source/build/provenance receipts where available. Partial rows survive an ordinary interrupted measurement when the stopped worker can be verified; hard VM termination can prevent upload. The job summary renders only whitelisted numeric measures and status. Keep each attempt's adverse evidence.
- [Historical v0.1.1 external-comparator results](benchmarks.md) are a separate cohort; neither those figures nor another language's benchmarks serve as this job's baseline.
