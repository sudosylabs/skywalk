# Skywalk Agent Instructions

Skywalk is a cross-platform remote-access application written in Rust. The engine crates own identity, pairing, authorization, connections, remote services, media and transfers; the GPUI workbench (`crates/skywalk-workbench`) owns the application, its windows, presentation and local integration. `crates/AGENTS.md` owns the crate map and the dependency direction between them.

## Standard and analysis

The current repository is not the quality standard. Follow the documented target architecture; identify existing debt without repeating it or silently expanding a task into its remediation. Working behavior and acceptable visuals do not replace architectural quality.

Read paths and reference files supplied by the user before drawing conclusions. Treat examples as evidence of a broader concern, not as its entire scope. For substantial changes or proposals, assess architecture, lifecycle, contracts/security, UX/accessibility, portability and build/test reproducibility; pursue the relevant concerns and explain material exclusions. Separate source evidence, inference and proposals.

Comments, docs and fixtures describe the project, never a contributor's computer or account; `error-doc-voice` owns that rule.

Write idiomatic Rust: typed values (structs, enums, newtypes) over strings and maps, ownership expressed in types, and errors as enums. Zed is the reference for how a GPUI application is written; VS Code's workbench remains the reference for what a workbench does (tabs, services, settings, commands), not for how its TypeScript is shaped. `workbench` owns how that applies to the workbench crate.

## Repository structure

| Area | Placement rule |
|---|---|
| `crates/` | Every Rust crate; `crates/AGENTS.md` owns the crate map. |
| `build/` | The Linux test container, package lists CI and the container install, session-test scripts, the checks of what people download, and `release.py`, which owns a release's tag and file names. |
| `assets/` | Product artwork, icons and shipped notices/resources. |
| `website/` | The website: its pages, pictures and the script that builds them with the published releases. |
| `vendor/` | Intentional dependency sources/patches with provenance and license obligations. |
| `.cargo/`, `rust-toolchain.toml`, `.github/workflows/` | Native toolchain and CI inputs shared with reproducible validation. |
| `target/`, `.build/` | Generated artifacts; never a substitute for editing the owning source. |
| `docs/` | Local ignored handoffs/notes under the current repository policy; do not force-track them. |

## Placement and skills

- `ARCHITECTURE.md` — contracts that span modules (pairing, consent, reconnect, desktop, files) and the code that implements each; how a module works is documented in the module itself.
- `crates/AGENTS.md` — Rust ownership and dependency direction; `workbench` — how the GPUI workbench is written: views, services, settings, controls, tests and visual checks; `handwriting` — how a source file reads.
- `component` — the design to write before building a substantial new service, feature or crate.
- `design-philosophy`, `ux-theming`, `accessibility` — product design and interaction requirements.
- `async-cancellation`, `memory-leak-audit`, `error-doc-voice` — lifecycle, resources and error semantics.
- `licensing` — license notice of each source file, copied-code provenance and license metadata.
- `unit-tests` — authoritative validation selection and completion policy; `cross-platform-validation` — environments, prerequisites and limits of evidence; `fix-ci-failures` — reading and fixing a failing CI run.
- `measurements` — before-and-after numbers for a speed, latency or resource change.
- `review-changes` — review scope and the architecture checklist every change answers.
- `commit-organization` — coherent commit boundaries, selective staging and verification of each commit; use when committing work or planning a commit series.
- `update-instructions` — changing these instructions or the skills, including turning a user's correction into a lasting rule.

Skill names refer to `.agents/skills/<name>/SKILL.md`; `.claude/skills` links there, so Claude Code lists them by their descriptions. Read the applicable guidance, not every skill as a ritual. New instructions belong to one owner; other documents link to that owner.

## Completion

Use `unit-tests` to select meaningful checks and `cross-platform-validation` for platform-sensitive work. Report actual outcomes, environment and unresolved verification. A local macOS pass, successful cross-compile or CI configuration is not proof of other platforms working. Instruction-only changes validate instructions and references; they do not require application builds.
