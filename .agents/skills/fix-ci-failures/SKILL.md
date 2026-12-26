---
name: fix-ci-failures
description: "Diagnose and fix a failing GitHub Actions run: read the failing job's log, place it by platform and stage, reproduce it locally or in the container, and fix the cause. Use when CI is red, a check fails on a pull request, or someone asks why a run failed."
---

# Fix CI Failures

## Read the failure

`.github/workflows/ci.yml` has a test job per platform (macOS, Ubuntu, Fedora, Windows), a lint job beside all but Fedora's, the packages, and Format, Loom models and the release rules; `CI passed` fails when any of them does. A pull request packages the dev channel only and skips the Mac's relink check. `supply-chain.yml` audits dependencies and `fuzz.yml` runs the fuzz targets nightly; each fails for its own reasons.

```sh
gh run list --workflow ci.yml --branch <branch> --limit 5
gh run view <run-id> --json jobs --jq '.jobs[] | "\(.conclusion) \(.name)"'
gh run view <run-id> --log-failed | grep -E "FAILED|panicked|error(\[|:)|failed with exit"
```

Name the commit, the job, the step and the first failing test or command. A green workflow file proves nothing; only the run's log does.

## Place and reproduce it

| Failed in | Reproduce with |
|---|---|
| Format | `cargo fmt --all --check` on any OS |
| Clippy or tests on macOS | The job's `cargo clippy` / `cargo test` line on a Mac |
| Clippy or tests on Ubuntu or Fedora | The Linux container (`cross-platform-validation`), or a Linux computer with `build/packages/*.txt` installed |
| Linux session tests | `build/linux-session-tests.sh` in the container |
| Windows | The job's commands on a Windows computer with MSYS2 and the GNU target (`cross-platform-validation`) |
| Loom models | `RUSTFLAGS="--cfg skywalk_loom" cargo test --release -p skywalk loom_` |
| Packages | The package list in `build/packages/` the job reads |

A test that times real seconds can fail under a full suite's load and pass alone. Run it alone several times, and under load, before calling it flaky, and name it as flaky in the report rather than skipping it. Windows failures are diagnosed from Windows logs and runs, Linux ones from Linux: a macOS pass says nothing about either.

## Fix the cause

Fix the source a generated file comes from, and formatting with its tool. Verify the failing step locally, then let CI run again; pushing or rerunning CI is done only when the user asks. Report each job's actual outcome, and what CI cannot cover (real hardware, two computers).
