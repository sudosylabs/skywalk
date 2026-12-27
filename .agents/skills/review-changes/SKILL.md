---
name: review-changes
description: "Review a branch, commit or working tree for correctness, security, lifecycle, architecture and platform evidence, using the architecture checklist every change answers. Use when asked to review changes or a pull request, and before calling substantial work finished."
---

# Code Review

## Fix the scope

Read user-supplied specification/reference paths. Establish comparison ref/merge-base, committed changes, working-tree changes and new files; reuse confirmed scope rather than asking again. Inspect status/log/diff before assuming an empty diff means no work. Respect read-only requests and isolate reproductions where required.

## Review concerns

- Product/spec behavior: real permissions/capabilities, defaults versus overrides, persistence and error/recovery semantics.
- Correctness/security: authorization, boundary validation, ownership, race/cancellation, filesystem guarantees and backward compatibility.
- Architecture: `workbench`, `crates/AGENTS.md` placement and Rust ownership. Current code is not precedent for lowering the target.
- UI: visual continuity, accessibility, themes and platform-specific controls where affected.
- Portability/verification: `cross-platform-validation` and reproducibility. Test abstraction use does not demonstrate native success.
- Scope: distinguish necessary supporting changes from unrelated migration; do not demand removal of required dependencies simply because they are additional files.

Apply relevant skills; formatting findings do not outrank functional/security defects just because they are easy to spot. Reproduce uncertain claims when feasible through `unit-tests`, reporting evidence and limitations. Follow the user's requested depth; revalidate previous findings and adjacent caller/recovery paths when reviewing fixes.

## Architecture checklist

Answer these for every changed type, view or task; a "no" is a finding unless the change explains why.

| Question | Where the answer should be |
|---|---|
| Who owns each piece of state, and is there exactly one owner? | An entity, a `Global` service or a core type; never a `static` or a copy kept in step by hand |
| Is a value typed where it crosses a boundary? | Enums and newtypes (`Bounded`, `choices!`), serde with `deny_unknown_fields`; no string keys or untyped JSON |
| Where does a change go through its owner? | `Settings::update`, a core method; a view never writes what another owns |
| How does it end, including after an `.await`? | Tasks kept or detached on purpose, `Subscription`s held in a field, a stale generation refused (`async-cancellation`) |
| Which control renders it, with which behaviour? | `ui` controls on gpui-base; the focus ring from `Theme::focus_ring` |
| Does it read platform differences from `Platform`? | Not `cfg!(target_os)` in a view |
| Which reference was it compared with? | Zed for GPUI idioms; VS Code's workbench for behaviour; the design canvas for the look |

`cargo clippy -- -D warnings` catches some of these mechanically; passing it does not answer the table.

## Findings

Each actionable finding states severity, precise location, concrete trigger, consequence and supporting evidence/contract. Separate correctness/spec failures, architectural noncompliance and optional notes; not every spacing issue has the same severity as data loss. Preserve review handoff/versioning when requested. A clean review states scope and material verification limits rather than claiming universal correctness.
