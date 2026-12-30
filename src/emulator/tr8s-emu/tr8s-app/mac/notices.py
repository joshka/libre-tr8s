"""Writes the licences of everything that is built into the app: `python3 -I mac/notices.py > FILE`, in tr8s-app.

It asks Cargo what is in it, and takes the texts from the sources. It fails if it finds a crate under a licence
that nobody has looked at yet."""

import json
import pathlib
import subprocess
import sys

HERE = pathlib.Path.cwd()
NAMES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "THIRD_PARTY_NOTICES", "UNLICENSE", "OFL")
# Each lets us pass the app on if its text goes along. Where there is a choice, it's MIT.
KNOWN = {"MIT", "BSD-3-Clause", "OFL-1.1", "Unicode-3.0"}
# For the few that name MIT and leave out the text.
MIT = """MIT License

Copyright (c) the authors of {name}{authors}

""" + (HERE / "../LICENSE").read_text().split("\n", 4)[4]


def ask(*command):
    return subprocess.run(command, check=True, stdout=subprocess.PIPE, text=True).stdout


def linked():
    """The crates whose code ends up in the app: not those for tests, build scripts and macros."""
    host = next(line.split()[1] for line in ask("rustc", "-vV").splitlines() if line.startswith("host:"))
    found = json.loads(ask("cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", host))
    packages = {p["id"]: p for p in found["packages"]}
    needs = {n["id"]: n["deps"] for n in found["resolve"]["nodes"]}
    seen, ahead = set(), [found["resolve"]["root"]]
    while ahead:
        crate = ahead.pop()
        if crate in seen or any("proc-macro" in t["kind"] for t in packages[crate]["targets"]):
            continue
        seen.add(crate)
        ahead += [d["pkg"] for d in needs[crate] if any(k["kind"] is None for k in d["dep_kinds"])]
    return sorted((packages[c] for c in seen), key=lambda p: p["name"])


def check(package):
    for part in (package["license"] or "none").replace("(", "").replace(")", "").split(" AND "):
        if not KNOWN & {choice.strip() for choice in part.replace("/", " OR ").split(" OR ")}:
            sys.exit(f"{package['name']} is under {part}: see whether the app may include it, then add it to KNOWN")


def texts(package):
    folder = pathlib.Path(package["manifest_path"]).parent
    # A crate from a larger repository may have its licence at the top of that.
    for place in [folder, *folder.parents][:4]:
        files = sorted(f for f in place.iterdir() if f.is_file() and f.name.upper().startswith(NAMES))
        if files:
            mit = [f for f in files if "MIT" in f.name.upper()]
            others = ("APACHE", "ZLIB", "UNLICENSE")
            files = [f for f in files if f in mit or not mit or not any(o in f.name.upper() for o in others)]
            # Fonts and the like have theirs beside them.
            files += sorted(folder.glob("assets/*LICENSE*"))
            return "\n\n".join(f.read_text().strip() for f in files)
        if (place / "Cargo.lock").exists() or place.parent.parent.name == "src":
            break
    if "MIT" not in package["license"]:
        sys.exit(f"{package['name']} has no licence text")
    authors = ", ".join(a.split(" <")[0] for a in package["authors"])
    return MIT.format(name=package["name"], authors=f": {authors}" if authors else "").strip()


same = {}
for package in linked():
    if package["name"] not in ("tr8s-app", "tr8s-emu"):
        check(package)
        same.setdefault(texts(package), []).append(f"{package['name']} {package['version']} ({package['license']})")

rule = "\n\n" + "=" * 100 + "\n\n"
parts = ["""TR-8S Emulator: licences and notices

An independent project, not connected with or endorsed by Roland. TR-8S and Roland are Roland's trademarks.
The emulator comes without firmware or sounds. Its licence gives no rights in Roland's.""",
         "TR-8S Emulator\n\n" + (HERE / "../LICENSE").read_text().strip(),
         "Parts of the DSP emulation, from roland-plugout-reveng\nhttps://github.com/enorrmann/roland-plugout-reveng\n\n"
         + (HERE / "../tr8s/src/dsp/LICENSE-roland-plugout-reveng").read_text().strip()]
parts.append("Rust's standard library (MIT OR Apache-2.0)\n\n" + MIT.format(name="the Rust Project", authors="").strip())
parts += [", ".join(names) + "\n\n" + text for text, names in same.items()]
print(rule.join(parts))
