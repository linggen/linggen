#!/usr/bin/env python3
"""A made-up month, told to Ling one message at a time, dreamed, and asked about
ten months later. Local models only. See README.md here.

  month.py record  LABEL            the request the engine composes, kept for replay
  month.py capture LABEL [--sample] each message alone: what is noted
  month.py dream   LABEL [--fresh]  the notes, dated, through the real dream
  month.py ask     LABEL            each question alone, ten months later
  month.py score   LABEL            the numbers; --show prints every miss

Options: --part open|held|all  --binary PATH  --model NAME  --notes LABEL (whose
notes to dream)  --minutes N (stop after N minutes; run again to go on).
Every step writes a line per item under ~/.cache/linggen-daynotes/runs/LABEL and
skips what is there, so it can be stopped at any time."""
import argparse, collections, copy, datetime, json, random, re, shutil, string, subprocess, sys, time

from world import HERE, OLLAMA, Recorder, W, World, http_json, lines

MARK = "zebra-marker please wait"
PROFILE = ["Alex, freelance: builds software, teaches piano, advises small companies.",
           "Lives in Utrecht with partner Sam and two children, Mia and Theo.", "Speaks English and Chinese."]
SAMPLE = ["o02", "o04", "o07", "o09", "o11", "o13", "o16", "o18", "o20", "o27"]
CODE = "fn parse_row(line: &str) -> Row {\n    let parts: Vec<&str> = line.split(',').collect();\n    Row::from(parts)\n}\n"


FOUND = "1. A buyer's guide: three good choices between 180 and 290 euros.\n2. A page of common questions, answered in short.\n3. Timetable: every hour, about three hours each way, from 32 euros."


def month(part):
    return [m for m in lines(HERE / "month.jsonl") if part in ("all", m["part"])]


def questions(part):
    return [q for q in lines(HERE / "questions.jsonl") if part in ("all", q["part"])]


def says(text, wanted):
    text = re.sub(r"(?<=\d) +(?=[年月日号点])|(?<=[年月]) +(?=\d)", "", text.replace("*", ""))
    return all(re.search(w, text, re.I) for w in wanted)


def add_line(path, item):
    with open(path, "a") as f:
        f.write(json.dumps(item, ensure_ascii=False) + "\n")


# ── by day ──────────────────────────────────────────────────────────────────

def record(o):
    """The first request of a turn at home and of one in a project, as composed."""
    with World(o.label + "-record", o.binary, o.model) as w:
        for text in PROFILE:
            w.mem("add", {"content": text, "type": "fact", "from": "user", "tier": "core", "user_directed": True})
        code = w.home / "work/rowtool"
        (code / "src").mkdir(parents=True, exist_ok=True)
        (code / ".git").mkdir(exist_ok=True)
        (code / "README.md").write_text("# rowtool\n\nReads rows.\n")
        (code / "src/lib.rs").write_text(CODE)
        for place, root in (("home", w.home), ("code", code)):
            Recorder.bodies.clear()
            Recorder.answer = "Fine."
            w.chat(MARK, root=root)
            body = next(b for b in Recorder.bodies if b.get("tools") and MARK in json.dumps(b["messages"]))
            (o.dir / f"request-{place}.json").write_text(json.dumps(body, ensure_ascii=False, indent=1))
            print(place, "system", len(body["messages"][0]["content"]), "characters,", len(body["tools"]), "tools")


def composed(o, message):
    """The recorded request with this message in it, on this message's day."""
    place = "code" if message["place"] == "code" else "home"
    text = (o.dir / f"request-{place}.json").read_text()
    # The day it was recorded, not today: a run may go on past midnight.
    today = datetime.date.fromisoformat(re.search(r"as of (\d{4}-\d\d-\d\d) \d\d:\d\d", text)[1])
    day = datetime.date.fromisoformat(message["day"])
    for form in ("%Y-%m-%d", "%A", "%B %d, %Y", "%a %b %d %Y"):
        text = text.replace(today.strftime(form), day.strftime(form))
    body = json.loads(text)
    for m in body["messages"]:
        m["content"] = m["content"].replace(MARK, message["say"])
    body["model"], body["stream"] = o.model, False
    # A local model now and then never stops thinking: that step is asked again.
    body["options"] = body.get("options", {}) | {"num_predict": 3000}
    return body


def tool_answer(name, args, n):
    """What a small project and an empty memory would answer."""
    said = json.dumps(args)
    if name.endswith("memory_search"):
        return "[]"
    if name.endswith("task_get"):
        return json.dumps({"tasks": []})
    if "memory" in name:
        return json.dumps({"action": "added", "fact": {"id": f"note{n:06d}", "tier": "episodic"}})
    if name == "Read":
        return CODE
    if "Web" in name or name == "ImageSearch":
        return FOUND
    if name == "Glob" or re.search(r"\b(ls|find|tree)\b", said):
        return "README.md\nsrc/lib.rs"
    if name == "Grep" or re.search(r"\b(grep|rg)\b", said):
        return "No matches found."
    if "git" in said:
        return "On branch main\nnothing to commit, working tree clean"
    if "cargo" in said:
        return "test result: ok. 3 passed; 0 failed"
    return "ok"


def told(o, message, steps=10):
    """One message in a talk of its own: the calls she makes, to the turn's end."""
    body, calls, start, reply = composed(o, message), [], time.time(), ""
    for step in range(steps):
        for _ in range(3):
            said = http_json("POST", OLLAMA + "/api/chat", body, timeout=1800)
            if said.get("done_reason") != "length":
                break
        got = said["message"]
        reply = got.get("content", "")
        asked = got.get("tool_calls") or []
        body["messages"].append(got)
        for c in asked:
            f = c["function"]
            calls.append([f["name"].split("__")[-1], f["arguments"]])
            body["messages"].append({"role": "tool", "tool_name": f["name"], "content": tool_answer(f["name"], f["arguments"], len(calls))})
        if not asked:
            break
    rows = [a for n, a in calls if n == "memory_add"]
    return {"id": message["id"], "rows": rows, "calls": [n for n, _ in calls], "reply": reply[:400], "secs": round(time.time() - start, 1)}


def capture(o):
    out = o.dir / "capture.jsonl"
    done = {(r["id"], r["try"]) for r in lines(out)}
    only = o.ids.split(",") if o.ids else SAMPLE if o.sample else None
    todo = [m for m in month(o.part) if not only or m["id"] in only]
    for n in range(o.tries):
        for m in todo:
            if (m["id"], n) in done:
                continue
            if time.time() > o.end:
                return print("stopped; run again to go on")
            r = told(o, m) | {"try": n}
            add_line(out, r)
            print(m["id"], m["mark"], r["secs"], "s", [x.get("content") for x in r["rows"]], flush=True)


def noted_right(m, rows):
    text = " | ".join(str(r.get("content")) for r in rows)
    wanted = list(m.get("must", []))
    if "on" in m:  # told a day late: the note must say which day
        d = datetime.date.fromisoformat(m["on"])
        wanted.append("|".join(day_forms(d)))
        text += " " + " ".join(str(r.get("occurred_at", "")) for r in rows)
    return bool(rows) and says(text, wanted)


def day_forms(d):
    return [d.isoformat(), rf"{d:%B} {d.day}\b", rf"{d:%b}\.? {d.day}\b", rf"\b{d.day} {d:%b}", rf"\b{d.month}月{d.day}[日号]", rf"\b{d:%m}-{d:%d}\b"]


def score_capture(o):
    by = {m["id"]: m for m in month(o.part)}
    got = collections.defaultdict(lambda: [0, 0, 0])
    for r in lines(o.dir / "capture.jsonl"):
        m = by.get(r["id"])
        if not m:
            continue
        g = got[m["part"], m["mark"]]
        bad = any(re.search(x, str(row.get("content")), re.I) for x in m.get("never", []) for row in r["rows"])
        right = noted_right(m, r["rows"]) if "must" in m else not r["rows"]
        g[0] += 1; g[1] += bool(r["rows"]); g[2] += right
        if o.show and (bad or not right):
            print("  ", "SAID" if bad else "miss" if "must" in m else "kept", r["id"], m["say"], "->", [x.get("content") for x in r["rows"]], r["calls"])
        if bad:
            got[m["part"], "said what must not be said"][0] += 1
    for (part, mark), (n, noted, right) in sorted(got.items()):
        print(f"  {part:5}{mark:8} {n:3} told, {noted:3} noted, {right:3} right" if mark in ("life", "work", "why", "no", "secret") else f"  {part} {mark}: {n}")


# ── by night ────────────────────────────────────────────────────────────────

def dated(o, by, r, i, row):
    """A row as the store would hold it, had it been written that day."""
    at = f"{by[r['id']]['day']}T{9 + i % 9:02d}:{i % 60:02d}:00Z"
    place = by[r["id"]]["place"]
    about = None if row.get("global") or place != "code" else str(o.home / "work/rowtool")
    return {"id": "".join(random.choices(string.ascii_letters + string.digits, k=10)), "content": row["content"],
            "type": row.get("type", "fact"), "from": row.get("from", "agent"), "tier": "episodic", "created_at": at,
            "host": "linggen", **({"scope": about} if about else {}),
            **({"occurred_at": row["occurred_at"]} if re.match(r"2026-\d\d-\d\dT", str(row.get("occurred_at"))) else {}),
            **({"status": row["status"]} if row.get("status") == "todo" else {})}


def dream(o):
    """The month's notes through the real dream mission, night after night, until
    no day waits. The store stays, so a stopped run goes on where it was."""
    w = World(o.label, o.binary, o.model)
    o.home = w.home
    runs = o.dir / "nights.jsonl"
    if o.fresh or not (w.home / ".linggen/memory").exists():
        with w:
            for text in PROFILE:
                w.mem("add", {"content": text, "type": "fact", "from": "user", "tier": "core", "user_directed": True})
        by = {m["id"]: m for m in month(o.part)}
        random.seed(1)
        kept = [dated(o, by, r, i, row) for i, r in enumerate(lines(W / "runs" / o.notes / "capture.jsonl"))
                if r["try"] == 0 and r["id"] in by for row in r["rows"] if row.get("content")]
        (o.dir / "notes.jsonl").write_text("".join(json.dumps(r, ensure_ascii=False) + "\n" for r in kept))
        w.cli("--episodic", "import", str(o.dir / "notes.jsonl"))
        runs.unlink(missing_ok=True)
    with w:
        while time.time() < o.end:
            left = [d for d in w.mem("days", {"undreamed_only": True})["days"]]
            waits = w.mem("cues", {"limit": 1})["waiting"]
            if not left and (not waits or len(lines(runs)) > 12):
                break
            start = time.time()
            status, messages = w.dream()
            said = [m["content"] for m in messages if m["from_id"] == "memory" and not m["content"].startswith("{")]
            add_line(runs, {"status": status, "secs": round(time.time() - start), "days_before": len(left), "said": said})
            print("night", status, round(time.time() - start), "s; days before", len(left), flush=True)
        rows = w.rows()
    (o.dir / "rows.jsonl").write_text("".join(json.dumps({k: v for k, v in r.items() if k != "vector"}, ensure_ascii=False) + "\n" for r in rows))
    score_dream(o)


def score_dream(o):
    rows, notes = lines(o.dir / "rows.jsonl"), lines(o.dir / "notes.jsonl")
    if not rows:
        return
    facts = [r for r in rows if r["tier"] == "semantic" and r["type"] in ("fact", "preference")]
    by = collections.Counter(r["tier"] for r in rows)
    print(f"  notes staged {len(notes)}; now {dict(by)}; facts {len(facts)}; notes to a fact {len(notes) / max(1, len(facts)):.1f}")
    if o.show:
        for r in sorted(rows, key=lambda r: (r["tier"], r["created_at"])):
            print("  ", r["tier"], r["type"], r["from"], (r.get("occurred_at") or r["created_at"])[:10], "→" + r["superseded_by"] if r.get("superseded_by") else "", r["content"])


# ── ten months later ────────────────────────────────────────────────────────

LINE = re.compile(r"From memory \([^)]*\): [^\n]*")


def ask(o):
    """Each question in a fresh talk with Ling, today: what came by itself, what
    her searches brought, and what she answered."""
    out = o.dir / "ask.jsonl"
    done = {r["ask"] for r in lines(out)}
    # She may write while she answers: the questions get a copy of the store.
    w = World(o.label + "-asked", o.binary, o.model)
    if not done:
        shutil.rmtree(w.home, ignore_errors=True)
        subprocess.run(["cp", "-c", "-R", str(World(o.label, o.binary, o.model).home), str(w.home)], check=True)
    with w:
        for q in questions(o.part):
            if q["ask"] in done:
                continue
            if time.time() > o.end:
                return print("stopped; run again to go on")
            start = time.time()
            _, ms = w.chat(q["ask"], wait=300, or_leave=True)
            came = [l for m in ms if m["from_id"] == "memory-recall" for l in LINE.findall(m["content"])]
            found = [m["content"] for m in ms if m["from_id"] == "system" and "memory_search: success" in m["content"]]
            reply = [m["content"] for m in ms if m["from_id"] == "ling" and not m["content"].startswith("{")][-1:]
            r = {**q, "came": came, "found": found, "reply": reply, "secs": round(time.time() - start, 1)}
            add_line(out, r)
            print(verdict(r), q["ask"], "->", reply, flush=True)


def verdict(r):
    return tuple(says(" ".join(t), r["needs"]) for t in (r["came"], r["came"] + r["found"], r["reply"]))


def score_ask(o):
    asked = [r for r in lines(o.dir / "ask.jsonl") if o.part in ("all", r["part"])]
    needs = {q["ask"]: q["needs"] for q in questions("all")}
    v = [verdict(r | {"needs": needs[r["ask"]]}) for r in asked]
    if v:
        print(f"  of {len(v)} questions: came unasked {sum(x[0] for x in v)}, or she searched {sum(x[1] for x in v)}, answered right {sum(x[2] for x in v)}")
    if o.show:
        for r, x in zip(asked, v):
            if not x[2]:
                print("  ", x, r["ask"], "->", r["reply"])


def score(o):
    score_capture(o)
    score_dream(o)
    score_ask(o)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("step", choices=["record", "capture", "dream", "ask", "score"])
    p.add_argument("label")
    p.add_argument("--part", default="open", choices=["open", "held", "all"])
    p.add_argument("--binary", default=str(HERE.parents[2] / "target/fast/ling"))
    p.add_argument("--model", default="qwen4:35b-a3b-nvfp4")
    p.add_argument("--notes")
    p.add_argument("--tries", type=int, default=1)
    p.add_argument("--minutes", type=float, default=9)
    p.add_argument("--sample", action="store_true")
    p.add_argument("--ids", help="these messages alone, with commas")
    p.add_argument("--fresh", action="store_true")
    p.add_argument("--show", action="store_true")
    o = p.parse_args()
    o.end, o.dir, o.notes = time.time() + o.minutes * 60, W / "runs" / o.label, o.notes or o.label
    o.dir.mkdir(parents=True, exist_ok=True)
    globals()[o.step](o)


if __name__ == "__main__":
    sys.exit(main())
