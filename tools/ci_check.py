#!/usr/bin/env python3
"""Lightweight CI checks for clancy-larp.

Subcommands:
  locales  Validate locale JSON catalogs and key parity.
  version  Validate workspace versions and VERSION consistency.
  clippy   Evaluate cargo clippy JSON diagnostics with a diff-scoped gate.
  scope    Decide which Rust workspaces a CI event needs to build.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
import sys

SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$")
MESSAGE_KEY_RE = re.compile(r"^[a-z0-9_]+(\.[a-z0-9_]+)+$")
REQUIRED_LOCALE_KEYS = {"tag", "name", "messages"}
ALLOWED_LOCALE_KEYS = REQUIRED_LOCALE_KEYS | {"aliases"}

# Paths that trigger root and/or native Windows Rust verification on pull_request events.
BOTH_EXACT = {
    ".github/workflows/ci.yml",
    "tools/ci_check.py",
    "rust-toolchain.toml",
}
BOTH_PREFIXES = (".cargo/",)
ROOT_EXACT = {
    "Cargo.toml",
    "Cargo.lock",
    ".clancy-root",
    "docs/troubleshooting-and-crashes.md",
    "docs/controls.example.ini",
}
ROOT_PREFIXES = ("crates/", "apps/", "shaders/", "locales/")
NATIVE_PREFIXES = ("native/",)


def fail(message: str) -> None:
    print(f"ERROR: {message}", file=sys.stderr)


def _strict_pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key {key!r}")
        result[key] = value
    return result


def _reject_constant(value: str):
    raise ValueError(f"invalid JSON constant {value!r}")


def load_json_strict(path: Path):
    text = path.read_text(encoding="utf-8")
    return json.loads(
        text,
        object_pairs_hook=_strict_pairs,
        parse_constant=_reject_constant,
    )


def validate_locale_dir(directory: Path, label: str) -> list[str]:
    errors: list[str] = []
    if not directory.is_dir():
        return [f"{label}: directory not found: {directory}"]

    files = sorted(directory.glob("*.json"))
    if len(files) < 2:
        errors.append(f"{label}: expected at least 2 *.json locale files, found {len(files)}")

    en_path = directory / "en.json"
    if not en_path.is_file():
        errors.append(f"{label}: missing en.json")
        return errors

    catalogs: dict[str, dict] = {}
    seen_tags: dict[str, str] = {}
    for path in files:
        name = path.name
        try:
            data = load_json_strict(path)
        except (OSError, UnicodeDecodeError, ValueError) as exc:
            errors.append(f"{label}/{name}: invalid UTF-8 JSON: {exc}")
            continue
        if not isinstance(data, dict):
            errors.append(f"{label}/{name}: top-level JSON value must be an object")
            continue

        unknown = sorted(set(data) - ALLOWED_LOCALE_KEYS)
        if unknown:
            errors.append(f"{label}/{name}: unknown top-level key(s): {', '.join(unknown)}")
        for key in sorted(REQUIRED_LOCALE_KEYS):
            if key not in data:
                errors.append(f"{label}/{name}: missing required top-level key {key!r}")

        if "tag" in data:
            tag = data["tag"]
            if not isinstance(tag, str) or not tag.strip():
                errors.append(f"{label}/{name}: 'tag' must be a non-empty string")
            else:
                folded = tag.casefold()
                if folded in seen_tags:
                    errors.append(
                        f"{label}/{name}: duplicate tag {tag!r} (also in {seen_tags[folded]})"
                    )
                else:
                    seen_tags[folded] = name

        if "name" in data:
            locale_name = data["name"]
            if not isinstance(locale_name, str) or not locale_name.strip():
                errors.append(f"{label}/{name}: 'name' must be a non-empty string")

        if "aliases" in data:
            aliases = data["aliases"]
            if not isinstance(aliases, list):
                errors.append(f"{label}/{name}: 'aliases' must be a list of non-empty strings")
            else:
                for idx, alias in enumerate(aliases):
                    if not isinstance(alias, str) or not alias.strip():
                        errors.append(f"{label}/{name}: aliases[{idx}] must be a non-empty string")

        if "messages" in data:
            messages = data["messages"]
            if not isinstance(messages, dict) or not messages:
                errors.append(f"{label}/{name}: 'messages' must be a non-empty object")
            else:
                for key, value in messages.items():
                    if not isinstance(key, str) or not MESSAGE_KEY_RE.fullmatch(key):
                        errors.append(f"{label}/{name}: invalid message key {key!r}")
                    if not isinstance(value, str) or not value.strip():
                        errors.append(f"{label}/{name}: message {key!r} must be a non-empty string")

        catalogs[name] = data

    if en_path.name not in catalogs:
        errors.append(f"{label}: en.json could not be validated")
        return errors

    en_data = catalogs[en_path.name]
    en_tag = en_data.get("tag")
    if en_tag != "en":
        errors.append(f'{label}/en.json: "tag" must be "en", got {en_tag!r}')

    en_messages = en_data.get("messages")
    if not isinstance(en_messages, dict):
        return errors
    en_keys = set(en_messages)

    for name, data in catalogs.items():
        if name == "en.json":
            continue
        messages = data.get("messages")
        if not isinstance(messages, dict):
            continue
        keys = set(messages)
        missing = sorted(en_keys - keys)
        extra = sorted(keys - en_keys)
        if missing:
            errors.append(
                f"{label}/{name}: missing {len(missing)} key(s) from en.json: "
                + ", ".join(missing[:5])
            )
        if extra:
            errors.append(
                f"{label}/{name}: {len(extra)} extra key(s) not in en.json: "
                + ", ".join(extra[:5])
            )

    if not errors:
        print(f"{label}: OK ({len(catalogs)} files, {len(en_keys)} message keys each)")
    return errors


def cmd_locales(args) -> int:
    root = Path(args.root)
    errors = validate_locale_dir(root / "locales", "locales")
    errors += validate_locale_dir(root / "native" / "locales", "native/locales")
    if errors:
        for error in errors:
            fail(error)
        return 1
    print("All locale catalogs passed.")
    return 0


def read_workspace_version(path: Path, label: str, errors: list[str]) -> str | None:
    import tomllib

    if not path.is_file():
        errors.append(f"{label}: file not found: {path}")
        return None
    try:
        with path.open("rb") as fh:
            data = tomllib.load(fh)
    except (OSError, tomllib.TOMLDecodeError) as exc:
        errors.append(f"{label}: invalid TOML: {exc}")
        return None
    try:
        version = data["workspace"]["package"]["version"]
    except (KeyError, TypeError):
        errors.append(f"{label}: missing [workspace.package].version")
        return None
    if not isinstance(version, str):
        errors.append(f"{label}: [workspace.package].version must be a string")
        return None
    return version


def read_version_file(path: Path, errors: list[str]) -> str | None:
    if not path.is_file():
        errors.append(f"VERSION: file not found: {path}")
        return None
    try:
        raw_bytes = path.read_bytes()
    except OSError as exc:
        errors.append(f"VERSION: cannot read: {exc}")
        return None
    if b"\x00" in raw_bytes:
        errors.append("VERSION: contains NUL byte")
        return None
    try:
        raw = raw_bytes.decode("utf-8")
    except UnicodeDecodeError as exc:
        errors.append(f"VERSION: invalid UTF-8: {exc}")
        return None
    if raw.endswith("\n\n") or raw.endswith("\r\n\r\n") or raw.strip() == "":
        errors.append("VERSION: must contain exactly one non-empty line")
        return None
    lines = raw.splitlines()
    if len(lines) != 1:
        errors.append(f"VERSION: expected exactly 1 line, found {len(lines)}")
        return None
    line = lines[0]
    if line != line.strip():
        errors.append("VERSION: leading or trailing whitespace is not allowed")
        return None
    return line


def cmd_version(args) -> int:
    import tomllib  # noqa: F401  (stdlib 3.11+, imported on demand)

    root = Path(args.root)
    errors: list[str] = []
    cargo = read_workspace_version(root / "Cargo.toml", "Cargo.toml", errors)
    native = read_workspace_version(root / "native" / "Cargo.toml", "native/Cargo.toml", errors)
    version_file = read_version_file(root / "VERSION", errors)

    for label, value in (
        ("Cargo.toml", cargo),
        ("native/Cargo.toml", native),
        ("VERSION", version_file),
    ):
        if value is not None and not SEMVER_RE.fullmatch(value):
            errors.append(f"{label}: invalid semver {value!r}")

    if cargo is not None and native is not None and cargo != native:
        errors.append(
            f"Cargo.toml version {cargo!r} != native/Cargo.toml version {native!r}"
        )

    if errors:
        for error in errors:
            fail(error)
        return 1

    if version_file != cargo:
        print(
            f"::warning::VERSION ({version_file}) differs from workspace version ({cargo}); "
            "update VERSION in a follow-up commit"
        )

    print(
        f"version: OK (Cargo.toml={cargo}, native/Cargo.toml={native}, VERSION={version_file})"
    )
    return 0


def normalize_repo_path(path: str, workspace_prefix: str | None, repo_root: str) -> str:
    path = (path or "").replace("\\", "/")
    root = repo_root.replace("\\", "/").rstrip("/")
    if root:
        low_path = path.lower()
        low_root = root.lower()
        if low_path == low_root:
            path = ""
        elif low_path.startswith(low_root + "/"):
            path = path[len(root) + 1 :]
    while path.startswith("./"):
        path = path[2:]
    if not path:
        return ""
    if workspace_prefix:
        prefix = workspace_prefix.replace("\\", "/").strip("/")
        if prefix and not path.startswith(prefix + "/"):
            path = f"{prefix}/{path}"
    return path


def normalize_changed_file(path: str) -> str:
    path = path.strip().replace("\\", "/")
    while path.startswith("./"):
        path = path[2:]
    return path


def load_changed_files(path: str | None) -> set[str]:
    if not path:
        return set()
    text = Path(path).read_text(encoding="utf-8")
    changed = set()
    for line in text.splitlines():
        norm = normalize_changed_file(line)
        if norm and norm.lower().endswith(".rs"):
            changed.add(norm)
    return changed


def parse_clippy_messages(
    json_path: Path, workspace_prefix: str | None, repo_root: str
) -> list[dict]:
    diagnostics: list[dict] = []
    seen: set[tuple[str, str, str]] = set()
    with json_path.open("r", encoding="utf-8", errors="replace") as fh:
        for line in fh:
            line = line.strip()
            if not line.startswith("{"):
                continue
            try:
                item = json.loads(line)
            except json.JSONDecodeError:
                continue
            if item.get("reason") != "compiler-message":
                continue
            message = item.get("message") or {}
            level = message.get("level")
            if level not in ("warning", "error"):
                continue
            text = message.get("message", "")
            spans = message.get("spans") or []
            primary = [s for s in spans if s.get("is_primary")] or spans
            files = sorted(
                {
                    normalize_repo_path(s.get("file_name") or "", workspace_prefix, repo_root)
                    for s in primary
                }
            )
            location_parts = []
            for span in primary:
                file_name = normalize_repo_path(
                    span.get("file_name") or "", workspace_prefix, repo_root
                )
                location_parts.append(
                    f"{file_name}:{span.get('line_start')}:{span.get('column_start')}"
                )
            location = ", ".join(location_parts) if location_parts else "<no-location>"
            key = (level, text, location)
            if key in seen:
                continue
            seen.add(key)
            diagnostics.append(
                {
                    "level": level,
                    "message": text,
                    "location": location,
                    "files": files,
                }
            )
    return diagnostics


def cmd_clippy(args) -> int:
    json_path = Path(args.json)
    if not json_path.is_file():
        fail(f"clippy JSON file not found or not readable: {json_path}")
        return 1
    if args.changed_files and not Path(args.changed_files).is_file():
        fail(f"changed files list not found: {args.changed_files}")
        return 1

    try:
        changed = load_changed_files(args.changed_files)
        repo_root = str(Path.cwd())
        diagnostics = parse_clippy_messages(json_path, args.workspace_prefix, repo_root)
    except OSError as exc:
        fail(f"could not read clippy inputs: {exc}")
        return 1

    errors = [d for d in diagnostics if d["level"] == "error"]
    in_scope = [
        d
        for d in diagnostics
        if d["level"] == "warning" and any(f in changed for f in d["files"])
    ]
    out_of_scope = [
        d
        for d in diagnostics
        if d["level"] == "warning" and not any(f in changed for f in d["files"])
    ]

    ok = args.exit_code == 0 and not errors and not in_scope

    print(f"--- Clippy [{args.workspace}] (cargo exit code {args.exit_code}) ---")
    if args.exit_code != 0:
        print(
            f"ERROR: cargo clippy exited with code {args.exit_code} "
            f"in workspace '{args.workspace}'."
        )
    for entry in errors:
        print(f"ERROR: {entry['location']}: {entry['message']}")
    for entry in in_scope:
        print(f"IN-SCOPE WARNING: {entry['location']}: {entry['message']}")

    by_file: dict[str, list[dict]] = {}
    for entry in out_of_scope:
        for file_name in entry["files"] or ["<no-file>"]:
            by_file.setdefault(file_name, []).append(entry)

    if out_of_scope:
        print(f"Pre-existing/out-of-scope warnings ignored for gate ({len(out_of_scope)}):")
        for file_name, items in sorted(by_file.items()):
            print(f"  {file_name}: {len(items)}")
            for item in items[:5]:
                print(f"    {item['location']}: {item['message']}")

    if args.summary:
        lines = [
            f"### Clippy — {args.workspace}",
            "",
            f"- Result: {'PASS' if ok else 'FAIL'}",
            f"- cargo exit code: {args.exit_code}",
            f"- errors: {len(errors)}",
            f"- warnings in changed files: {len(in_scope)}",
            f"- pre-existing/out-of-scope warnings: {len(out_of_scope)}",
        ]
        if out_of_scope:
            lines.append("")
            lines.append("Out-of-scope warnings by file:")
            for file_name, items in sorted(by_file.items()):
                lines.append(f"- `{file_name}`: {len(items)}")
        lines.append("")
        with open(args.summary, "a", encoding="utf-8") as summary:
            summary.write("\n".join(lines) + "\n")

    if not ok:
        return 1
    print(f"OK: Clippy [{args.workspace}] passed the diff-scoped gate.")
    return 0


def cmd_scope(args) -> int:
    event = args.event
    if event == "pull_request":
        if not args.changed_files:
            fail("scope: --changed-files is required for pull_request events")
            return 2
        changed_path = Path(args.changed_files)
        if not changed_path.is_file():
            fail(f"scope: changed files list not found: {changed_path}")
            return 1
        try:
            lines = changed_path.read_text(encoding="utf-8").splitlines()
        except (OSError, UnicodeDecodeError) as exc:
            fail(f"scope: could not read changed files list: {exc}")
            return 1
        run_root = False
        run_native = False
        for line in lines:
            path = normalize_changed_file(line)
            if not path:
                continue
            if path in BOTH_EXACT or path.startswith(BOTH_PREFIXES):
                run_root = True
                run_native = True
            if path in ROOT_EXACT or path.startswith(ROOT_PREFIXES):
                run_root = True
            if path.startswith(NATIVE_PREFIXES):
                run_native = True
    elif event in ("push", "workflow_dispatch"):
        run_root = True
        run_native = True
    else:
        fail(f"scope: unsupported event {event!r}")
        return 2

    print(f"run_root={'true' if run_root else 'false'}")
    print(f"run_native={'true' if run_native else 'false'}")
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    sub = parser.add_subparsers(dest="command", required=True)

    p_locales = sub.add_parser("locales", help="validate locale catalogs")
    p_locales.add_argument("--root", default=".")
    p_locales.set_defaults(func=cmd_locales)

    p_version = sub.add_parser("version", help="validate version consistency")
    p_version.add_argument("--root", default=".")
    p_version.set_defaults(func=cmd_version)

    p_clippy = sub.add_parser("clippy", help="evaluate clippy diagnostics")
    p_clippy.add_argument("--json", required=True)
    p_clippy.add_argument("--exit-code", required=True, type=int)
    p_clippy.add_argument("--workspace", required=True)
    p_clippy.add_argument("--workspace-prefix")
    p_clippy.add_argument("--changed-files")
    p_clippy.add_argument("--summary")
    p_clippy.set_defaults(func=cmd_clippy)

    p_scope = sub.add_parser("scope", help="decide affected workspaces")
    p_scope.add_argument("--event", required=True)
    p_scope.add_argument("--changed-files")
    p_scope.set_defaults(func=cmd_scope)

    return parser


def main(argv=None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
