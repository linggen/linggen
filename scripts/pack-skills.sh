#!/usr/bin/env bash
# Pack Linggen's own apps for a release of the engine: one zip per app and the
# list the engine reads (crates/linggen-engine/src/extensions/our_apps.rs).
#
#   scripts/pack-skills.sh <version> <out dir> [skills checkout] [commit]
#
# Writes <out>/skill-<name>.zip and <out>/skills.json. An app is every tracked
# folder with a SKILL.md at that commit (default: HEAD of ../skills), as `git
# archive` gives it (.gitattributes export-ignore holds), without the files
# its asset manifest lists (`app.assets`, doc/asset-pack-spec.md): the engine
# fetches those after install. The same commit packs to the same bytes.
set -euo pipefail
VERSION="${1:?version}"; OUT="${2:?out dir}"
SKILLS="${3:-$(cd "$(dirname "$0")/.." && pwd)/../skills}"; COMMIT="${4:-HEAD}"
mkdir -p "$OUT"; rm -f "$OUT"/skill-*.zip "$OUT/skills.json"

python3 - "$VERSION" "$OUT" "$SKILLS" "$COMMIT" <<'PY'
import hashlib, io, json, os, re, subprocess, sys, tarfile, zipfile
from concurrent.futures import ThreadPoolExecutor

version, out, repo, commit = sys.argv[1:]

def git(*args):
    return subprocess.run(["git", "-C", repo, *args], check=True, stdout=subprocess.PIPE).stdout

def front(md):
    """name, description and the app's asset manifest, from the frontmatter."""
    text = re.match(r"---\n(.*?)\n---", md, re.S).group(1)
    def one(key):
        m = re.search(rf"^{key}:[ \t]*(.*(?:\n[ \t]+.*)*)", text, re.M)
        lines = [l.strip() for l in m.group(1).split("\n")] if m else []
        if lines and re.fullmatch(r"[>|][+-]?", lines[0]): lines = lines[1:]
        return " ".join(l for l in lines if l).strip().strip("\"'")
    app = re.search(r"^app:\s*\n((?:[ \t]+.*\n|\n)*)", text + "\n", re.M)
    assets = re.search(r"^[ \t]+assets:\s*(\S+)", app.group(1), re.M) if app else None
    return one("name"), one("description"), assets and assets.group(1).strip("\"'")

def pack(name):
    tar = tarfile.open(fileobj=io.BytesIO(git("archive", "--format=tar", commit, f"{name}/")))
    files = {m.name: m for m in tar.getmembers() if m.isfile()}
    read = lambda path: tar.extractfile(files[path]).read()
    said, description, assets = front(read(f"{name}/SKILL.md").decode())
    if said != name: sys.exit(f"{name}/SKILL.md is named {said!r}")
    if not description: sys.exit(f"{name}/SKILL.md has no description")
    fetched = set()
    if assets:
        fetched = {f"{name}/{f['path']}" for f in json.loads(read(f"{name}/{assets}"))["files"]}
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        for path in sorted(set(files) - fetched):
            info = zipfile.ZipInfo(path, (1980, 1, 1, 0, 0, 0))
            info.compress_type, info.create_system = zipfile.ZIP_DEFLATED, 3
            info.external_attr = (0o100000 | (files[path].mode & 0o777)) << 16
            z.writestr(info, read(path))
    data, file = buf.getvalue(), f"skill-{name}.zip"
    with open(os.path.join(out, file), "wb") as f: f.write(data)
    return {"name": name, "description": description, "file": file,
            "sha256": hashlib.sha256(data).hexdigest(), "size": len(data)}

tracked = git("ls-tree", "-r", "--name-only", commit).decode().split("\n")
names = sorted(p.split("/")[0] for p in tracked if p.count("/") == 1 and p.endswith("/SKILL.md"))
if not names: sys.exit(f"no app in {repo} at {commit}")
with ThreadPoolExecutor(4) as pool: skills = list(pool.map(pack, names))
listing = {"version": version, "commit": git("rev-parse", commit).decode().strip(), "skills": skills}
with open(os.path.join(out, "skills.json"), "w") as f: json.dump(listing, f, ensure_ascii=False, indent=1)
print("  Packed: " + ", ".join(f"{s['name']} {s['size'] / 1e6:.1f} MB" for s in skills))
PY
