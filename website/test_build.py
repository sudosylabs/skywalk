# ---------------------------------------------------------------------------------------------
# Copyright (c) 2026 Sudosy Labs. All rights reserved.
# Licensed under the GNU Affero General Public License, version 3 only.
# See LICENSE in the project root for license information.
# SPDX-License-Identifier: AGPL-3.0-only
# ---------------------------------------------------------------------------------------------

"""python3 -m unittest discover -s website"""

import re
import tempfile
import unittest
from pathlib import Path

import build
from build import release, sample


class Website(unittest.TestCase):
    def site(self, *releases, site="https://example.com"):
        with tempfile.TemporaryDirectory() as folder:
            output = Path(folder) / "site"
            build.build(list(releases), site, output)
            files = {path.name for path in output.iterdir()}
            pages = {path.stem: path.read_text() for path in output.glob("*.html")}
        for name, text in pages.items():
            self.assertNotIn("{{", text, name)
            for address in re.findall(r'(?:href|src)="([^"]+)"', text):
                if not re.match(r"https:|mailto:|#", address):
                    self.assertIn(address, files, f"{name} leads to a file the site doesn't have")
        return pages

    def test_a_first_pre_release_is_the_download(self):
        pages = self.site(sample("0.1.0", "pre"))
        self.assertIn("This is a pre-release", pages["index"])
        self.assertIn("Skywalk Pre-release 0.1.0. There is no stable version yet", pages["download"])
        self.assertIn("sudo apt install ./Skywalk-Pre-release-0.1.0-linux-amd64.deb<", pages["download"])
        self.assertIn("/download/v0.1.0-pre/Skywalk-Pre-release-0.1.0-win-x64.exe", pages["download"])

    def test_a_stable_release_takes_over_from_its_pre_release(self):
        pages = self.site(sample("0.1.0", "pre"), sample("0.1.0", "stable"))
        self.assertNotIn("re-release", pages["index"] + pages["download"])
        self.assertIn("sudo dnf install ./Skywalk-0.1.0-linux-x86_64.rpm<", pages["download"])

    def test_a_pre_release_that_is_ahead_has_its_own_section(self):
        download = self.site(sample("0.1.0", "stable"), sample("0.2.0", "pre"))["download"]
        self.assertIn("<p>Skywalk 0.1.0. You need it", download)
        self.assertIn("Skywalk Pre-release 0.2.0 has changes", download)
        self.assertIn("/download/v0.2.0-pre/SHA256SUMS", download)

    def test_a_release_without_one_of_its_files_is_not_offered(self):
        partial = sample("0.1.0", "stable")
        del partial["assets"][0]
        for releases in ([], [partial]):
            with self.assertRaises(release.Refused):
                build.page_values(releases)

    def test_a_shared_link_shows_the_picture_at_its_full_address(self):
        pages = self.site(sample("0.1.0", "pre"), site="https://example.com/skywalk/")
        self.assertIn('content="https://example.com/skywalk/og.png"', pages["guide"])
        self.assertIn('content="https://example.com/skywalk/guide.html"', pages["guide"])


if __name__ == "__main__":
    unittest.main()
