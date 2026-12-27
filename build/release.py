#!/usr/bin/env python3
# ---------------------------------------------------------------------------------------------
# Copyright (c) 2026 Sudosy Labs. All rights reserved.
# Licensed under the GNU Affero General Public License, version 3 only.
# See LICENSE in the project root for license information.
# SPDX-License-Identifier: AGPL-3.0-only
# ---------------------------------------------------------------------------------------------

"""What a release is: its tag, its files, and whether it may be made now.

The version is Cargo.toml's. A stable release of 0.2.0 is tagged v0.2.0, and a pre-release
v0.2.0-pre, so a version can come out as Skywalk Pre-release first and as Skywalk later. The
release workflow runs this file, and website/build.py reads releases through it.

    build/release.py plan <stable|pre> <releases.json>
    build/release.py collect <stable|pre> <folder>
"""

import hashlib
import json
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
NAMES = {"stable": "Skywalk", "pre": "Skywalk Pre-release"}
# How the name of each file people download ends; crates/skywalk-xtask names them.
SYSTEMS = {
    "mac": "mac-arm64.dmg",
    "windows": "win-x64.exe",
    "deb": "linux-amd64.deb",
    "rpm": "linux-x86_64.rpm",
}
CHECKSUMS = "SHA256SUMS"
TAG = re.compile(r"v(\d+)\.(\d+)\.(\d+)(-pre)?")


class Refused(Exception):
    """A release that must not go on, and why."""


def read_tag(tag):
    """The version and channel a tag names, or None for a tag that is not a release's."""
    match = TAG.fullmatch(tag)
    if not match:
        return None
    return tuple(int(part) for part in match.groups()[:3]), "pre" if match[4] else "stable"


def tag_for(version, channel):
    return f"v{version}-pre" if channel == "pre" else f"v{version}"


def files_for(version, channel):
    """The names of a release's files, by system."""
    name = NAMES[channel].replace(" ", "-")
    return {system: f"{name}-{version}-{ending}" for system, ending in SYSTEMS.items()}


def newest(releases, channel):
    """The newest public release of a channel, or None. v0.0.1 is VniLink's, from before
    Skywalk: GitHub marks it a pre-release and its tag does not, so it belongs to neither."""
    found = [
        (read_tag(release["tag_name"])[0], release)
        for release in releases
        if not release["draft"]
        and (read_tag(release["tag_name"]) or (None, None))[1] == channel
        and release["prerelease"] == (channel == "pre")
    ]
    return max(found, key=lambda item: item[0])[1] if found else None


def workspace_version():
    with open(ROOT / "Cargo.toml", "rb") as file:
        return tomllib.load(file)["workspace"]["package"]["version"]


def plan(version, channel, releases):
    """The tag for this version, unless it could not follow what is already out."""
    tag = tag_for(version, channel)
    read = read_tag(tag)
    # The channel is chosen by the workflow, so a version that names one itself is a mistake.
    if not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise Refused(f"Cargo.toml's version is {version}. A release needs three numbers, such as 0.1.0.")
    for release in releases:
        earlier = read_tag(release["tag_name"])
        if release["tag_name"] == tag:
            state = "is an unfinished draft. Delete it on GitHub first" if release["draft"] else "is already out"
            raise Refused(f"{tag} {state}.")
        # A pre-release is of what comes next, so nothing out may be as new. A stable release
        # may follow its own pre-release.
        if earlier and (channel == "pre" or earlier[1] == "stable") and earlier[0] >= read[0]:
            raise Refused(
                f"{release['tag_name']} is out, and {version} is not newer. "
                "Raise the version in Cargo.toml first."
            )
    return tag


def collect(version, channel, folder):
    """Checks that the folder holds the release's files and nothing else, and adds their checksums."""
    expected = sorted(files_for(version, channel).values())
    found = sorted(path.name for path in folder.iterdir())
    if found != expected:
        raise Refused(f"The release should have {', '.join(expected)}. The builds made {', '.join(found)}.")
    lines = []
    for name in expected:
        with open(folder / name, "rb") as file:
            lines.append(f"{hashlib.file_digest(file, 'sha256').hexdigest()}  {name}\n")
    (folder / CHECKSUMS).write_text("".join(lines))


def main(arguments):
    match arguments:
        case ["plan", channel, releases] if channel in NAMES:
            version = workspace_version()
            tag = plan(version, channel, json.loads(Path(releases).read_text()))
            print(f"tag={tag}\ntitle={NAMES[channel]} {version}")
        case ["collect", channel, folder] if channel in NAMES:
            collect(workspace_version(), channel, Path(folder))
        case _:
            raise Refused(__doc__)


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except Refused as refusal:
        sys.exit(str(refusal))
