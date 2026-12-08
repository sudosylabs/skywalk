---
name: measurements
description: "Measure VniLink's speed, latency or resource cost before and after a change, with the test kit's benches and the impaired-network tests. Use when a change claims to be faster, smoother or cheaper, when investigating a slow, laggy or CPU-heavy path, or when a measurement run fails or looks wrong."
---

# Measurements

A speed change is kept when the same measurement, run before and after on the same computer, shows the gain and nothing else got worse. Pick the tool that exercises the path the change touches; each documents itself at the top of its source, which is the authority for options and output.

## The tools

| Run | Measures | Evidence | Proves |
|---|---|---|---|
| `cargo bench -p vnilink-testkit --bench <service>` | A service's throughput and latency in the test kit (`crates/vnilink-testkit/benches/<service>.rs`), both engines on this computer | `.build/bench/<service>/<run>.json` (or `VNILINK_BENCH_DIR`), compared with the previous run (`vnilink_testkit::bench`) | The engine's own path on loopback and simulated round trips (Files: small and large files, loopback and `rtt40`) |
| The impaired-network tests (`impaired_transfer_matrix` in `vnilink`, `impaired_desktop_stream` in `vnilink-media`) | The engines over a Linux `tc netem` link with loss, delay and rate limits | What the test writes under `VNILINK_IMPAIRED_OUT` | Transport, jobs, keyframe recovery, adaptation and stills under impairment, with a synthetic source and encoder: nothing about a real capture or GPU |

The impaired tests are `#[ignore]`d: they need two network namespaces joined by a netem veth pair, named in `VNILINK_IMPAIRED_HOST_NS` and `VNILINK_IMPAIRED_VIEW_NS`, which nothing in the repository sets up any more; their module docs list the other variables. Glass-to-glass latency through the application has no harness yet.

## Running one

1. Record the baseline at the commit before the change, then the change, with the same options. Name both result files in the report.
2. Run one measurement at a time: they are load-sensitive, and another build or suite running beside them moves the numbers.
3. Leave the code alone while a run builds and runs, or the run measures a mixture.
4. Read the distribution, not one number: p50 and p95, and the maximum for anything a person waits on. A case that moves by itself between two runs of the same code is noise; run it again alone before believing it.

## Known traps

- The impaired stills scenario holds the screen still for 2.25 s and asks for a still at about 2.2 s. An AV1 encode that takes longer than the remaining window is thrown away as stale, so the scenario reports no stills on a slow machine whatever the change does; lengthen `STILL_PERIOD` for both runs, without committing it, when stills are what is measured.
- A debug build measures the debug build. Streaming and encoding numbers come from release builds; label anything else.

## Reporting

Give the tool and options, the computer (hardware class and OS), the before and after results, a table of the cases that matter, and what the run cannot show. A change kept without a measured gain says why. Platform claims follow `cross-platform-validation`.
