# Asset packs — a skill's heavy files, fetched after install

A skill's page is small; its pictures and recordings are not. A skill ships a **manifest** of its heavy files. One the manifest lists and the install does not hold is fetched in the background, checked, and kept on the device.

- **Nothing in the page changes.** The engine serves `/apps/<skill>/<path>` from the skill's folder, and from the fetched copy when the file is not there. The page works offline as before.
- **A missing picture is not an error.** The page shows its stand-in, and the next paint has the picture.
- **Git stays the source.** The files live in the skills repo. A publish step copies them to storage, and packaging leaves them out.
- The engine names no app. 灵境's art and 灵语's recordings use it today.

Not for model weights, which have their own sources and pins, and never for code.

## The manifest

`assets.json` at the skill's root, written by a tool, never by hand, and named in SKILL.md as `app.assets: assets.json`:

```json
{
  "version": 1,
  "base": "https://assets.linggen.dev/a/",
  "files": [
    { "path": "worlds/jiuding/art/places/shanmen.webp",
      "sha256": "…", "size": 184320, "pack": "ch02", "order": 20 }
  ]
}
```

- `path` — where the page asks for it: relative to the skill's folder, with no empty, `.` or `..` part, listed once.
- `sha256`, `size` — what the bytes must be. A file that does not match is thrown away and tried again, never served.
- `pack` — a name the skill chooses (a chapter, a lesson). `order` — lower is fetched first. The engine reads them as a label and a number.
- `base` — `https://` only.

A manifest that breaks a rule is logged once, and the skill carries on as if it had none.

## Storage — by content, never by name

An object's address is its hash: `<base><first two hex>/<sha256>.<ext>`. `<ext>` is the path's extension as written when it is 1 to 8 ASCII letters or digits, else there is none. The publisher and every reader follow the same rule.

An object never changes, so it is cached for ever. A new version of a picture is a new object, and the old one stays for installs that still ask for it.

## Store path

`~/.linggen/assets/sha256/<hash>.<ext>`, shared by every skill and every version of one, so an update fetches only what changed.

- **When** — each time the skills are loaded or reloaded: what is not held, lowest `order` first, 4 at once.
- **A page's ask** puts that file first, through any pause, once per ask.
- **Failure** — no network, a server error or a full disk pauses all fetching, 2 seconds doubling to 10 minutes. A 4xx or wrong bytes hold back that file alone. The log gets a line when that changes, never one per file.
- **What is known** — `GET /api/assets/<skill>`: files and bytes wanted and held, and files failing, per pack; 404 for a skill with no manifest. A page may read it; nothing requires it to.
- **Removal** — one sweep per start, only when every manifest could be read: an object no installed skill lists goes after a month. An engine that sees another set of skills (`--skills-dir`) must not take what the first one still wants.

## The phone

The same manifest shape, storage rule and checks, with the files in the app's support folder. 灵境's pictures are phone-sized, so they are objects of their own.

- **灵境** — on Wi-Fi everything, in `order`, after launch. On cellular only the chapter the player stands in and the next; the rest waits for Wi-Fi. An unknown network counts as cellular.
- **灵语** — one unit's recording when that unit is the next lesson, on any network. It has a small fetcher of its own; a third user makes the two one.

## Publishing and packaging

Both tools are in the skills repo's `scripts/`.

- `build-assets-manifest.mjs` writes the manifest from the skill's own list of packs and lays the objects out. Files in the pack `core` stay in the package and are not listed.
- `publish-assets.mjs` prints what storage lacks, and uploads it only with `--yes`. Uploading needs Hanli's yes each time, as any publish does.
- The Mac and iPhone apps copy a skill without the files its manifest lists. An install from the skills repo holds every file and fetches nothing.

灵境's `core` is the first chapter's art and the art every chapter shares, so a new player needs no network.
