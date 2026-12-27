#!/usr/bin/env python3
# ---------------------------------------------------------------------------------------------
# Copyright (c) 2026 Sudosy Labs. All rights reserved.
# Licensed under the GNU Affero General Public License, version 3 only.
# See LICENSE in the project root for license information.
# SPDX-License-Identifier: AGPL-3.0-only
# ---------------------------------------------------------------------------------------------

"""Builds the website into target/website.

    website/build.py --sample               with made-up releases, to look at while editing
    website/build.py --releases <file> --site <address>
                                            with GitHub's, as the release workflow does

A version, a download or a command that names a file is never typed into a page: each comes
from the release's own files, and the build stops if one is missing. The site offers the newest
stable release, and the newest pre-release while it is ahead of it.
"""

import argparse
import json
import re
import shutil
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "build"))
import release  # noqa: E402

REPOSITORY = "https://github.com/sudosylabs/skywalk"
RELEASES = f"{REPOSITORY}/releases"
SUPPORT = "support@sudosy.fr"
SUMMARY = "Use your other computer from this one. Mac, Windows and Linux."
PAGES = {
    "index": ("Skywalk", SUMMARY),
    "download": ("Download · Skywalk", "Download Skywalk for Mac, Windows and Linux."),
    "guide": ("Guide · Skywalk", "Pair two computers, choose what to share, and fix problems."),
    "privacy": ("Privacy · Skywalk", "What Skywalk sends, who can see it, and what stays on your computer."),
}


def fill(text, values):
    """Puts each value in place of its {{name}}; an unknown name is a mistake in a page."""
    return re.sub(r"\{\{(\w+)\}\}", lambda match: values[match[1]], text)


def values_of(published):
    """What a page can say about one release."""
    version, channel = release.read_tag(published["tag_name"])
    version = ".".join(map(str, version))
    links = {asset["name"]: asset["browser_download_url"] for asset in published["assets"]}
    files = release.files_for(version, channel) | {"checksums": release.CHECKSUMS}
    missing = [name for name in files.values() if name not in links]
    if missing:
        raise release.Refused(f"{published['tag_name']} has no {', '.join(missing)}.")
    values = {"app": release.NAMES[channel], "version": version, "releases": RELEASES}
    for system, name in files.items():
        values |= {f"{system}_file": name, f"{system}_link": links[name]}
    return values


def part(name, values):
    return "\n" + fill((HERE / "parts" / name).read_text(), values)


def page_values(releases):
    stable = release.newest(releases, "stable")
    pre = release.newest(releases, "pre")
    if stable:
        values = values_of(stable)
        ahead = pre and release.read_tag(pre["tag_name"])[0] > release.read_tag(stable["tag_name"])[0]
        return values | {
            "early": "",
            "intro": f"<p>{values['app']} {values['version']}. You need it on both computers.</p>",
            "pre_release": part("pre-release.html", values_of(pre)) if ahead else "",
        }
    if not pre:
        raise release.Refused("There is no release to offer.")
    values = values_of(pre)
    return values | {
        "early": "This is a pre-release, so expect some problems. ",
        "intro": f"<p>{values['app']} {values['version']}. There is no stable version yet, so expect some "
        "problems. You need it on both computers.</p>",
        "pre_release": part("first-pre-release.html", values),
    }


def links(current, items):
    return "".join(
        f'<li><a href="{address}"{" aria-current=" + chr(34) + "page" + chr(34) if address == current else ""}>'
        f"{words}</a></li>\n"
        for address, words in items
    )


def preview(address, title, summary, site):
    """What a shared link shows. Its picture needs a full address, so a sample has none."""
    tags = {"site_name": "Skywalk", "type": "website", "title": title, "description": summary}
    if site:
        tags |= {
            "url": f"{site}/{'' if address == 'index.html' else address}",
            "image": f"{site}/og.png",
            "image:width": "1200",
            "image:height": "630",
            "image:alt": "A Windows computer open in Skywalk on a Mac",
        }
    head = "".join(f'<meta property="og:{name}" content="{content}">\n' for name, content in tags.items())
    return head + ('<meta name="twitter:card" content="summary_large_image">\n' if site else "")


def page(name, values, site):
    title, summary = PAGES[name]
    address = f"{name}.html"
    body, _, script = fill((HERE / "pages" / address).read_text(), values).partition("<script>")
    # The home page's name is its heading; elsewhere it leads back there.
    skywalk = "<h1>Skywalk</h1>" if name == "index" else '<p><a href="index.html">Skywalk</a></p>'
    top = links(address, [("download.html", "Download"), ("guide.html", "Guide")])
    bottom = links(
        address, [(f"mailto:{SUPPORT}", SUPPORT), (REPOSITORY, "GitHub"), ("privacy.html", "Privacy")]
    )
    return f"""<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>{title}</title>
<meta name="description" content="{summary}">
<meta name="viewport" content="width=device-width, initial-scale=1">
{preview(address, title, summary, site)}<link rel="stylesheet" href="style.css">
</head>
<body>
<header>
{skywalk}
<ul>
{top}</ul>
</header>

{body.strip()}

<footer>
<p>Sudosy Labs</p>
<ul>
{bottom}</ul>
</footer>
{"<script>" + script if script else ""}</body>
</html>
"""


def sample(version, channel):
    tag = release.tag_for(version, channel)
    names = [*release.files_for(version, channel).values(), release.CHECKSUMS]
    return {
        "tag_name": tag,
        "draft": False,
        "prerelease": channel == "pre",
        "assets": [{"name": name, "browser_download_url": f"{RELEASES}/download/{tag}/{name}"} for name in names],
    }


def build(releases, site, output):
    values = page_values(releases)
    pages = {f"{name}.html": page(name, values, site.rstrip("/")) for name in PAGES}
    shutil.rmtree(output, ignore_errors=True)
    shutil.copytree(HERE / "images", output)
    shutil.copy(HERE / "style.css", output)
    for name, text in pages.items():
        (output / name).write_text(text)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--sample", action="store_true")
    source.add_argument("--releases", type=Path)
    parser.add_argument("--site", default="")
    options = parser.parse_args()
    if options.releases and not options.site:
        parser.error("--releases needs --site")
    releases = [sample("0.1.0", "pre")] if options.sample else json.loads(options.releases.read_text())
    output = HERE.parent / "target/website"
    try:
        build(releases, options.site, output)
    except release.Refused as refusal:
        sys.exit(str(refusal))
    print(output)


if __name__ == "__main__":
    main()
