"""Posts a published release to the Clancy Discord: a release to the releases channel, a test
build (pre-release) to the testers' forum channel. A draft is never posted.

The release notes' "What's new" (English) and "Novidades" (Portuguese) parts go in as two
embeds. A release adds the download links and a link to every change on GitHub; a test build
is a new forum post that says how to get it and what to report, and mentions the testers' role.
Run by .github/workflows/release-discord.yml with the release as JSON (the event's `release`,
or `gh api` for a release posted again by hand). The webhooks come from the secrets
DISCORD_RELEASE_WEBHOOK (releases) and DISCORD_TESTERS_WEBHOOK (test builds; never posted to
the releases channel instead), the role's id from DISCORD_TESTERS_ROLE (no mention without
it). `--dry-run` prints the message instead of sending it.

    python3 tools/release_discord.py release.json [--dry-run]
"""

import json
import os
import re
import sys
import urllib.request

# An embed's text, kept under Discord's 4096 with room for the link that follows a cut.
# (Discord takes 6000 characters in all of a message's embeds: the two languages, their links
# and the downloads.)
MOST = 2500
RED = 0xE53935
GREEN = 0x2E7D32
# The fields a post has: the only names of Discord's answer that are printed.
FIELDS = ("thread_name", "content", "embeds", "allowed_mentions", "applied_tags")
# Discord's numbers for a webhook that is not where this tool needs it.
HINTS = {
    10015: "the webhook was deleted",
    220001: "the webhook is of a forum channel, which needs a post's title",
    220003: "the webhook is not of a forum channel: move it to the testers' forum",
}
ISSUES = "https://github.com/ka1qux/clancy-larp/issues/new/choose"


def part(body: str, start: str, end: str) -> str:
    """The notes from the heading that begins with `start`, or that ends with `end` (a test
    build's: "Clancy 2.1.0-test.1 (test build)"), to the next heading of any level (`## ...` or
    `### ...`), without the heading itself."""
    lines = body.replace("\r\n", "\n").split("\n")
    out, inside = [], False
    for line in lines:
        if line.startswith("## ") and (line[3:].startswith(start) or line.rstrip().endswith(end)):
            inside = True
            continue
        if inside and re.match(r"#{2,3} ", line):
            break
        if inside and line.strip() == "---":
            break
        if inside:
            out.append(line)
    return "\n".join(out).strip()


def cut(text: str, url: str, more: str) -> str:
    if len(text) <= MOST:
        return text
    head = text[:MOST]
    # End at a line break, not inside a word or a link.
    head = head[: head.rfind("\n")] if "\n" in head else head
    return f"{head}\n\n[{more}]({url})"


def news(version: str, release: dict) -> list:
    """The two embeds of what is new, Portuguese then English."""
    url = release["html_url"]
    body = release.get("body") or ""
    english = part(body, "What's new", "(test build)") or "See the release notes on GitHub."
    portuguese = part(body, "Novidades", "(versão de teste)") or "Veja as notas da versão no GitHub."
    return [
        {
            "title": f"Clancy {version}: o que há de novo",
            "url": url,
            "color": RED,
            "description": cut(portuguese, url, "Todas as novidades no GitHub"),
        },
        {
            "title": f"Clancy {version}: what's new",
            "url": url,
            "color": GREEN,
            "description": cut(english, url, "Everything on GitHub"),
        },
    ]


def message(release: dict) -> dict:
    version = release["tag_name"].lstrip("v")
    url = release["html_url"]
    # Windows first, then Linux.
    zips = sorted((a for a in release.get("assets", []) if a["name"].endswith(".zip")), key=lambda a: "linux" in a["name"])
    links = " · ".join(f"[{a['name']}]({a['browser_download_url']})" for a in zips)
    embeds = news(version, release)
    downloads = {
        "title": "Download",
        "url": url,
        "color": RED,
        "description": (
            (links + "\n\n" if links else "")
            + "Quem já tem a Clancy: o launcher mostra a atualização no Início, é um clique. "
            "Todas as mudanças / every change: " + url
        ),
    }
    embeds.append(downloads)
    return {
        "content": f"**Clancy {version} saiu! · Clancy {version} is out!**",
        "embeds": embeds,
        "allowed_mentions": {"parse": []},
    }


def testers_message(release: dict, role: str) -> dict:
    """A test build's forum post; `role` is the testers' role id, mentioned where it is all digits."""
    version = release["tag_name"].lstrip("v")
    role = role.strip()
    mentioned = re.fullmatch(r"[0-9]+", role) is not None
    content = (
        (f"<@&{role}>\n" if mentioned else "")
        + f"**Clancy {version}: a versão de teste saiu.**\n"
        "No launcher: ligue Configurações > Versões de teste e atualize.\n"
        "Responda neste post se ficou melhor, pior ou igual, com a placa de vídeo e o processador.\n"
        "Para relatar um travamento ou um crash, mande o zip (Suporte > Gerar zip) numa issue no GitHub, não aqui: "
        f"<{ISSUES}>\n\n"
        f"**Clancy {version}: the test build is out.**\n"
        "In the launcher: turn on Settings > Test builds and update.\n"
        "Reply in this post whether it got better, worse or the same, with your graphics card and processor.\n"
        "To report a freeze or a crash, send the zip (Support > Make zip) in a GitHub issue, not here: "
        f"<{ISSUES}>"
    )
    mentions = {"parse": []}
    if mentioned:
        mentions["roles"] = [role]
    return {
        # A forum channel's webhook has to open a post: its title.
        "thread_name": f"Clancy {version}"[:100],
        "content": content,
        "embeds": news(version, release),
        "allowed_mentions": mentions,
    }


def refusal(error: Exception) -> str:
    """What Discord's answer says is wrong: its own number and the names of the fields it
    refused. Its sentences are left out, as an error's words may carry the webhook's address."""
    try:
        answer = json.loads(error.read())
    except Exception:
        return ""
    if not isinstance(answer, dict):
        return ""
    said = []
    code = answer.get("code")
    if type(code) is int:
        said.append(f"Discord's code {code}")
        if code in HINTS:
            said.append(HINTS[code])
    # The fields: of `errors` (nested) or, in a webhook's shorter answer, the keys themselves.
    fields = answer.get("errors") if isinstance(answer.get("errors"), dict) else answer
    names = sorted(name for name in fields if name in FIELDS)
    if names:
        said.append("fields: " + ", ".join(names))
    return "; ".join(said)


def main() -> int:
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    dry = "--dry-run" in sys.argv
    with open(args[0], encoding="utf-8") as f:
        release = json.load(f)
    if release.get("draft"):
        print("a draft: not posted")
        return 0
    # A test build's tag has a suffix (v2.1.0-test.1), a release's has none. Where the tag and
    # GitHub's mark disagree, one of them is a mistake: posted nowhere.
    if ("-" in release["tag_name"]) != bool(release.get("prerelease")):
        print(f"::warning::{release['tag_name']}: its tag and its pre-release mark disagree, so it was not posted to Discord")
        return 0
    # The notes of a test build under a release's tag and mark: the same mistake.
    test_notes = any(
        line.startswith("## ") and line.rstrip().endswith(("(test build)", "(versão de teste)"))
        for line in (release.get("body") or "").splitlines()
    )
    if test_notes and not release.get("prerelease"):
        print(f"::warning::{release['tag_name']}: a test build's notes on a release, so it was not posted to Discord")
        return 0
    if release.get("prerelease"):
        payload = testers_message(release, os.environ.get("DISCORD_TESTERS_ROLE", ""))
        secret, what = "DISCORD_TESTERS_WEBHOOK", "test build"
    else:
        payload = message(release)
        secret, what = "DISCORD_RELEASE_WEBHOOK", "release"
    if dry:
        print(json.dumps(payload, ensure_ascii=False, indent=2))
        return 0
    hook = os.environ.get(secret, "").strip()
    if not hook:
        print(f"::warning::{secret} is not set: the {what} was not posted to Discord")
        return 0
    try:
        request = urllib.request.Request(
            hook,
            data=json.dumps(payload).encode("utf-8"),
            headers={"Content-Type": "application/json", "User-Agent": "clancy-release-post"},
            method="POST",
        )
        with urllib.request.urlopen(request, timeout=30) as response:
            print(f"posted to Discord: HTTP {response.status}")
    except Exception as error:
        # The kind of failure alone: an error's words may carry the webhook's address.
        code = getattr(error, "code", "")
        why = refusal(error)
        print(f"::error::the {what} was not posted to Discord: {type(error).__name__} {code}".rstrip() + (f" ({why})" if why else ""))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
