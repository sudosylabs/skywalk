# gpui-fast-apple

Vendored from [crates.io](https://crates.io/crates/gpui-fast-apple/0.1.22), Apache-2.0.
The archive SHA-256 is `6d73a409cf2372fe37eab323b81541ba73ac6524ed72ce44337b91e2ee7c7e4f`. The normalized manifest and original
manifest are included. Cargo registry metadata and the crate-local lockfile
are omitted. Trailing whitespace and mixed shader indentation are normalized.

## Local changes

Import BGRA Core Video buffers through the Metal texture cache. Preserve the existing two-plane shader for full-range YUV and the same clipping for both formats.

Keep the upstream license and notices. Recheck the import and release paths
against the renderer when updating GPUI.
