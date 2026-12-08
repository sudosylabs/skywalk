---
name: licensing
description: "Which license notice a source file carries, how to add it, and how code copied from another project or vendored is recorded. Use when adding source files, importing or adapting upstream code, vendoring a dependency or changing license metadata."
---

# Licensing

VniLink is AGPL-3.0-only (`LICENSE`); the workspace `Cargo.toml` says so for every crate. The copyright holder is `publisherName` in `product.json`; no other file names it, except a notice's copyright line and `REUSE.toml`.

## The notice a file carries

| Kind | Which files | Notice |
|---|---|---|
| original | Written for this project: Rust, shell, PowerShell | The project's notice: the six lines every crate's `lib.rs` starts with, in the file's comment syntax. |
| copied or derived | Code taken from another project, changed or not | That project's notice, unchanged, then a line naming what was adapted; the file keeps that project's license. |
| none | `vendor/`, generated bindings, and files that cannot carry a comment | Their own license, or `REUSE.toml` for the project's data files and artwork. |

Copy the notice from an existing file; do not retype it. `crates/vnilink-testkit/tests/tidy.rs` (`every_source_file_carries_the_project_notice`) checks every `.rs` file under `crates/` under `cargo test`; a file generated from a third party's header is listed there in `GENERATED` instead.

## Copying code

- **From another project:** keep its license and notice, and do not add the project's. Record where it came from (project, version, path) in the module doc. Check first that its license is compatible with AGPL-3.0; GPL-2.0-only and licenses with advertising or field-of-use restrictions are not. A file is derived when it restates upstream code beyond declarations and imports; following an upstream design without its text is not copying.
- **A whole dependency** goes in `vendor/` with a `VNILINK.md` for local patches and a `[patch.crates-io]` entry in the workspace `Cargo.toml`.
- **Generated code** from a third party's header (bindgen output) carries that header's license, not the project's, and says so in its module doc.
- **Artwork and data** (icons, fonts) keep their license file beside them and get a `REUSE.toml` annotation (Phosphor's icons under `assets/icons/phosphor` are the example).

## Files without a comment

Add the path to `REUSE.toml` if the project owns it. Third-party files keep their license files beside them. Do not add headers to JSON, Markdown, images or lockfiles.
