# Rust Workspace

## Ownership and dependency direction

The engine is a library the workbench calls through the facade. Rust uses structs, traits and modules idiomatically.

| Crate | Owns |
|---|---|
| `skywalk` | Domain state, protocol, authorization, connections, service ownership, jobs and backend contracts. |
| `skywalk-product` | Build and installation identity. The facade, workbench build script and distribution tools share its channel type. It depends on no application crate. |
| `skywalk-app` | Application-facing facade, adapter composition and conversion of application values to core operations. |
| `skywalk-workbench` | The GPUI desktop application: windows, tabs, Home and its settings, controls, theme and the settings file. It reaches the engine only through `skywalk-app`, from its `engine` module. See `workbench`. |
| `skywalk-macos`, `skywalk-windows`, `skywalk-linux` | Native OS backends implementing core/media contracts; availability based on real session capabilities. |
| `skywalk-media`, `skywalk-audio`, `skywalk-hevc` | Specialized processing, encoding/decoding and media-native integration. |
| `skywalk-rename` | Isolated filesystem-native operations used by callers needing their guarantees. |
| `skywalk-log` | The engine's log: the only `tracing` subscriber, its filter (`SKYWALK_LOG`, the setting, at runtime), log files and the flight recorder. Other crates record with `tracing` under a `skywalk::trace` target and never install a subscriber. |
| `skywalk-testkit` | Engines on one computer and each service's functional (`tests/<service>.rs`) and performance (`benches/<service>.rs`) suites, with the fakes they share. Never a dependency of a shipped crate. |
| `skywalk-xtask` | The project's build tasks, run as `cargo xtask`: `bundle` makes the native desktop distribution from `product.json` and the selected workbench executable, with its notices and relink source, and on request the disk image, setup program or DEB and RPM packages people download. Never a dependency of another crate. |

The facade composes the core and platform backends; the workbench calls the facade. Core contracts depend on neither the workbench nor a platform adapter crate. Specialized media dependencies follow their Cargo manifests; avoid cycles or folding unrelated native concerns into them. The workbench never reaches into core internals.

A layer earns its place through ownership, conversion, lifecycle or composition. Evaluate suspected redundant wrappers against those responsibilities before consolidating them. Do not add a pass-through layer solely to mirror another project's directories.

## File placement and invariants

- Shared domain logic belongs in topical core modules; native OS implementation belongs in its platform crate. `core/` owns orchestration of shared state and service lifecycles.
- Split modules at responsibility boundaries, not arbitrary line counts. Preserve the owning module's coherent test organization: tests beside their module, `skywalk-testkit` suites for engine behaviour, or a platform crate's registered `src/tests` modules.
- `skywalk-testkit` is the one test crate. A test that starts engines and needs only the public API (with `test-probes`) belongs in its service suite. `skywalk/src/test_support.rs` holds only fixtures for tests that reach `skywalk`'s internals, and includes the kit's `wait.rs` rather than copying it. `skywalk` cannot dev-depend on the kit: the kit enables `test-probes`, which Cargo would merge into `skywalk`'s own unit-test build; `skywalk` would compile twice, so the kit's types would not be `crate::` types; and iroh-relay's server, media and audio would enter every core unit test.
- Rules about Rust source are checked on its syntax tree by `skywalk-testkit/tests/tidy.rs` under `cargo test`: a module marked `// trace: records every ignored failure` drops no result outside `skywalk::ignored!`, every public `&self` method of `Core` starts in the engine's span, and every test of the kit's suites returns a `Result` and starts by holding `traced()`. A new rule of that kind goes there, with tests of its own on source snippets.
- New unsafe sites require a local explanation of the safety invariant. Preserve existing unsafe confinement; safe public wrappers own native resource teardown.
- Vendor patches stay under `vendor/`. Read their `SKYWALK.md` where present and preserve source/license/provenance requirements; consult manifests and native build inputs before changing toolchains.
- Background work follows `async-cancellation`; errors/docs follow `error-doc-voice`.

## Verification

Use `unit-tests` for covering crate checks and `cross-platform-validation` for native changes. A service's behaviour across two engines belongs in its `skywalk-testkit` suite (`cargo test -p skywalk-testkit --test <service>`), its speed in its bench (`cargo bench -p skywalk-testkit --bench <service>`); unit tests of one module stay beside it. Build/link results do not establish native runtime or hardware support. Per-core detail lives in `crates/skywalk/AGENTS.md`.
