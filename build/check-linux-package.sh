#!/usr/bin/env bash
# ---------------------------------------------------------------------------------------------
# Copyright (c) 2026 Sudosy Labs. All rights reserved.
# Licensed under the GNU Affero General Public License, version 3 only.
# See LICENSE in the project root for license information.
# SPDX-License-Identifier: AGPL-3.0-only
# ---------------------------------------------------------------------------------------------

# Install, start and remove a DEB or RPM package, as root on a throwaway system of its own kind:
# build/check-linux-package.sh <package file> <channel>.
set -euo pipefail
package=$(realpath "$1")
case "$2" in
    stable) stem=skywalk; id=fr.sudosy.skywalk ;;
    pre)    stem=skywalk-pre; id=fr.sudosy.skywalk.pre ;;
    dev)    stem=skywalk-dev; id=fr.sudosy.skywalk.dev ;;
    *) exit 2 ;;
esac
case "$package" in
    *.deb) apt-get install -y --no-install-recommends "$package" \
               dbus-daemon fonts-dejavu-core libgl1-mesa-dri mesa-vulkan-drivers xauth xvfb
           remove=(apt-get remove -y "$stem") ;;
    *.rpm) dnf install -y --setopt=install_weak_deps=False "$package" \
               dbus-daemon dejavu-sans-fonts mesa-dri-drivers mesa-vulkan-drivers xorg-x11-server-Xvfb xorg-x11-xauth
           rpm --verify "$stem"
           remove=(dnf remove -y "$stem") ;;
    *) exit 2 ;;
esac
libraries=$(ldd "/usr/bin/$stem")
if grep 'not found' <<< "$libraries"; then
    echo "$package does not install every library the program needs" >&2
    exit 1
fi
for file in "applications/$id.desktop" "mime/packages/$id.xml" \
    "icons/hicolor/scalable/apps/$stem.svg" "$stem/licenses/skywalk.txt" \
    "$stem/relink/source/Cargo.toml"; do
    test -s "/usr/share/$file"
done
# On sample computers, so it opens no installation and needs no keyring.
settings=$(mktemp -d)
timeout 60 dbus-run-session -- xvfb-run -a "$stem" --devices list --user-data "$settings" --quit-after 5
"${remove[@]}"
for path in "/usr/bin/$stem" "/usr/share/$stem" "/usr/share/applications/$id.desktop"; do
    if [[ -e "$path" ]]; then
        echo "$path is still there after removing the package" >&2
        exit 1
    fi
done
echo "$package installs, starts and removes"
