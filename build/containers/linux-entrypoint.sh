#!/usr/bin/env bash
# ---------------------------------------------------------------------------------------------
# Copyright (c) 2026 Sudosy Labs. All rights reserved.
# Licensed under the GNU Affero General Public License, version 3 only.
# See LICENSE in the project root for license information.
# SPDX-License-Identifier: AGPL-3.0-only
# ---------------------------------------------------------------------------------------------

# Copies the read-only checkout from /source and runs the Linux checks as the
# unprivileged user, so builds never write into the checkout mounted from the host.
# Arguments, when given, replace the checks: `docker run ... skywalk-linux cargo test -p skywalk`.

set -euo pipefail
if [[ "${1:-}" != --prepared ]]; then
    mkdir -p /work
    tar -C /source --exclude=target --exclude=./proof --exclude=./dist --exclude=./.build --exclude=./docs --exclude=./.claude -cf - . | tar -C /work -xf -
    chown -R skywalk:skywalk /work /usr/local/cargo/registry /usr/local/cargo/git
    exec runuser -u skywalk -- /usr/local/bin/skywalk-tests --prepared "$@"
fi
shift
cd /work
if [[ $# -gt 0 ]]; then
    exec "$@"
fi
cargo fmt --all --check
cargo clippy --locked --workspace --exclude skywalk-macos --exclude skywalk-windows --all-targets -- -D warnings
cargo test --locked --no-fail-fast --workspace --exclude skywalk-macos --exclude skywalk-windows
./build/linux-session-tests.sh
