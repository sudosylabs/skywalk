#!/usr/bin/env bash
# ---------------------------------------------------------------------------------------------
# Copyright (c) 2026 Sudosy Labs. All rights reserved.
# Licensed under the GNU Affero General Public License, version 3 only.
# See LICENSE in the project root for license information.
# SPDX-License-Identifier: AGPL-3.0-only
# ---------------------------------------------------------------------------------------------

# Build each channel in its own CI job. The relink build gets only the shipped
# source and a fresh target directory, outside the enclosing checkout; RELINK=false
# leaves it out. A release sets SIGNING_IDENTITY and NOTARY_PROFILE; without them
# the signature is ad hoc.
set -euo pipefail
: "${CARGO_TARGET_DIR:?Set an absolute build directory}"
case "$1" in
    stable) name=Skywalk; stem=skywalk; id=fr.sudosy.skywalk; profile=release
            feature=""; flags=(); features=() ;;
    pre)    name="Skywalk Pre-release"; stem=skywalk-pre; id=fr.sudosy.skywalk.pre; profile=release-pre-channel
            feature=pre-channel; flags=(--pre); features=(--features pre-channel) ;;
    dev)    name="Skywalk Dev"; stem=skywalk-dev; id=fr.sudosy.skywalk.dev; profile=release-dev-channel
            feature=dev-channel; flags=(--dev); features=(--features dev-channel) ;;
    *) exit 2 ;;
esac
target=aarch64-apple-darwin
signing=()
if [[ -n "${SIGNING_IDENTITY:-}" ]]; then
    signing=(--sign "$SIGNING_IDENTITY" --notarize "${NOTARY_PROFILE:?Set the notarytool profile}")
fi
cargo xtask bundle --dmg ${signing[@]+"${signing[@]}"} ${flags[@]+"${flags[@]}"}
app="target/bundle/macos/$name.app"
resources="$app/Contents/Resources"
metadata="$resources/relink/build.json"
codesign --verify --strict "$app"
version=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")
image="target/bundle/macos/${name// /-}-$version-mac-arm64.dmg"
test -s "$image"
if [[ -n "${SIGNING_IDENTITY:-}" ]]; then
    # What Gatekeeper asks of a download.
    xcrun stapler validate "$image"
    spctl --assess --type open --context context:primary-signature --verbose "$image"
    spctl --assess --type execute --verbose "$app"
fi
test "$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist")" = "$id"
test "$(plutil -extract CFBundleExecutable raw "$app/Contents/Info.plist")" = "$stem"
test -x "$app/Contents/MacOS/$stem"
test -s "$resources/AppIcon.icns"
program="$CARGO_TARGET_DIR/$target/$profile/skywalk-workbench"
digest=$(shasum -a 256 "$program" | cut -d' ' -f1)
jq -e --arg digest "$digest" --arg target "$target" --arg profile "$profile" --arg channel "$1" \
    '.beforeSigningSha256 == $digest and .target == $target and .profile == $profile and .channel == $channel' \
    "$metadata"
test -s "$resources/licenses/native-codecs/libde265-lgpl.txt"
test -s "$resources/licenses/skywalk.txt"
test -s "$resources/licenses/phosphor-icons.txt"
# Never execute commands extracted from a notice.
args=(--locked --profile "$profile" --target "$target" ${features[@]+"${features[@]}"}
    --target-dir target/relink -p skywalk-workbench --bin skywalk-workbench)
grep -Fx "   cargo build ${args[*]}" "$resources/licenses/native-codecs/native-codecs.txt"
[[ "${RELINK:-true}" == true ]] || exit 0
scratch=$(mktemp -d)
echo "Rebuilding in $scratch"
cp -R "$resources/relink/source" "$scratch/source"
cd "$scratch/source"
unset CARGO_TARGET_DIR GIT_DIR GIT_WORK_TREE
cargo build "${args[@]}" --message-format=json-render-diagnostics > artifacts.jsonl
jq -es --arg feature "$feature" '
    [ .[] | select(.reason == "compiler-artifact" and .target.name == "skywalk-workbench"
        and .executable != null) ] |
    length == 1 and ([.[0].features[] | select(endswith("-channel"))] == (if $feature == "" then [] else [$feature] end))
' artifacts.jsonl
lipo "target/relink/$target/$profile/skywalk-workbench" -verify_arch arm64
