---
name: unit-tests
description: "Choose the tests and checks that prove a change, and write tests in the project's style (test-kit stories, unit tests beside the module, GPUI view tests). Use before finishing any change, when writing or fixing a test, or when deciding how much to run."
---

# Validation Selection and Completion

This skill owns check selection for the repository. Read the Cargo manifests and `.github/workflows/ci.yml` (test and lint jobs per OS, packages, format and loom) to confirm what runs; a documented command is not evidence that it ran.

## Select by impact

| Change | Covering evidence |
|---|---|
| Pure guards/transforms | Unit tests beside the module with meaningful valid/invalid/boundary cases. |
| Core/facade behavior | Owning crate tests with a selector that covers callers, failure and lifecycle paths affected. |
| Workbench behavior/design | `cargo test -p skywalk-workbench`, a view test for the changed behaviour, and the visual check in `workbench` when the window changes. |
| Native backend/toolchain | Owning platform checks plus relevant environments from `cross-platform-validation`. |
| CI or the Linux container | The changed job or container run once, and what it builds and tests named. |
| Instructions/skills only | Metadata, references, consistency and realistic decision walkthroughs; no application build ritual. |

Run the smallest checks that actually cover the change, plus `cargo fmt --all --check` and `cargo clippy --all-targets -- -D warnings` for the edited crates. Broaden when shared contracts, generated artifacts, dependency changes, new failures or unresolved risks justify it. Before a requested commit/merge/release, satisfy its hook/CI/release gates. Do not equate ordinary task completion with rerunning every layer, and do not omit affected platforms because the host is macOS.

## Meaningful tests

Assert complete behavior or non-obvious invariants. Prefer observable success, failure/recovery, isolation and teardown, and the story a service records, over snapshots of internal structure. Test changed limits/authorization and stale/disposed work where relevant. Avoid tests added solely to raise counts; reversible low-impact edits may be covered by existing checks.

In `skywalk`, a test that starts an engine belongs in `skywalk-testkit` (see below); one that needs an engine internal the kit cannot reach, and every engine-free test, sits beside its module in `#[cfg(test)] mod tests` or a sibling test file. Other crates keep their own organization, including registered `src/tests` modules. Parsers of files and settings test exact fields, bounds and rejected extras. Workbench tests are `#[gpui::test]`s beside their module, as `workbench` describes: one behaviour each, with time moved by the test executor (`run_until_parked`, its timers) rather than waited for.

## Writing a Rust test

A test is one scenario, named as the behaviour it proves (`a_key_after_control_is_withdrawn_is_discarded_and_says_why`). Behaviour across two engines belongs in the service's `skywalk-testkit` suite and takes engines, fakes and waits from the kit; a module's unit tests stay beside it. Existing tests move to this form when their service is next worked on.

- Hold `traced()` for the whole test, so a failure prints the engines' records.
- State the **story**: `expect![[…]].assert_eq(&trace.story(&["area"]))` with the `skywalk::trace` areas the scenario touches. `detailed_story` adds per-event `trace` records; `concurrent_story` sorts items that parallel work records in any order; `engine_story` states one engine's side when the other records at moments of its own. Generate with `UPDATE_EXPECT=1`, see it stable by running the suite ten times with every core kept busy (a parallel `cargo build` of another target beside it; an order the engines do not guarantee shows within a few runs, and a quiet machine hides it), and review a changed story as a behaviour change. A record that may come in two orders, or a value that depends on the machine's speed, is checked outside the story.
- Wait with bounded `wait_for` on state, then `trace.wait_for_records` for the story's last record: a service records just after it acts. A test never sleeps for a guessed time. A pause is only the interval of such a bounded wait (`wait.rs`), a fake standing in for time itself (the relay's latency), or a fake polling a flag that has no event to wait on, said in a comment there.
- Each assert's message names the contract it guards. Values that vary between runs, as drop counts, are bounded outside the story.
- Where a service handles user content, assert that `trace.events()` holds none of it.
- Decision code takes `now` from its caller; test expiry, deadlines, rate limits and backoff beside the module with explicit instants just before, at and after each boundary, never by waiting.
- Lock-free or lock-ordered state shared across threads (the event hub, the input queue, the video counters) is modelled with loom: such a module takes `Mutex` and atomics from `crate::sync`, and its `#[cfg(all(test, skywalk_loom))] mod loom_*` models run with `RUSTFLAGS="--cfg skywalk_loom" cargo test --release -p skywalk loom_` (use a separate `--target-dir`, as the cfg rebuilds every crate). The cfg is `skywalk_loom`, not `loom`, because tokio drops its networking under `cfg(loom)`.
- Parsers of what a peer or a file sends have a fuzz target (`skywalk::fuzzing`, `cargo +nightly fuzz run <target>` in `crates/skywalk/fuzz`); an input the fuzzer finds becomes a unit test beside the parser.
- New tests return `Result` and use `?` for setup.

## Outcomes

Probe real reads, permitted non-disruptive writes, invalid identifiers/commands and release behavior as applicable. Separate passed, failed, not run, ignored and manual checks. Record commands/scenarios and environment sufficient to reproduce the result. Identify material pre-existing failures from evidence, not assumptions. Neither abstraction boundaries nor a configured CI matrix proves a platform pass. `cross-platform-validation` owns that distinction.
