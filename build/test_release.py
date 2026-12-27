# ---------------------------------------------------------------------------------------------
# Copyright (c) 2026 Sudosy Labs. All rights reserved.
# Licensed under the GNU Affero General Public License, version 3 only.
# See LICENSE in the project root for license information.
# SPDX-License-Identifier: AGPL-3.0-only
# ---------------------------------------------------------------------------------------------

"""python3 -m unittest discover -s build"""

import tempfile
import unittest
from pathlib import Path

import release


def out(tag, prerelease=None, draft=False):
    return {
        "tag_name": tag,
        "draft": draft,
        "prerelease": tag.endswith("-pre") if prerelease is None else prerelease,
    }


VNILINK = out("v0.0.1", prerelease=True)


class Plan(unittest.TestCase):
    def refuses(self, version, channel, *releases):
        with self.assertRaises(release.Refused):
            release.plan(version, channel, [VNILINK, *releases])

    def test_a_version_comes_out_as_a_pre_release_and_then_as_stable(self):
        self.assertEqual(release.plan("0.1.0", "pre", [VNILINK]), "v0.1.0-pre")
        self.assertEqual(release.plan("0.1.0", "stable", [VNILINK, out("v0.1.0-pre")]), "v0.1.0")

    def test_a_stable_release_needs_no_pre_release(self):
        self.assertEqual(release.plan("0.1.0", "stable", [VNILINK]), "v0.1.0")

    def test_pre_releases_go_on_after_a_stable_one(self):
        self.assertEqual(release.plan("0.2.0", "pre", [out("v0.1.0"), out("v0.1.0-pre")]), "v0.2.0-pre")

    def test_a_version_that_is_out_needs_raising(self):
        self.refuses("0.0.1", "pre")
        self.refuses("0.1.0", "pre", out("v0.1.0-pre"))
        self.refuses("0.1.0", "pre", out("v0.1.0"))
        self.refuses("0.1.0", "stable", out("v0.1.0"))
        self.refuses("0.9.0", "stable", out("v0.10.0"))

    def test_an_unfinished_draft_is_not_added_to(self):
        self.refuses("0.1.0", "pre", out("v0.1.0-pre", draft=True))

    def test_a_version_needs_three_numbers(self):
        self.refuses("0.1.0-pre", "stable")


class Newest(unittest.TestCase):
    def test_versions_compare_as_numbers_and_only_public_releases_count(self):
        releases = [out("v0.9.0"), out("v0.10.0"), out("v0.11.0", draft=True), out("v0.12.0-pre"), VNILINK]
        self.assertEqual(release.newest(releases, "stable")["tag_name"], "v0.10.0")
        self.assertEqual(release.newest(releases, "pre")["tag_name"], "v0.12.0-pre")

    def test_vnilink_is_not_a_release_of_skywalk(self):
        self.assertIsNone(release.newest([VNILINK], "stable"))
        self.assertIsNone(release.newest([VNILINK], "pre"))


class Collect(unittest.TestCase):
    def test_every_file_and_no_other_gets_a_checksum(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            names = sorted(release.files_for("0.1.0", "pre").values())
            self.assertIn("Skywalk-Pre-release-0.1.0-win-x64.exe", names)
            for name in names[:-1]:
                (folder / name).write_text("")
            with self.assertRaises(release.Refused):
                release.collect("0.1.0", "pre", folder)
            (folder / names[-1]).write_text("")
            release.collect("0.1.0", "pre", folder)
            empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
            self.assertEqual(
                (folder / release.CHECKSUMS).read_text(), "".join(f"{empty}  {name}\n" for name in names)
            )


if __name__ == "__main__":
    unittest.main()
