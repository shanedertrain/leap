#!/usr/bin/env python3
"""Audit third-party licenses of the workspace dependency graph.

Runs `cargo metadata --offline --locked --format-version 1`, extracts every
resolved dependency crate (name, version, SPDX license expression, repository,
authors) from the workspace graph, and checks each license against the
allowlist compatible with GNU GPL-3.0-or-later.

Usage:
  python3 scripts/audit_licenses.py            # audit only
  python3 scripts/audit_licenses.py --write-notices THIRD_PARTY_NOTICES.md
  python3 scripts/audit_licenses.py --check

Exit status: 0 if every crate is compatible and the notices file (if present
or requested) matches, else 1.
"""
import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

WORKSPACE_ROOT = Path(__file__).resolve().parent.parent

# SPDX base ids allowed for GPL-3.0-or-later compatibility (the "+" / -or-later
# variants are normalized to the -or-later form before comparison).
ALLOWED_LICENSES = {
    "MIT",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "BSL-1.0",
    "CC0-1.0",
    "Unlicense",
    "Unicode-3.0",
    "Unicode-DFS-2016",
    "MPL-2.0",
    "LGPL-2.1-or-later",
    "LGPL-3.0-or-later",
    "GPL-3.0-or-later",
    "CDLA-Permissive-2.0",
}

# Explicit, verified allowlist entries for crates whose license expression is
# not in ALLOWED_LICENSES or is missing, but which are known-good.
# Key: "name@version" -> human-readable verification note.
VERIFIED_ALLOWLIST = {
    # Internal workspace prototype crates: internal, licensed GPL-3.0-or-later
    # by repository convention (LICENSE + workspace.package license), but the
    # prototype manifests omit the `license` field. Verified against the
    # workspace LICENSE and Cargo.toml workspace inheritance.
    "bench-fixtures@1.0.0": "internal workspace prototype; GPL-3.0-or-later (manifest omits license field)",
    "r02-numerics@1.0.0": "internal workspace prototype; GPL-3.0-or-later (manifest omits license field)",
    "r04-desktop-ui@1.0.0": "internal workspace prototype; GPL-3.0-or-later (manifest omits license field)",
    "r05-data-model@1.0.0": "internal workspace prototype; GPL-3.0-or-later (manifest omits license field)",
    "r06-plot-engine@1.0.0": "internal workspace prototype; GPL-3.0-or-later (manifest omits license field)",
    # Font-only crate: ships font files under OFL-1.1 and Ubuntu-font-1.0
    # (fonts/OFL.txt, fonts/UFL.txt, emoji-icon-font-mit-license.txt); the
    # egui/epaint code itself is MIT/Apache-2.0. Verified against the vendored
    # crate source (Cargo.toml include list and LICENSE files).
    "epaint_default_fonts@0.31.1": "font-only crate; code MIT/Apache-2.0, embedded fonts under OFL-1.1/Ubuntu-font-1.0",
}


def normalize_license_atom(atom):
    """Normalize an SPDX atom: strip WITH-exception suffix, handle legacy
    `X+` / `X-or-later` version-or-later semantics."""
    atom = atom.strip()
    # WITH exception: keep base id, ignore exception annotation.
    atom = re.split(r"\s+WITH\s+", atom, maxsplit=1, flags=re.IGNORECASE)[0].strip()
    atom = atom.rstrip("+")
    if atom.lower().endswith(("-or-later", "-only")):
        pass
    elif atom == "LGPL-2.1" or atom == "LGPL-3.0":
        atom = atom + "-or-later"
    return atom


class LicenseParser:
    def __init__(self, expr):
        self.tokens = self._tokenize(expr)
        self.pos = 0

    def _tokenize(self, expr):
        # Split legacy '/' separators into OR, keep everything else.
        expr = re.sub(r"\s*/\s*", " OR ", expr)
        tokens = []
        i = 0
        while i < len(expr):
            c = expr[i]
            if c.isspace():
                i += 1
                continue
            if c == "(":
                tokens.append("(")
                i += 1
                continue
            if c == ")":
                tokens.append(")")
                i += 1
                continue
            m = re.match(r"[A-Za-z0-9.+-]+", expr[i:])
            if not m:
                raise ValueError(f"unexpected character {c!r} in license expression {expr!r}")
            tokens.append(m.group())
            i += m.end()
        return tokens

    def parse(self):
        node = self.parse_or()
        if self.pos != len(self.tokens):
            raise ValueError(f"unexpected trailing tokens in {self.tokens!r}")
        return node

    def parse_or(self):
        node = self.parse_and()
        while self.pos < len(self.tokens) and self.tokens[self.pos].upper() == "OR":
            self.pos += 1
            node = ("OR", node, self.parse_and())
        return node

    def parse_and(self):
        node = self.parse_atom()
        while self.pos < len(self.tokens) and self.tokens[self.pos].upper() == "AND":
            self.pos += 1
            node = ("AND", node, self.parse_atom())
        return node

    def parse_atom(self):
        tok = self.tokens[self.pos]
        if tok == "(":
            self.pos += 1
            node = self.parse_or()
            if self.tokens[self.pos] != ")":
                raise ValueError(f"expected ')' in tokens {self.tokens!r}")
            self.pos += 1
            return node
        self.pos += 1
        base = tok
        # optional WITH <exception> annotation
        if self.pos < len(self.tokens) and self.tokens[self.pos].upper() == "WITH":
            self.pos += 1
            # skip the exception id
            if self.pos < len(self.tokens):
                self.pos += 1
        return ("ATOM", base)


def check_expression(expr):
    """Return (compatible, message)."""
    try:
        tree = LicenseParser(expr).parse()
    except Exception as e:
        return False, f"unparseable license expression: {e}"

    def walk(node):
        if node[0] == "ATOM":
            base = normalize_license_atom(node[1])
            if base in ALLOWED_LICENSES:
                return True, None
            return False, f"license {base!r} not in allowed list"
        if node[0] == "AND":
            ok, msg = walk(node[1])
            if not ok:
                return False, msg
            return walk(node[2])
        if node[0] == "OR":
            ok1, _ = walk(node[1])
            if ok1:
                return True, None
            ok2, msg2 = walk(node[2])
            if ok2:
                return True, None
            return False, msg2 or "license not compatible"
        return False, "unknown node"

    return walk(tree)


def get_workspace_metadata():
    result = subprocess.run(
        ["cargo", "metadata", "--offline", "--locked", "--format-version", "1"],
        cwd=WORKSPACE_ROOT, capture_output=True, text=True,
    )
    if result.returncode != 0:
        print("error: cargo metadata failed:", file=sys.stderr)
        print(result.stderr, file=sys.stderr)
        sys.exit(2)
    return json.loads(result.stdout)


def collect_crates(meta):
    """All resolved crates from the workspace graph (resolve.nodes)."""
    by_id = {p["id"]: p for p in meta["packages"]}
    crates = []
    for node in meta.get("resolve", {}).get("nodes", []):
        pkg = by_id.get(node["id"])
        if pkg is None:
            continue
        crates.append({
            "name": pkg["name"],
            "version": pkg["version"],
            "license": pkg.get("license"),
            "repository": pkg.get("repository"),
            "authors": pkg.get("authors") or [],
            "workspace_member": pkg["id"] in set(meta.get("workspace_members", [])),
        })
    # deduplicate by (name, version)
    seen = {}
    for c in crates:
        seen[(c["name"], c["version"])] = c
    return sorted(seen.values(), key=lambda c: (c["name"], c["version"]))


def audit(crates):
    failures = []
    for c in crates:
        key = f"{c['name']}@{c['version']}"
        if c["license"] is None:
            if key in VERIFIED_ALLOWLIST:
                continue
            failures.append((c, "missing license"))
            continue
        ok, msg = check_expression(c["license"])
        if ok:
            continue
        if key in VERIFIED_ALLOWLIST:
            continue
        failures.append((c, msg))
    return failures


def render_notices(crates, failures):
    lines = [
        "# Third-Party Notices",
        "",
        "Generated by `scripts/audit_licenses.py` from `Cargo.lock` (via `cargo metadata --offline --locked --format-version 1`).",
        "Do not edit by hand; regenerate with `python3 scripts/audit_licenses.py --write-notices THIRD_PARTY_NOTICES.md`.",
        "",
        "License compatibility: every crate must be compatible with GNU GPL-3.0-or-later.",
        "Allowed: MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, BSL-1.0, CC0-1.0,",
        "Unlicense, Unicode-3.0, Unicode-DFS-2016, MPL-2.0, LGPL-2.1+, LGPL-3.0+,",
        "GPL-3.0-or-later, CDLA-Permissive-2.0, OpenSSL/OR-dual licenses with a compatible branch.",
        "",
        f"Total crates: {len(crates)}",
        "",
        "## Crates",
        "",
    ]
    fail_keys = {(c["name"], c["version"]) for c, _ in failures}
    for c in crates:
        status = "FAIL" if (c["name"], c["version"]) in fail_keys else "OK"
        lines.append(f"### {c['name']} {c['version']}  [{status}]")
        lines.append(f"- License: {c['license'] if c['license'] else '(missing)'}")
        lines.append(f"- Repository: {c['repository'] if c['repository'] else '(none)'}")
        lines.append(f"- Authors: {', '.join(c['authors']) if c['authors'] else '(none)'}")
        if (c["name"], c["version"]) in fail_keys:
            reason = dict(((c["name"], c["version"]), m) for c, m in failures)[(c["name"], c["version"])]
            lines.append(f"- Status: {reason}")
        elif (c["name"] + "@" + c["version"]) in VERIFIED_ALLOWLIST:
            lines.append(f"- Allowlist: {VERIFIED_ALLOWLIST[c['name'] + '@' + c['version']]}")
        lines.append("")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description="Audit third-party licenses against GPL-3.0-or-later")
    parser.add_argument("--write-notices", metavar="THIRD_PARTY_NOTICES.md",
                        help="write generated notices file to this path")
    parser.add_argument("--check", action="store_true",
                        help="verify THIRD_PARTY_NOTICES.md is up to date and all crates pass")
    args = parser.parse_args()

    meta = get_workspace_metadata()
    crates = collect_crates(meta)
    failures = audit(crates)

    if args.write_notices:
        path = Path(args.write_notices)
        content = render_notices(crates, failures)
        path.write_text(content)
        print(f"wrote {path} ({len(crates)} crates, {len(failures)} failures)")

    rc = 0
    for c, reason in failures:
        print(f"FAIL: {c['name']} {c['version']}: {reason} (license: {c['license']!r})", file=sys.stderr)
        rc = 1

    if args.check:
        notices = Path("THIRD_PARTY_NOTICES.md")
        expected = render_notices(crates, failures)
        if not notices.exists():
            print("CHECK FAIL: THIRD_PARTY_NOTICES.md does not exist", file=sys.stderr)
            rc = 1
        elif notices.read_text() != expected:
            print("CHECK FAIL: THIRD_PARTY_NOTICES.md is out of date (run --write-notices)", file=sys.stderr)
            rc = 1
    if not args.check and not failures:
        print(f"OK: all {len(crates)} crates compatible")
    elif args.check and not failures and rc == 0:
        print(f"OK: all {len(crates)} crates compatible; notices up to date")

    sys.exit(rc)


if __name__ == "__main__":
    main()
