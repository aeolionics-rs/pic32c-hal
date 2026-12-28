# SPDX-FileCopyrightText: 2026 Aeolionics, LLC
#
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Point the workspace at embassy main: embassy-main.py [EMBASSY_REV].

Rewrites every embassy git `rev` in the workspace's manifests to EMBASSY_REV
(embassy main's head by default), and every xarxa and xarxa-driver dependency
to what that revision's embassy-net names (a crates.io version, or a git
revision), then lets Cargo re-resolve. edge-net pins embassy by git revision
itself, which a patch can't change (Cargo refuses one to the same repository),
so its patches move to a checkout, outside the workspace, with that revision
rewritten too. The daily CI run
(`.github/workflows/embassy-main.yml`) runs it before the usual checks, so a
change on embassy main that breaks us shows up the next day, not at the next
release.

It fails if a patch ends up unused: embassy main has moved a crate to a version
our requirement doesn't match, so the build would quietly take crates.io's
instead. Run it from the workspace root.
"""
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import tomllib
import urllib.request

EMBASSY = "https://github.com/embassy-rs/embassy"
EDGE_NET = "https://github.com/sysgrok/edge-net"
XARXA = ("xarxa", "xarxa-driver")
EMBASSY_REV = re.compile(r'(git = "%s", rev = ")([0-9a-f]{40})(")' % re.escape(EMBASSY))
# An edge-net crate's patch, which names the crate's directory in edge-net.
EDGE_NET_PATCH = re.compile(r'^([\w-]+)( = \{ )git = "%s", rev = "([0-9a-f]{40})"' % re.escape(EDGE_NET), re.MULTILINE)
# A xarxa dependency as an inline table on one line, as our manifests write them.
XARXA_DEP = re.compile(r'^(xarxa(?:-driver)?)(\s*=\s*\{\s*)(.*?)(\s*\}\s*)$', re.MULTILINE)
# The keys that say where a dependency comes from, which embassy-net's decide.
SOURCE_KEY = re.compile(r'\b(version|git|rev|branch|tag)\s*=\s*"[^"]*"\s*,?\s*')


def embassy_main():
    out = subprocess.run(["git", "ls-remote", EMBASSY, "refs/heads/main"], capture_output=True, text=True, check=True).stdout
    return out.split()[0]


def xarxa_sources(embassy_rev):
    """Where embassy-net at `embassy_rev` takes xarxa and xarxa-driver from.

    For each, the source keys of its dependency (`version`, and `git` with
    `rev`, `branch` or `tag` if it is a git one), in the order to write them.
    """
    url = f"https://raw.githubusercontent.com/embassy-rs/embassy/{embassy_rev}/embassy-net/Cargo.toml"
    with urllib.request.urlopen(url, timeout=30) as response:
        deps = tomllib.loads(response.read().decode())["dependencies"]
    sources = {}
    for name in XARXA:
        dep = deps[name]
        if isinstance(dep, str):
            dep = {"version": dep}
        source = {key: dep[key] for key in ("version", "git", "rev", "branch", "tag") if key in dep}
        if "version" not in source and "git" not in source:
            sys.exit(f"embassy-net at {embassy_rev} names {name} as {dep}, with neither a version nor a git source")
        sources[name] = source
    return sources


def edge_net_checkout(rev, embassy_rev):
    """edge-net at `rev`, its embassy revisions rewritten to `embassy_rev`."""
    path = pathlib.Path(tempfile.mkdtemp(prefix="edge-net-"))
    subprocess.run(["git", "clone", "--quiet", EDGE_NET, path], check=True)
    subprocess.run(["git", "-C", path, "checkout", "--quiet", rev], check=True)
    manifest = path / "Cargo.toml"
    text, count = EMBASSY_REV.subn(rf"\g<1>{embassy_rev}\g<3>", manifest.read_text())
    if count == 0:
        sys.exit(f"edge-net at {rev} names no embassy revision: its patches may not need the checkout any more")
    manifest.write_text(text)
    return path


def describe(source):
    if "git" in source:
        where = source.get("rev", "")[:9] or source.get("branch") or source.get("tag") or "default branch"
        return f"git {where}"
    return source["version"]


def main():
    embassy = sys.argv[1] if len(sys.argv) > 1 else embassy_main()
    xarxa = xarxa_sources(embassy)
    old_embassy = set()
    old_xarxa = {name: set() for name in XARXA}
    edge_net = {}
    for manifest in sorted(pathlib.Path(".").glob("**/Cargo.toml")):
        if "target" in manifest.parts:
            continue
        text = manifest.read_text()

        def bump_embassy(m):
            old_embassy.add(m[2][:9])
            return m[1] + embassy + m[3]

        def bump_xarxa(m):
            name, rest = m[1], m[3]
            was = dict(re.findall(r'\b(version|git|rev|branch|tag)\s*=\s*"([^"]*)"', rest))
            old_xarxa[name].add(describe(was) if ("git" in was or "version" in was) else "?")
            rest = SOURCE_KEY.sub("", rest).rstrip(", ")
            source = ", ".join(f'{key} = "{value}"' for key, value in xarxa[name].items())
            return m[1] + m[2] + source + (", " + rest if rest else "") + m[4]

        def move_edge_net(m):
            rev = m[3]
            if rev not in edge_net:
                edge_net[rev] = edge_net_checkout(rev, embassy)
            return f'{m[1]}{m[2]}path = "{edge_net[rev] / m[1]}"'

        changed = XARXA_DEP.sub(bump_xarxa, EMBASSY_REV.sub(bump_embassy, text))
        changed = EDGE_NET_PATCH.sub(move_edge_net, changed)
        if changed != text:
            manifest.write_text(changed)
            print(f"{manifest}: updated")

    lines = [f"- embassy: {', '.join(sorted(old_embassy)) or 'none'} -> {embassy[:9]}"]
    for name in XARXA:
        lines.append(f"- {name}: {', '.join(sorted(old_xarxa[name])) or 'none'} -> {describe(xarxa[name])}")
    lines += [f"- edge-net: {rev[:9]}, on that embassy ({path})" for rev, path in edge_net.items()]
    report = "\n".join(lines)
    print(report)

    # Re-resolve the lockfile, and catch patches left out of the graph.
    update = subprocess.run(["cargo", "update", "--workspace"], capture_output=True, text=True)
    sys.stderr.write(update.stderr)
    unused = [line for line in update.stderr.splitlines() if "was not used in the crate graph" in line]

    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a") as f:
            f.write(f"### Against embassy main\n\n{report}\n")
            if unused:
                f.write("\nUnused patches:\n\n" + "\n".join(f"- `{line.strip()}`" for line in unused) + "\n")
    if update.returncode != 0:
        sys.exit("cargo update failed")
    if unused:
        sys.exit("some patches were not used: embassy main has a version our requirements don't match")


if __name__ == "__main__":
    main()
