"""Tests of release_discord.py: what is posted and where. No network.

    python3 tools/test_release_discord.py
"""

import contextlib
import importlib.util
import io
import json
import os
import tempfile
import unittest
from unittest import mock

# Loaded by its path, so that it is found however the interpreter was started.
_spec = importlib.util.spec_from_file_location("release_discord", os.path.join(os.path.dirname(os.path.abspath(__file__)), "release_discord.py"))
post = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(post)

# Addresses that resolve nowhere.
RELEASES = "https://releases.invalid/hook-secret"
TESTERS = "https://testers.invalid/hook-secret"
BOTH = {"DISCORD_RELEASE_WEBHOOK": RELEASES, "DISCORD_TESTERS_WEBHOOK": TESTERS, "DISCORD_TESTERS_ROLE": "123456789012345678"}


def release(tag="v2.1.0", **more):
    url = f"https://github.com/ka1qux/clancy-larp/releases/tag/{tag}"
    return {
        "tag_name": tag,
        "html_url": url,
        "body": "## What's new\n- Faster.\n\n## Novidades\n- Mais rápido.\n",
        "assets": [{"name": "clancy-linux.zip", "browser_download_url": "https://x.invalid/l"}, {"name": "clancy.zip", "browser_download_url": "https://x.invalid/w"}],
        "prerelease": "-" in tag,
        "draft": False,
        **more,
    }


def run(data, env, *flags):
    """main() on `data` with only `env` set: its code, what it printed and what it sent."""
    sent = []

    class Response:
        status = 204

        def __enter__(self):
            return self

        def __exit__(self, *exc):
            return False

    def urlopen(request, timeout):
        sent.append((request.full_url, json.loads(request.data)))
        return Response()

    with tempfile.TemporaryDirectory() as folder:
        path = os.path.join(folder, "release.json")
        with open(path, "w", encoding="utf-8") as f:
            json.dump(data, f)
        said = io.StringIO()
        with mock.patch.dict(os.environ, env, clear=True), mock.patch("sys.argv", ["release_discord.py", path, *flags]):
            with mock.patch("urllib.request.urlopen", urlopen), contextlib.redirect_stdout(said):
                code = post.main()
    return code, said.getvalue(), sent


class Posts(unittest.TestCase):
    def test_a_draft_is_never_posted(self):
        for tag in ("v2.1.0", "v2.1.0-test.1"):
            code, said, sent = run(release(tag, draft=True), BOTH)
            self.assertEqual((code, sent), (0, []))
            self.assertIn("draft", said)

    def test_a_test_build_goes_to_the_testers(self):
        code, said, sent = run(release("v2.1.0-test.1"), BOTH)
        self.assertEqual(code, 0)
        self.assertEqual([url for url, _ in sent], [TESTERS])
        payload = sent[0][1]
        self.assertEqual(payload["thread_name"], "Clancy 2.1.0-test.1")
        self.assertTrue(payload["content"].startswith("<@&123456789012345678>\n"))
        self.assertEqual(payload["allowed_mentions"], {"parse": [], "roles": ["123456789012345678"]})
        content = payload["content"]
        for words in ("Configurações > Versões de teste", "Settings > Test builds", "Suporte > Gerar zip", "Support > Make zip", post.ISSUES):
            self.assertIn(words, content)
        self.assertLess(content.index("versão de teste saiu"), content.index("test build is out"))
        self.assertLessEqual(len(content), 2000)
        self.assertEqual(payload["embeds"], post.news("2.1.0-test.1", release("v2.1.0-test.1")))
        self.assertEqual([e["description"] for e in payload["embeds"]], ["- Mais rápido.", "- Faster."])
        self.assertNotIn("hook-secret", said)

    def test_the_news_of_a_test_builds_own_headings_are_posted(self):
        body = (
            "Português abaixo.\n\n## Clancy 2.1.0-test.1 (test build)\n\nFewer freezes.\n\n### How to test\nPlay.\n\n"
            "## Clancy 2.1.0-test.1 (versão de teste)\n\nMenos travadas.\n"
        )
        _, _, sent = run(release("v2.1.0-test.1", body=body), BOTH)
        said = [e["description"] for e in sent[0][1]["embeds"]]
        self.assertEqual(said, ["Menos travadas.", "Fewer freezes."])

    def test_a_tag_and_a_mark_that_disagree_are_posted_nowhere(self):
        for data in (release("v2.1.0-test.1", prerelease=False), release("v2.1.0", prerelease=True)):
            code, said, sent = run(data, BOTH)
            self.assertEqual((code, sent), (0, []))
            self.assertIn("::warning::", said)

    def test_a_test_builds_notes_on_a_release_are_posted_nowhere(self):
        for heading in ("Clancy 2.1.0 (test build)", "Clancy 2.1.0 (versão de teste)"):
            data = release("v2.1.0", prerelease=False, body=f"## {heading}\n\nFewer freezes.\n")
            code, said, sent = run(data, BOTH)
            self.assertEqual((code, sent), (0, []))
            self.assertIn("::warning::", said)

    def test_the_labels_are_the_launchers(self):
        texts = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "apps", "clancy-launcher", "texts")
        content = post.testers_message(release("v2.1.0-test.1"), "")["content"]
        for lang in ("en", "pt"):
            with open(os.path.join(texts, f"{lang}.txt"), encoding="utf-8") as f:
                t = dict(line.rstrip("\n").split(" = ", 1) for line in f if " = " in line)
            self.assertIn(f"{t['tab_settings']} > {t['upd_tests']}", content)
            self.assertIn(f"{t['tab_support']} > {t['b_zip']}", content)

    def test_the_post_title_is_at_most_100_characters(self):
        payload = post.testers_message(release("v2.1.0-test." + "1" * 200), "")
        self.assertEqual(len(payload["thread_name"]), 100)

    def test_a_release_is_posted_as_before(self):
        code, _, sent = run(release(), BOTH)
        self.assertEqual(code, 0)
        self.assertEqual([url for url, _ in sent], [RELEASES])
        payload = sent[0][1]
        url = release()["html_url"]
        self.assertEqual(
            payload,
            {
                "content": "**Clancy 2.1.0 saiu! · Clancy 2.1.0 is out!**",
                "embeds": [
                    {"title": "Clancy 2.1.0: o que há de novo", "url": url, "color": post.RED, "description": "- Mais rápido."},
                    {"title": "Clancy 2.1.0: what's new", "url": url, "color": post.GREEN, "description": "- Faster."},
                    {
                        "title": "Download",
                        "url": url,
                        "color": post.RED,
                        "description": "[clancy.zip](https://x.invalid/w) · [clancy-linux.zip](https://x.invalid/l)\n\n"
                        "Quem já tem a Clancy: o launcher mostra a atualização no Início, é um clique. "
                        "Todas as mudanças / every change: " + url,
                    },
                ],
                "allowed_mentions": {"parse": []},
            },
        )

    def test_without_its_secret_a_test_build_is_not_posted_anywhere(self):
        code, said, sent = run(release("v2.1.0-test.1"), {"DISCORD_RELEASE_WEBHOOK": RELEASES})
        self.assertEqual((code, sent), (0, []))
        self.assertIn("::warning::DISCORD_TESTERS_WEBHOOK is not set", said)
        self.assertNotIn("hook-secret", said)

    def test_without_its_secret_a_release_is_not_posted_anywhere(self):
        code, said, sent = run(release(), {"DISCORD_TESTERS_WEBHOOK": TESTERS})
        self.assertEqual((code, sent), (0, []))
        self.assertIn("::warning::DISCORD_RELEASE_WEBHOOK is not set", said)

    def test_a_role_id_that_is_not_all_digits_mentions_nobody(self):
        for role in ("", "  ", "everyone", "@everyone", "12a4", "<@&123>", "123,456", "\u0661\u0662"):
            _, _, sent = run(release("v2.1.0-test.1"), {**BOTH, "DISCORD_TESTERS_ROLE": role})
            payload = sent[0][1]
            self.assertEqual(payload["allowed_mentions"], {"parse": []}, role)
            self.assertNotIn("<@", payload["content"], role)

    def test_a_dry_run_prints_and_sends_nothing(self):
        for tag in ("v2.1.0", "v2.1.0-test.1"):
            code, said, sent = run(release(tag), BOTH, "--dry-run")
            self.assertEqual((code, sent), (0, []))
            self.assertIn("embeds", json.loads(said))
            self.assertNotIn("hook-secret", said)

    def test_a_failed_post_does_not_say_the_webhook(self):
        # Not an address at all: the library's own error would quote it.
        code, said, sent = run(release(), {"DISCORD_RELEASE_WEBHOOK": "hook-secret"})
        self.assertEqual((code, sent), (1, []))
        self.assertIn("::error::", said)
        self.assertNotIn("hook-secret", said)


if __name__ == "__main__":
    unittest.main()
