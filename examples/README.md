# Example app

[`plants`](plants/) is a whole Linggen app in three files: which plants you have, and when each was last watered. Ling can use it, and so can its page.

| File | What it is |
| :--- | :--------- |
| `SKILL.md` | What the app is, what it may touch, and its three tools |
| `scripts/plants.sh` | What the tools run |
| `scripts/index.html` | The page. It runs the same tools |

## Try it

```bash
cp -R examples/plants ~/.linggen/skills/
curl --json '{}' http://localhost:9527/api/skills/reload
```

Open **Plants** in Linggen, or tell Ling: "I bought a fern, add it to my plants", then "I just watered the fern".

## Make it yours

1. Copy the folder and give it a new name. `name:` in `SKILL.md` must match the folder, and the page's `APP` and the `permission` path too.
2. Change the tools. Give each the least `tier` that works: `read` runs without asking, `edit` changes files, `destructive` always asks the person.
3. Keep the person's data in `$LINGGEN_APP_DATA`. An update never replaces it, and each account has its own.

Every field is in [`doc/skill-spec.md`](../doc/skill-spec.md).
