<p align="center">
  <img src="assets/desktop/skywalk.svg" alt="" width="112" height="112">
</p>

<h1 align="center">Skywalk</h1>

<p align="center">
  Reach your other computers from anywhere: see and control their screens, move files, and open a terminal.
</p>

<p align="center">
  <a href="https://github.com/sudosylabs/skywalk/actions/workflows/ci.yml"><img src="https://github.com/sudosylabs/skywalk/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0--only-blue" alt="License: AGPL-3.0-only"></a>
  <img src="https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey" alt="Platforms: macOS, Windows, Linux">
  <img src="https://img.shields.io/badge/status-pre--release-orange" alt="Status: pre-release">
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/readme/devices-dark.png">
    <img src=".github/readme/devices-light.png" alt="Skywalk's Devices page on macOS, inviting another computer" width="800">
  </picture>
</p>

## What it does

Skywalk connects paired computers in either direction. Each host chooses which services to share. Pairing alone grants no service access. Files access covers the host's whole disk, subject to operating system permissions.

| Feature | Workbench and engine | Native requirements and limits |
| --- | --- | --- |
| Desktop | View or control a display, choose view-only mode and mute playback | The host needs capture permission. Control also requires a working input adapter. Sharing the screen does not enable system audio or microphone access. |
| Clipboard | Send text explicitly in either direction during a desktop session | Requires its own grant. The controller chooses when to copy text received from the host. There is no continuous clipboard sync. |
| Files | Browse, copy both ways, resolve conflicts and resume interrupted jobs | Both peers need compatible transfer protocol versions. Recovery checks the source, staged data and destination before reusing work. |
| Terminal | Run an allowed shell, search and read its output, or reconnect to a retained shell | Host policy governs shell access and retention. Closing the terminal ends its service. |
| Camera | View a shared camera and record it with permission | Requires a compatible camera and decoder. The workbench does not offer desktop recording. |
| System | Request privacy, locking, restart or shutdown where offered | The host reports screen and input protection separately. Scheduled power actions require a visible cancellation notice. |

Unless unattended access is enabled, the host approves each paired computer for active use and one minute afterwards. Background previews never extend approval. Home shows connected peers and active services. Disconnect ends that peer's approval. Turning off incoming connections ends all hosted sessions and approvals. Forgetting a device removes its pairing.

## How it works

One computer creates a signed `.skywalk` invitation. Send it to the other computer and compare the six digits. The inviting computer also confirms the digits shown by the joining computer before remembering it. Each installation keeps its own identity and sharing choices.

Connections are end-to-end encrypted with [iroh](https://www.iroh.computer). They go directly between the computers whenever the networks allow it, and through a relay otherwise, with no ports to open on a router. By default Skywalk uses iroh's public relays; an installation can name its own relays instead. A relay only forwards encrypted traffic.

Skywalk is written in Rust. Pairing, permissions, connections, the desktop stream, files and the terminal are an engine with native capture, encoding and input for each operating system. The desktop application is a [GPUI](https://www.gpui.rs) workbench: one window whose titlebar holds the open tabs, with Home first. [ARCHITECTURE.md](ARCHITECTURE.md) describes the contracts that span the engine's modules.

## Status

Skywalk is in development. What is published is on the [releases page](https://github.com/sudosylabs/skywalk/releases). The [product configuration](product.json) defines the targets below. A CI build exercises a particular environment. It cannot certify hardware, permissions or a desktop session.

| Target | Automated coverage and limitations |
| --- | --- |
| macOS 14.0 or newer on Apple silicon | Native Rust and GPUI tests, ad hoc bundles and channel-specific relink jobs on macOS 15. Intel and universal builds are unsupported. |
| Windows 10.0.19045 or newer on x64 | GNU target with MSYS2. Native tests run in Windows CI, which also installs, upgrades and removes the setup program. It is unsigned. |
| Ubuntu 24.04 or newer and Debian 13 or newer on x64 | GNOME with an X11 session or a Wayland screen-sharing portal. Linux CI also exercises Fedora 43, and installs, starts and removes the DEB and RPM packages on the oldest version of each. They are unsigned. |
| Linux arm64 and other desktop environments | Experimental. Test coverage on an individual machine does not establish release support. |

An existing unreadable settings file keeps hosting, cameras and audio off. Home can reveal the file for repair. Correct it and restart the app. A failed save when stopping hosting leaves it off for the current run. Check the saved choice before restarting.

## Build from source

[CONTRIBUTING.md](CONTRIBUTING.md#set-up-a-checkout) lists what each operating system needs. Then, from the repository root:

```sh
cargo run -p skywalk-workbench    # builds and starts the application
cargo test --workspace --exclude skywalk-linux --exclude skywalk-windows    # on macOS
```

On Linux and Windows, exclude the other two systems' backends instead (`skywalk-macos` and one of `skywalk-linux`, `skywalk-windows`).

## Desktop builds

Run `cargo xtask bundle` on the target system. Each channel has its own identity, credentials, paired computers, settings and sign-in entry. All channels exchange signed `.skywalk` invitations. A normal debug run uses the development installation.

| Command | Application | Icon | Executable |
| --- | --- | --- | --- |
| `cargo xtask bundle` | Skywalk | Purple | `skywalk` |
| `cargo xtask bundle --pre` | Skywalk Pre-release | Orange PRE | `skywalk-pre` |
| `cargo xtask bundle --dev` | Skywalk Dev | Blue DEV | `skywalk-dev` |

- macOS builds a signed application in `target/bundle/macos/`. Add `--dmg` for a disk image. Local builds use an ad-hoc signature by default. See `cargo xtask help` for signing and notarization.
- Windows stages an unpacked build in `target/bundle/windows/<executable>/`. Add `--installer` for the setup program. The optional `Register-Invitation.ps1` there adds this copy to Open With for the current user. Run it with `-Unregister` before removing the copy.
- Linux stages a prefix in `target/bundle/linux/<executable>/`. Add `--installer` for the DEB and RPM packages. A package made on one system needs that system's C library or a newer one. To use the prefix itself, install its `bin` and `share` together under a prefix on the desktop session's search paths. Refresh the MIME database and desktop and icon caches after installation.

The unpacked distributions and the installers include notices and relink source. Keep these with the application when redistributing it.

For a sample window without opening a real installation, pass `--devices list` and a temporary `--user-data` folder after Cargo's `--` separator. Using `--user-data` alone redirects only workbench settings. Identity, pairings and transfer storage still belong to the selected installation channel.

## Contributing

Contributions are welcome: code, bug reports, testing on your platform, documentation and design. Start with [CONTRIBUTING.md](CONTRIBUTING.md) and follow the [Code of Conduct](CODE_OF_CONDUCT.md). Report vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes.

## License

Skywalk is licensed under the [GNU Affero General Public License, version 3 only](LICENSE). Anyone who uses a modified version over a network is entitled to its source, as section 13 of the license provides.

`vendor/` holds third-party sources under their own licenses, and the line icons are Phosphor's (MIT). Each source file states its license, and `cargo test` verifies it; [REUSE.toml](REUSE.toml) covers files that cannot carry a notice.
