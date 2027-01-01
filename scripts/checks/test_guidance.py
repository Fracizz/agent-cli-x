"""Check shared guidance against its local references and CI entry points."""

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


class GuidanceTests(unittest.TestCase):
    def test_shared_map(self):
        self.assertEqual((ROOT / "CLAUDE.md").read_text().strip(), "@AGENTS.md")
        guide = (ROOT / "AGENTS.md").read_text()
        self.assertIn(len(guide.splitlines()), range(50, 101))
        ci = (ROOT / ".github/workflows/ci.yml").read_text()
        for block in re.findall(r"```sh\n(.*?)```", guide, re.S):
            for command in block.strip().splitlines():
                self.assertIn(f"- run: {command}\n", ci)
        for path in re.findall(r"`((?:src|desktop|tests|deploy)/[\w./-]+)`", guide):
            self.assertTrue((ROOT / path).exists(), path)

    def test_local_links(self):
        for doc in (ROOT / "AGENTS.md", ROOT / "docs/development.md"):
            for target in re.findall(r"\]\(([^)]+)\)", doc.read_text()):
                if "://" in target:
                    continue
                path, _, anchor = target.partition("#")
                page = doc.parent / path if path else doc
                self.assertTrue(page.is_file(), target)
                if anchor:
                    headings = re.findall(r"^#+ (.+)$", page.read_text(), re.M)
                    self.assertIn(anchor, [h.lower().replace(" ", "-") for h in headings])
