# Skywalk Iroh patches

Pinned crates.io iroh 1.3.0 source, retaining upstream MIT/Apache license files.
Cargo.toml's library crate-type is changed from lib+cdylib to lib.
Skywalk consumes Iroh as a Rust library, never its standalone foreign library.
The unused cdylib exceeds Windows GNU PE export ordinals in debug builds
(`export ordinal too large: 104809`). Removing that artifact also avoids an
unnecessary shared-library link.

The borrowed Path in `src/socket/remote_map/remote_state/path_watcher.rs`
exposes the existing noq path's QUIC PING operation. The caller selects
the path and owns the timing. A closed path returns false.

In `src/socket/remote_map/remote_state.rs`, a new QUIC Initial can race
the selected relay against up to eight private or link-local IP addresses
from the application's most recent dial for that peer. The endpoint skips
its own sockets. An established connection keeps its path selection.
