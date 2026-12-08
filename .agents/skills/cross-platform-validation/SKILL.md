---
name: cross-platform-validation
description: "Choose and run the environments a change needs beyond this computer (the Linux container, a Windows machine, a Mac, real desktops, two computers) and say what each run proves. Use when a change touches native code, the workbench's platform layer, the protocol, the build or platform behaviour, and before claiming it works on macOS, Windows or Linux."
---

# Cross-Platform Validation

## Choose environments by affected behavior

VniLink targets macOS, Windows and Linux. Inspect the changed dependency/OS branches and the OS jobs in `.github/workflows/ci.yml` before selecting checks. Shared protocol, native build, session and window-chrome changes require evidence beyond the development OS. Platform-only work exercises that backend and relevant shared contracts, without unrelated matrix runs as a ritual.

| Environment | Establishes | Does not establish |
|---|---|---|
| Native run on the development OS | That OS's application/native behavior exercised | The other OSes' behavior |
| Linux container (`build/containers/Dockerfile.linux`) | Linux compilation, clippy, the workspace tests and the D-Bus/Xvfb session tests | The workbench's window on a real desktop, Wayland portals, GPU availability, physical input/capture/privacy |
| Cross-compile/link | Target compilation, ABI/link compatibility | Target runtime behavior |
| Native Windows CI/VM/machine | Windows runtime scenarios exercised | Physical hardware/interactive desktop behavior absent from the environment |
| Real desktop and two-device tests | OS permissions, hardware and directed interoperability exercised | Untested OS versions, architectures or backends |

## Preflight and reproducibility

Check availability before promising a result. Record OS/version, architecture, target triple, toolchain/profile, desktop/session type and relevant permissions/devices. Read current Cargo manifests, toolchain files, build scripts and CI rather than copying stale package lists.

- **Linux from macOS or Windows:** verify the Docker daemon and the intended image architecture, then `docker build -f build/containers/Dockerfile.linux -t vnilink-linux .` and `docker run --rm -v "$PWD:/source:ro" vnilink-linux`, which copies the checkout and runs fmt, clippy, the tests and `build/linux-session-tests.sh` as an unprivileged user; arguments after the image name run instead (`... vnilink-linux cargo test -p vnilink-linux`). Packages come from `build/packages/debian.txt`, shared with CI. Never reuse the host's `target/`. On a Linux workstation, run natively for desktop behavior and keep the container for the CI baseline.
- **Windows:** the native libraries build for the GNU target with MSYS2's MinGW tools (`build/packages/msys2.txt`, `.cargo/config.toml`): `CARGO_BUILD_TARGET=x86_64-pc-windows-gnu`, `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=gcc`, `CMAKE_GENERATOR="MinGW Makefiles"` and MSYS2's `mingw64\bin` first on `PATH` (the Windows job in `ci.yml` sets the same). A native runner, VM or reachable Windows machine is required for Windows execution; record how it will be reached and which tests can run in its desktop session. Availability of CI configuration is not a successful run.
- **macOS:** off macOS, a Mac or a macOS runner is required. Distinguish synthetic probes, headless checks and interactive permission/hardware behavior. Use temporary test profiles and avoid changing the user's real grants or configuration merely to prepare a test.

Missing environments do not prevent independent implementation or available checks. Finish unaffected work and report exactly what remains unverified. Installing environments, messaging devices or pushing to trigger CI remains subject to the user's scope/authorization.

## Capability and interoperability checks

For affected capabilities, exercise supported and unavailable states, real permission denial/revocation, teardown/reconnect and fallback where applicable. X11 and Wayland are different backends; Windows/macOS versions can change native support. Codec linkage or one probe does not prove every hardware encode/decode path.

For changes affecting peers, select directed host/viewer pairs that cover changed sender and receiver behavior, negotiation and compatibility. Full integration/release validation covers all six cross-OS directions: Mac→Windows, Windows→Mac, Mac→Linux, Linux→Mac, Windows→Linux, Linux→Windows. Record direction and roles explicitly. Container loopback is not a substitute for real device interoperability. Privacy, restart/shutdown and disruptive permission tests need an isolated or authorized target; describe unperformed checks accurately.

## Completion evidence

Follow `unit-tests` for test selection. Report command/scenario, actual outcome and environment, separating compile/link, runtime, hardware and two-device evidence. List ignored/manual tests affecting the change. Respect an explicit user request not to watch CI; report the run link and pending evidence instead of polling to completion.
