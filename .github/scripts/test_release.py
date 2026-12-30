"""Exercise publishing decisions without a token or network access."""

import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import publish
from assets import checksum, downloads
from version import TAG


class ReleaseTests(unittest.TestCase):
    def test_reject_unknown_version_formats(self):
        for tag in ("v1.0", "v01.2.3", "1.2.3", "v1.2.3-beta", "v1.2.3-preview.1", "v1.2.3-rc.01"):
            self.assertIsNone(TAG.fullmatch(tag), tag)

    def setUp(self):
        self.enterContext(patch.dict(os.environ, GITHUB_REPOSITORY="example/OBudsMgr",
                                    GITHUB_RUN_ID="123", GITHUB_SHA="abc", GITHUB_EVENT_NAME="push"))
        self.gh = self.enterContext(patch.object(publish, "gh"))

    def build(self, tag):
        os.environ["GITHUB_REF"] = f"refs/tags/{tag}"
        dist = Path(self.enterContext(tempfile.TemporaryDirectory()))
        for arch in ("x64", "arm64"):
            for name in downloads(tag[1:], arch).values():
                (dist / name).write_bytes(name.encode())
        hashes = [checksum(path) for path in sorted(dist.iterdir())]
        (dist / "SHA256SUMS").write_text("\n".join(hashes) + "\n", encoding="ascii")
        files, notes = publish.prepare(tag, dist, False)
        self.assertEqual(len(files), 9)
        for path in files:
            self.assertIn(f"/download/{tag}/{path.name}", notes)
        return files, notes

    def test_release_channels_and_verified_uploads(self):
        for suffix in ("", "-alpha.2", "-beta.1", "-rc.1"):
            tag = "v1.2.3" + suffix
            files, notes = self.build(tag)
            draft = dict(id=1, body="<!-- OBudsMgr Actions run 123 at abc -->",
                         prerelease=bool(suffix), draft=True, assets=[])
            assets = [dict(name=p.name, state="uploaded", digest="sha256:" + checksum(p).split()[0])
                      for p in files]
            self.gh.reset_mock()
            self.gh.side_effect = ["abc", "", "", json.dumps(draft), "",
                                   json.dumps(dict(draft, assets=assets)), "abc", "published"]
            publish.publish(tag, files, notes)
            commands = [call.args for call in self.gh.call_args_list if call.args[0] == "release"]
            self.assertEqual([c[1] for c in commands], ["create", "upload", "edit"])
            self.assertIn("--draft", commands[0])
            self.assertIn("--draft=false", commands[-1])
            self.assertIn("--prerelease=" + str(bool(suffix)).lower(), commands[-1])

    def test_refuse_manual_run_moved_tag_or_other_draft(self):
        tag = "v1.0.0"
        files, notes = self.build(tag)
        with patch.dict(os.environ, GITHUB_EVENT_NAME="workflow_dispatch"), self.assertRaises(SystemExit):
            publish.publish(tag, files, notes)
        self.gh.assert_not_called()
        for response in (["different"], ["abc", '{"draft":true,"body":"manual"}']):
            self.gh.side_effect = response
            with self.assertRaises(SystemExit):
                publish.publish(tag, files, notes)
        self.gh.side_effect = ["abc", '{"draft":false,"html_url":"existing"}']
        publish.publish(tag, files, notes)
        self.assertTrue(all(call.args[0] == "api" for call in self.gh.call_args_list))

    def test_do_not_publish_incomplete_upload(self):
        tag = "v1.0.0-beta.1"
        files, notes = self.build(tag)
        draft = json.dumps(dict(id=1, body="<!-- OBudsMgr Actions run 123 at abc -->",
                                prerelease=True, draft=True, assets=[]))
        self.gh.side_effect = ["abc", draft, "", draft]
        with self.assertRaisesRegex(SystemExit, "Uploaded files"):
            publish.publish(tag, files, notes)
        self.assertFalse(any(c.args[:2] == ("release", "edit") for c in self.gh.call_args_list))

    @patch("publish.time.sleep")
    def test_delayed_draft_visibility_only_retries_reads(self, sleep):
        tag = "v1.0.0-alpha.2"
        files, notes = self.build(tag)
        draft = dict(id=1, body="<!-- OBudsMgr Actions run 123 at abc -->",
                     prerelease=True, draft=True, assets=[])
        assets = [dict(name=p.name, state="uploaded", digest="sha256:" + checksum(p).split()[0])
                  for p in files]
        self.gh.side_effect = ["abc", "", "", "", json.dumps(dict(draft, body=None)),
                               json.dumps(draft), "", json.dumps(dict(draft, assets=assets)),
                               "abc", "published"]
        publish.publish(tag, files, notes)
        self.assertEqual([c.args[0] for c in sleep.call_args_list], [1, 2])
        self.assertEqual([c.args[1] for c in self.gh.call_args_list if c.args[0] == "release"],
                         ["create", "upload", "edit"])

    @patch("publish.time.sleep")
    def test_missing_draft_times_out_without_upload(self, sleep):
        tag = "v1.0.0"
        files, notes = self.build(tag)
        self.gh.side_effect = ["abc", "", "created"] + [""] * 6
        with self.assertRaisesRegex(SystemExit, "not visible"):
            publish.publish(tag, files, notes)
        self.assertEqual(sleep.call_count, 5)
        self.assertEqual([c.args[1] for c in self.gh.call_args_list if c.args[0] == "release"],
                         ["create"])
