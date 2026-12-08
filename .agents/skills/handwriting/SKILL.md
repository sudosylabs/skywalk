---
name: handwriting
description: "How a Rust file reads: module docs, imports, declarations, function shape, comments and formatting. Use when writing or tidying a source file, or when a review asks for readability."
---

# Handwriting

Architecture belongs to `crates/AGENTS.md` and `workbench`; formatting cannot compensate for unclear ownership. A file reads top-down: the license notice, the module doc saying what the module owns, imports, then the public types and their impls before private helpers. Functions are focused, names say what a value means, and a step that hides behind a long builder chain or a closure inside a closure is pulled out and named.

## Imports and structure

Group imports as standard library, external crates, then `crate::`/`super::` modules, and let rustfmt order names within a group. Locally scoped imports are fine inside a test module or a function that alone uses them. Prefer `use` of a module (`settings::model`) over long paths repeated inline when a name is used more than twice.

Separate items with one blank line. A type with several impls keeps them beside it. Split a file when its responsibilities diverge (a view and its definitions, a model and its persistence), not at a line count, and not one file per trivial function.

Docs (`//!`, `///`) say what an item is for and the non-obvious invariant it keeps, in the voice `error-doc-voice` describes. A comment inside a function explains why, not what the next line does.

## Formatting

`cargo fmt --all` formats everything; do not hand-format, and do not reformat `vendor/`. `cargo clippy --all-targets -- -D warnings` is part of every change; an `#[allow]` names why beside it.

## Verification

Run fmt and clippy over the edited crates. Mechanical formatting is not architectural review; `unit-tests` defines when broader checks are required.
