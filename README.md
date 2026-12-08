<p align="center">
  <img src="assets/desktop/app-icon.png" alt="" width="112" height="112">
</p>

<h1 align="center">VniLink</h1>

<p align="center">
  Reach your other computers from anywhere: see and control their screens, move files, and open a terminal.
</p>

<p align="center">
  <a href="https://github.com/sudosylabs/VniLink/actions/workflows/ci.yml"><img src="https://github.com/sudosylabs/VniLink/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0--only-blue" alt="License: AGPL-3.0-only"></a>
  <img src="https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey" alt="Platforms: macOS, Windows, Linux">
  <img src="https://img.shields.io/badge/status-pre--release-orange" alt="Status: pre-release">
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/readme/devices-dark.png">
    <img src=".github/readme/devices-light.png" alt="VniLink's Devices page on macOS, inviting another computer" width="800">
  </picture>
</p>

## What it does

VniLink connects computers you have paired with each other, across macOS, Windows and Linux, in either direction.

- **Remote desktop.** Watch or control another computer's screen, with its pointer, keyboard and sound.
- **Files.** Browse the other computer's disk and copy files both ways. Copies resume where they stopped.
- **Terminal.** Open a shell on the other computer, and keep it running across disconnects if that computer allows it.
- **Camera and recording.** View the other computer's camera and record a shared camera or screen session.

Desktop clipboard sync is unavailable in this version.

Each computer decides what its paired computers may use. Turning on screen sharing allows both viewing and remote input and turns on system audio. You can turn system audio off independently. A viewer can choose a view-only session. Files, Terminal, Camera, recording and system actions have their own sharing settings. Allowing control in one direction never grants control in the other.

## How it works

You pair two computers once. One makes an invitation, a small `.vnl` file you send by any means (AirDrop, a message, a USB stick); the other opens it and types the six digits shown on the first. After that, each computer knows the other by its key, and nothing else can stand in for it.

Connections are end-to-end encrypted with [iroh](https://www.iroh.computer). They go directly between the computers whenever the networks allow it, and through a relay otherwise, with no ports to open on a router. By default VniLink uses iroh's public relays; an installation can name its own relays instead. A relay only forwards encrypted traffic.

VniLink is written in Rust. Pairing, permissions, connections, the desktop stream, files and the terminal are an engine with native capture, encoding and input for each operating system. The desktop application is a [GPUI](https://www.gpui.rs) workbench: one window whose titlebar holds the open tabs, with Home first. [ARCHITECTURE.md](ARCHITECTURE.md) describes the contracts that span the engine's modules.

## Status

VniLink is in development and has no published release yet. The desktop application is being rebuilt on GPUI: its window, Home, devices and settings pages run on the engine: it opens this computer's installation, lists the paired computers and their presence, turns accepting connections on and off, pairs another computer, and asks before a paired computer uses this one. Access & Security shows and changes what paired computers may use, and on macOS which permissions the system gives VniLink; a Mac hosts its main display for paired computers. On a Mac a computer's tab shows its desktop and takes the keyboard, pointer, scroll and input methods, with a session bar for the picture's size, the display, sound, privacy mode, locking or restarting the other computer and exporting diagnostics; files, terminal and camera are not built in it yet, nor the desktop on Windows and Linux. The settings pages also show and change what the engine keeps (this computer's name, relays, power and terminal limits) and the camera and sound this computer shares, VniLink can start when you sign in, and the titlebar's search finds computers, settings and commands. On a Mac, VniLink has a menu bar, opens `.vnl` invitations from Finder, and can keep running in the Dock when its window is closed. To try it, build it from source.

| Platform | Status |
| --- | --- |
| macOS on Apple silicon | Supported |
| Windows x64 | Supported |
| Linux x64: Ubuntu and Fedora | Supported |
| Linux arm64, and Linux desktops other than GNOME | Unverified |
| macOS on Intel | Unsupported |

Supported means the project develops and tests there.

## Build from source

[CONTRIBUTING.md](CONTRIBUTING.md#set-up-a-checkout) lists what each operating system needs. Then, from the repository root:

```sh
cargo run -p vnilink-workbench    # builds and starts the application
cargo test --workspace --exclude vnilink-linux --exclude vnilink-windows    # on macOS
```

On Linux and Windows, exclude the other two systems' backends instead (`vnilink-macos` and one of `vnilink-linux`, `vnilink-windows`).

On a Mac, `cargo xtask bundle` builds `target/bundle/macos/VniLink.app`, signed ad-hoc for this computer; `--dmg` adds a disk image, `--dev` makes a "VniLink Dev" that keeps a development build's installation instead of the release's, and `cargo xtask help` lists signing and notarization options. There are no installers for Windows and Linux yet.

## Contributing

Contributions are welcome: code, bug reports, testing on your platform, documentation and design. Start with [CONTRIBUTING.md](CONTRIBUTING.md) and follow the [Code of Conduct](CODE_OF_CONDUCT.md). Report vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes.

## License

VniLink is licensed under the [GNU Affero General Public License, version 3 only](LICENSE). Anyone who uses a modified version over a network is entitled to its source, as section 13 of the license provides.

`vendor/` holds third-party sources under their own licenses, and the line icons are Phosphor's (MIT). Each source file states its license, and `cargo test` verifies it; [REUSE.toml](REUSE.toml) covers files that cannot carry a notice.
