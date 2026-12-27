# Contributing to Skywalk

Contributions can include code, bug reports, documentation, tests, design,
accessibility work, and platform validation. Follow the
[Code of Conduct](CODE_OF_CONDUCT.md). Report suspected vulnerabilities
privately through [SECURITY.md](SECURITY.md).

## Before starting

Read the [README](README.md) and the documentation for the component you want
to change. Search existing issues and pull requests. Discuss substantial
features, protocol changes, permission changes, or new platform support with
maintainers before committing to an implementation. Small corrections do not
need a separate proposal.

Keep changes focused. Do not include unrelated refactors, dependency updates,
or repository-wide formatting. Never commit secrets, installation records,
relay credentials, live pairing files, or another person's screen or files.

## Set up a checkout

Fork this repository, clone your fork,
and create a branch from the current upstream `main`. Branch names should
describe the change, for example `feat/device-status`, `fix/input-cleanup`, or
`docs/platform-setup`. Open pull requests against `main`.

Skywalk is a Cargo workspace. Install rustup from <https://rustup.rs>; the
first `cargo` command in the checkout installs the toolchain
`rust-toolchain.toml` names. Then install what your OS needs.

### macOS

Apple silicon only: the vendored AV1 and VP8/VP9 build scripts accept no
other architecture (`vendor/shiguredo-aom/build.rs`,
`vendor/shiguredo-libvpx/build.rs`).

```sh
xcode-select --install       # Clang, the SDK, git and curl
brew install cmake nasm      # Opus and the codecs
brew install ffmpeg          # optional: ffprobe reads the recordings tests write
```

### Windows

x64 with the GNU toolchain (`x86_64-pc-windows-gnu`, MSYS2's MinGW-w64);
Visual Studio is not needed. Install MSYS2 (`winget install MSYS2.MSYS2`),
then, in its shell, the packages in
[`build/packages/msys2.txt`](build/packages/msys2.txt):

```sh
pacman -S --needed $(grep -v '^#' build/packages/msys2.txt)
```

Put `C:\msys64\mingw64\bin` on `PATH`, make GNU rustup's host, and build for
the GNU target:

```powershell
rustup set default-host x86_64-pc-windows-gnu
rustup toolchain install
$env:CARGO_BUILD_TARGET = 'x86_64-pc-windows-gnu'
$env:CMAKE_GENERATOR = 'MinGW Makefiles'
```

### Linux

x64 on Ubuntu, Debian and Fedora; arm64 and other distributions are
unverified. The package lists are what CI and the Linux container install:

```sh
grep -v '^#' build/packages/debian.txt | xargs sudo apt-get install -y --no-install-recommends
grep -v '^#' build/packages/fedora.txt | xargs sudo dnf install -y
```

The workbench needs an X11 or Wayland session. Screen capture and input go
through the XDG desktop portal; only GNOME's has been exercised. Normal
startup reads the installation key from the desktop's Secret Service, such as
GNOME Keyring.

The first native build downloads, once, CMake (about 50 MB, into
`~/.cache/shiguredo_cmake`) and the libvpx and libaom sources or prebuilt
archives its platform takes, into `target/`.

## The development loop

```sh
cargo run -p skywalk-workbench                    # the application
cargo run -p skywalk-workbench -- --page general  # opened on one Home page
cargo run -p skywalk-workbench -- --devices cards # on sample computers, without the engine
cargo run -p skywalk-workbench -- --devices empty --pairing approve  # one pairing step
cargo run -p skywalk-workbench -- --devices list --remote waiting    # a computer's tab in one state
cargo run -p skywalk-workbench -- --devices list --remote live:more  # with its More menu open
cargo test -p skywalk-workbench                   # its view tests
```

A debug build opens the Dev installation and settings (`Skywalk Dev`), never
the ones a release build uses; the first run asks the system keychain for the
installation's key. Rust is not watched: quit the window and run it again after a change.
[`.agents/skills/workbench/SKILL.md`](.agents/skills/workbench/SKILL.md) says
how the workbench is written and how a change to what it shows is checked.

A service's behaviour across two engines is tested in its `skywalk-testkit`
suite and measured in its bench:

```sh
cargo test -p skywalk-testkit --test <service>
cargo bench -p skywalk-testkit --bench <service>
```

Both run the two engines on this computer. `cargo run -p skywalk-testkit --
agent` starts the host half on a second computer built from the same commit,
for the peer scenarios; the agent shares a computer's terminal or whole disk
only when started with `--allow terminal` or `--allow files`.

## Find the owning component

[`crates/AGENTS.md`](crates/AGENTS.md) owns the crate map and the direction
of dependencies between them. In short:

| Path | Responsibility |
| --- | --- |
| `crates/skywalk/` | Identity, pairing, grants, networking, sessions, input, clipboard, transfer, and encoded-frame transport |
| `crates/skywalk-product/` | Build channels and installation identities |
| `crates/skywalk-xtask/` | Native distribution staging, installers and source for relinking |
| `crates/skywalk-app/` | The facade the application calls, composing the core and the platform backends |
| `crates/skywalk-workbench/` | The GPUI application: windows, tabs, Home, settings, controls and theme |
| `crates/skywalk-media/`, `skywalk-audio/`, `skywalk-hevc/` | Frame formats, pacing, codecs and audio |
| `crates/skywalk-macos/`, `skywalk-windows/`, `skywalk-linux/` | Native capture, input and codec adapters of each OS |
| `crates/skywalk-testkit/` | Engines on one computer, service suites and benches |
| `build/` | Package lists, the Linux test container, session-test scripts and the release checks |
| `website/` | The website and the script that builds it |
| `assets/` | Branding and icons |

Keep platform capture, rendering, and credential-store integration in their
owning adapters. Follow nearby code style and explain non-obvious invariants
in comments.

## Preserve the security contracts

Changes must preserve deliberate pairing and target-local authorization.
Control, clipboard, and file transfer have distinct grants. Keep local stop,
revocation, session-generation checks, reconnect cleanup, and bounded input and
media handling intact. Files shares a whole disk or nothing, and keeps the
explicit replacement policy.

Read the relevant section of [ARCHITECTURE.md](ARCHITECTURE.md) (pairing,
consent, reconnect, desktop, files) and the header comment of the module you
change before changing those paths. Update the documentation and regression
coverage in the same pull request when behavior changes.

## Verify the change

Run checks from the repository root. Start with the affected crate's tests,
then broaden checks when the change crosses component boundaries.

```sh
cargo fmt --all --check
cargo clippy --locked -p <crate> --all-targets -- -D warnings
cargo test --locked -p <crate>
git diff --check
```

CI runs, on each OS, the whole workspace without the other systems' backends.
To run the same on this computer:

```sh
cargo test --locked --workspace --exclude skywalk-linux --exclude skywalk-windows   # macOS
cargo test --locked --workspace --exclude skywalk-macos --exclude skywalk-windows   # Linux
cargo test --locked --workspace --exclude skywalk-macos --exclude skywalk-linux     # Windows
```

[`build/containers/Dockerfile.linux`](build/containers/Dockerfile.linux) runs
the Linux checks, with the session tests of
[`build/linux-session-tests.sh`](build/linux-session-tests.sh), on any
computer with Docker:

```sh
docker build -f build/containers/Dockerfile.linux -t skywalk-linux .
docker run --rm --init --shm-size=2g -v "$PWD:/source:ro" skywalk-linux
```

Models of the lock-free state and the parsers' fuzz targets run apart:

```sh
RUSTFLAGS="--cfg skywalk_loom" cargo test --release -p skywalk loom_ --target-dir target/loom
cd crates/skywalk/fuzz && cargo +nightly fuzz run <target> -- -max_total_time=60
```

Validate platform-specific window, input and media behavior on its real OS.
Capture and input checks can access devices or request OS permissions; use a
test environment you control. A build on macOS does not exercise Windows or
Linux native code. Synthetic frames and loopback sessions do not prove an
interactive remote desktop across the internet. For integration changes,
record hardware, OS, desktop session, network path, steps, and actual outcomes
in the pull request. Clearly distinguish implemented, tested, proposed,
unsupported, and blocked behavior.

For documentation-only changes, check relative links, paths, examples, and
claims against the source, and run `git diff --check`. Runtime tests are not
needed unless the change also affects executable code or configuration.

## Submit a pull request

Explain the problem and resulting behavior, link the relevant issue if there
is one, and list the checks and manual scenarios actually performed. Include
platform and compatibility implications, relevant test coverage, and remaining
limitations. State which checks could not run and why. Do not report skipped
or unavailable checks as passing.

Use concise commit messages describing the outcome. Maintainers may request
changes to scope, design, tests, security, accessibility, or documentation.
Review and merge timing depends on maintainer availability.

Skywalk is licensed under the GNU Affero General Public License, version 3
only ([LICENSE](LICENSE)), and a contribution is submitted under that license.
Every source file starts with its license notice, which
`crates/skywalk-testkit/tests/tidy.rs` checks under `cargo test`;
[`.agents/skills/licensing/SKILL.md`](.agents/skills/licensing/SKILL.md) says
which notice a file takes, how to add a file copied from another project, and
what stays outside the project's license (`vendor/`). Preserve applicable
copyright and license notices and only contribute material you have the right
to submit under the destination's license. Identify the source and license of
copied or adapted material; the [Code of Conduct](CODE_OF_CONDUCT.md) has its
own stated license.

### Reviewing dependencies

The supply-chain workflow checks both lockfiles against the same RustSec
snapshot. Its job log records the tool versions, database revision and each
package's declared license or license file. Review new and changed declarations,
including packages marked `REVIEW`, against the distribution terms. Resolve
missing metadata from the upstream source before shipping. The workspace
`cargo deny` gate covers advisories, bans and sources. It makes no license
compatibility determination. Keep each advisory exception scoped to its ID,
with the reason and a condition for removal.

For native code and vendored changes, review the upstream revision, local
patches, applicable notices and the exact source included for relinking.
The tidy tests check Rust file notices. The bundle jobs check shipped notices,
application identity, the pre-signing checksum and a separate rebuild from
the source included with each channel. Review the license files themselves
when a dependency, icon or codec changes.

### Reviewing a native resource or background task

Identify the owner of the handle, callback, worker or subscription and the
event that ends it. Check startup failure, late completion after replacement,
shutdown with work blocked and release on the required thread. Keep long-lived
tasks in the owning component. For an intentionally detached operation, state
what limits its lifetime and how a stale result is discarded. Exercise these
paths with an instrumented adapter before testing on the target OS. Record
which tests ran in a real desktop session and which used fixtures.
