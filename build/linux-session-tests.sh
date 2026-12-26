#!/usr/bin/env bash
# ---------------------------------------------------------------------------------------------
# Copyright (c) 2026 Sudosy Labs. All rights reserved.
# Licensed under the GNU Affero General Public License, version 3 only.
# See LICENSE in the project root for license information.
# SPDX-License-Identifier: AGPL-3.0-only
# ---------------------------------------------------------------------------------------------

# The ignored skywalk-linux tests that need a D-Bus session and an X server of
# their own: the power inhibitors and the screen-sharing portal against fake
# services on the bus, and the XFixes cursor on Xvfb. A desktop's own session
# would answer them, so the plain test run leaves them out. One at a time: two
# own the same bus name, and one expects no GNOME service where another serves it.
# The packages are those of the plain test run: naming skywalk-linux alone would
# resolve other features and build the dependencies and native codecs again.

set -euo pipefail
export SKYWALK_TEST_X11=private SKYWALK_TEST_PORTAL_BUS=private
exec dbus-run-session -- xvfb-run -a -s '-screen 0 1280x1024x24' \
    cargo test --locked --workspace --exclude skywalk-macos --exclude skywalk-windows --lib \
    -- --ignored --exact --test-threads=1 \
    power::bus_tests::private_bus_missing_gnome_uses_standard_screensaver_path \
    power::bus_tests::a_display_inhibition_is_released_from_the_runtime_itself \
    power::bus_tests::private_bus_cookie_and_fd_are_released_independently \
    wayland::tests::real_portal_notify_transport_preserves_all_events \
    tests::x11_tests::real_xfixes_cursor_is_independent_from_capture_and_uses_shared_shape_storage
