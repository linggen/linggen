"""A scratch engine for the month: its own home, its own port, local models only.

Everything lives under ~/.cache/linggen-daynotes; the person's store and the
ports 9527 / 9528 are never touched. The engine runs in a sandbox that lets it
reach its own files and the local model alone. Its model address is a recorder (below), so that the
exact request the engine composes can be replayed with another message."""
import http.server, json, os, pathlib, re, signal, subprocess, threading, time, urllib.error, urllib.request

HERE = pathlib.Path(__file__).resolve().parent
W = pathlib.Path(os.environ.get("MONTH_DIR", pathlib.Path.home() / ".cache/linggen-daynotes"))
PORT = int(os.environ.get("MONTH_PORT", "19741"))
RECORDER = PORT + 1
OLLAMA = os.environ.get("MONTH_OLLAMA", "http://127.0.0.1:11434")
CONFIG = """language = "en"
[server]
port = {port}
[agent]
max_iters = 60
suggest_followups = false
daily_session = false
[routing]
default_models = ["local"]
model_fallback = false
[pet]
model = "local"
muted = true
[[models]]
id = "local"
provider = "ollama"
url = "http://127.0.0.1:{recorder}"
model = "{model}"
keep_alive = "30m"
context_window = 65536
supports_tools = true
"""
# Ling has a shell here: neither the person's files nor their own Linggen may
# be within its reach.
SANDBOX = """(version 1)
(allow default)
(deny network-outbound (remote ip "*:*"))
(allow network-outbound (remote ip "localhost:{port}") (remote ip "localhost:{recorder}"))
(deny file-read* file-write* (subpath "{real}"))
(allow file-read-metadata (subpath "{real}"))
(allow file-read* file-write* (subpath "{home}"))
(allow file-read* process-exec (literal "{binary}"))
"""


def lines(path):
    path = pathlib.Path(path)
    return [json.loads(l) for l in path.read_text().splitlines() if l.strip()] if path.exists() else []


def http_json(method, url, body=None, timeout=100):
    req = urllib.request.Request(url, method=method, headers={"Content-Type": "application/json"},
                                 data=json.dumps(body).encode() if body is not None else None)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            raw = r.read()
    except urllib.error.HTTPError as e:
        raise RuntimeError(f"{url}: {e.code} {e.read()[:400]}")
    return json.loads(raw) if raw else None


class Recorder(http.server.BaseHTTPRequestHandler):
    """Passes the engine's calls to the local model on, and keeps each body.
    With `answer` set, no model is asked: that text is what it said."""
    bodies, answer, protocol_version = [], None, "HTTP/1.0"

    def log_message(self, *_): pass

    def relay(self, data):
        req = urllib.request.Request(OLLAMA + self.path, data=data, method=self.command,
                                     headers={"Content-Type": "application/json"})
        try:
            up = urllib.request.urlopen(req, timeout=1800)
        except urllib.error.HTTPError as e:
            up = e
        self.send_response(up.status if hasattr(up, "status") else up.code)
        self.send_header("Content-Type", "application/x-ndjson")
        self.end_headers()
        try:
            while chunk := up.read1(65536):
                self.wfile.write(chunk)
                self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass

    def do_GET(self): self.relay(None)

    def do_POST(self):
        data = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if self.path == "/api/chat":
            Recorder.bodies.append(json.loads(data))
            if Recorder.answer:
                said = {"message": {"role": "assistant", "content": Recorder.answer}, "done": True, "done_reason": "stop"}
                self.send_response(200)
                self.send_header("Content-Type", "application/x-ndjson")
                self.end_headers()
                return self.wfile.write(json.dumps(said).encode() + b"\n")
        self.relay(data)


class World:
    def __init__(self, name, binary, model):
        self.home, self.binary, self.model = W / "homes" / name, binary, model
        self.url = f"http://127.0.0.1:{PORT}"

    def up(self):
        data = self.home / ".linggen"
        (data / "config").mkdir(parents=True, exist_ok=True)
        (self.home / ".cache").mkdir(exist_ok=True)
        cache = self.home / ".cache/huggingface"
        if not cache.exists():  # a clone: nothing writes to the person's copy
            (cache / "hub").mkdir(parents=True)
            src = pathlib.Path.home() / ".cache/huggingface/hub/models--Qwen--Qwen3-Embedding-0.6B"
            subprocess.run(["cp", "-c", "-R", str(src), str(cache / "hub")], check=True)
        (data / "config/linggen.runtime.toml").write_text(CONFIG.format(port=PORT, recorder=RECORDER, model=self.model))
        (W / "offline.sb").write_text(SANDBOX.format(port=PORT, recorder=RECORDER, real=pathlib.Path.home(),
                                                      home=self.home, binary=pathlib.Path(self.binary).resolve()))
        self.recorder = http.server.ThreadingHTTPServer(("127.0.0.1", RECORDER), Recorder)
        threading.Thread(target=self.recorder.serve_forever, daemon=True).start()
        env = {"PATH": os.environ["PATH"], "USER": "alex", "HOME": str(self.home), "TMPDIR": os.environ.get("TMPDIR", ""),
               "LINGGEN_HOME": str(data), "LINGGEN_DATA_DIR": str(data), "LINGGEN_NO_BONJOUR": "1",
               "LINGGEN_NO_TELEMETRY": "1", "LING_MEM_NO_TELEMETRY": "1", "LINGJING_CLOUD": "0"}
        subprocess.Popen(["/usr/bin/sandbox-exec", "-f", str(W / "offline.sb"), str(self.binary), "--web", "--host",
                          "127.0.0.1", "--port", str(PORT), "--root", str(self.home)], env=env,
                         stdout=open(self.home / "log", "a"), stderr=subprocess.STDOUT)
        for _ in range(900):
            try:
                self.mem("search", {"query": "warm up please", "limit": 1, "uncounted": True})
                return self
            except Exception as e:
                err = e
                time.sleep(1)
        raise err

    def down(self):
        """Stops the engine whose pid file is in this scratch home, and no other."""
        pid_file = self.home / ".linggen/ling.pid"
        if pid_file.exists():
            pid = int(re.search(r"\d+", pid_file.read_text()).group(0))
            cmd = subprocess.run(["ps", "-o", "command=", "-p", str(pid)], capture_output=True, text=True).stdout
            if str(self.home) in cmd:
                os.kill(pid, signal.SIGTERM)
                for _ in range(120):
                    if subprocess.run(["ps", "-p", str(pid)], capture_output=True).returncode:
                        break
                    time.sleep(0.5)
        if getattr(self, "recorder", None):
            self.recorder.shutdown()
            self.recorder.server_close()

    def __enter__(self): return self.up()

    def __exit__(self, *_): self.down()

    def api(self, method, path, body=None): return http_json(method, self.url + path, body)

    def mem(self, verb, body): return self.api("POST", "/api/memory/" + verb, body)["data"]

    def rows(self):
        return [r for episodic in (False, True) for r in self.mem("list", {"limit": 1000, "episodic": episodic})]

    def cli(self, *args, stdin=None):
        env = {"PATH": os.environ["PATH"], "HOME": str(self.home), "LINGGEN_HOME": str(self.home / ".linggen"),
               "LINGGEN_NO_TELEMETRY": "1", "LING_MEM_NO_TELEMETRY": "1"}
        return subprocess.run([str(self.binary), "mem", "--data-dir", str(self.home / ".linggen"), *args], env=env,
                              input=stdin, check=True, capture_output=True, text=True).stdout

    def messages(self, sid):
        found = [p for p in (self.home / ".linggen").rglob("messages.jsonl") if sid in str(p)]
        return lines(found[0]) if found else []

    def chat(self, say, sid=None, root=None, wait=1500, or_leave=False):
        """One turn with Ling, to its end, or, with `or_leave`, as far as it got: she may be
        waiting for a yes nobody gives. Returns the session and its messages."""
        sid = self.api("POST", "/api/chat", {"project_root": str(root or self.home), "agent_id": "ling",
                                             "message": say, "session_id": sid})["session_id"]
        end, idle = time.time() + wait, 0
        time.sleep(1)
        while idle < 4:
            if time.time() > end:
                if or_leave:
                    break
                raise RuntimeError("the turn did not end in time")
            run = self.api("GET", "/api/sessions/running?session_id=" + sid)
            idle = 0 if (run.get("turn") or run.get("tasks") or run.get("subagents")) else idle + 1
            time.sleep(0.5)
        return sid, self.messages(sid)

    def dream(self, wait=3000):
        sid = self.api("POST", "/api/missions/dream/trigger", {})["session_id"]
        end = time.time() + wait
        while time.time() < end:
            runs = self.api("GET", "/api/missions/dream/runs")
            runs = runs["runs"] if isinstance(runs, dict) else runs
            mine = [r for r in runs if r.get("session_id") == sid]
            if mine and mine[0]["status"] not in ("running", "queued", "pending"):
                return mine[0]["status"], self.messages(sid)
            time.sleep(2)
        return "timeout", self.messages(sid)
