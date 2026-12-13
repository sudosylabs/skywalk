# gpui-fast-d3d11

Vendored from [crates.io](https://crates.io/crates/gpui-fast-d3d11/0.1.22), Apache-2.0.
The archive SHA-256 is `b9a3ddb41a49eae2cb49e31febcbd1cbfd8d587e58e1afcc7d2a09530ed6a426`. The normalized manifest and original
manifest are included. Cargo registry metadata and the crate-local lockfile
are omitted. Trailing whitespace is trimmed.

## Local changes

Expose the active renderer device and register same-device BGRA shader views for GPU-written dynamic textures. The owner releases both the view and GPUI metadata. A test hook installs a session device without a visible window.

Keep the upstream license and notices. Recheck the import and release paths
against the renderer when updating GPUI.
