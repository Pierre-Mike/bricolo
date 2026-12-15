#!/usr/bin/env python3
"""rex: a bricolo sidecar that is the only part of the app that talks to Rex.

Scripts and plugins call these endpoints instead of running `rex` themselves.
Standard library only. Binds 127.0.0.1:8800, or $SIDECAR_PORT.

    GET  /health                      {"ready": true} once `rex` runs and its server answers.
    GET  /status                      Every terminal pane whose program reported a status to
                                      Rex (Claude Code does), as JSON. ?format=lines gives one
                                      tab-separated line per pane for Lua:
                                      state, kind, block, session label, title.
    GET  /capture?block=ID&lines=N    The pane's last N lines of text (default 60).
    POST /send?block=ID&enter=1       Types the body into the pane, then Enter if enter=1.
    POST /focus?block=ID              Focuses the pane and makes its tab the active one.
    POST /layout?name=NAME&agent=CMD  Body: a project directory. Opens a session named NAME
                                      (default: the folder name) with CMD (default claude) on
                                      top and a shell below. Reuses a session with that name.

Every request except /health needs the header `X-Bricolo: 1` and no `Origin` header.
A web page can POST to localhost, and /send types into your shells, so this
keeps browsers out.

Environment: REX_BIN, the absolute path of `rex` (the node runs with a short PATH).
"""

import json
import os
import shutil
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

HOST = "127.0.0.1"
PORT = int(os.environ.get("SIDECAR_PORT", "8800"))
MAX_BODY = 1024 * 1024
TERMINAL_CREATOR = "com.superlogical.terminal"

# Most urgent first: a pane shows the most urgent of its records.
STATE_ORDER = ["blocked", "error", "working", "done", "idle"]

ready = threading.Event()
health_error = "starting"


class RexError(Exception):
    pass


# ---------- pure helpers (no rex calls), tested directly ----------

def normalize_state(state):
    """Rex says to treat an unknown state as idle."""
    return state if state in STATE_ORDER else "idle"


def pick_record(records):
    """The record that best describes the pane: the most urgent state, then the newest."""
    if not records:
        return None
    newest_first = sorted(records, key=lambda r: r.get("updated_at", ""), reverse=True)
    return min(newest_first, key=lambda r: STATE_ORDER.index(normalize_state(r.get("state"))))


def is_stale(record, foreground):
    """A record left by a program that has since left the foreground."""
    owner = (record or {}).get("owner")
    if not owner or not foreground:
        return False
    return owner.get("pid") != foreground.get("pid")


def pane_summary(session, block, record, title):
    return {
        "session": session["session_id"],
        "session_label": session.get("label", ""),
        "block": block["block_id"],
        "label": block.get("label", ""),
        "title": title or "",
        "app": record.get("effective_app") or record.get("app") or "",
        "state": normalize_state(record.get("state")),
        "kind": record.get("kind", ""),
        "msg": record.get("msg", ""),
        "updated_at": record.get("updated_at", ""),
    }


def count_states(panes):
    counts = {state: 0 for state in STATE_ORDER}
    for pane in panes:
        counts[pane["state"]] += 1
    return counts


def _clean(text):
    return " ".join(str(text).split())


def status_lines(panes):
    return "".join(
        "\t".join(_clean(p[k]) for k in ("state", "kind", "block", "session_label", "title")) + "\n"
        for p in panes
    )


def last_lines(text, n):
    if not text.strip():
        return ""
    return "\n".join(text.rstrip("\n").split("\n")[-n:]) + "\n"


def project_name(directory, name):
    return name or os.path.basename(os.path.normpath(directory)) or "project"


# ---------- rex calls ----------

def rex_bin():
    return os.environ.get("REX_BIN") or shutil.which("rex") or "rex"


def rex(*args, timeout=10):
    try:
        done = subprocess.run([rex_bin(), *args], capture_output=True, text=True, timeout=timeout)
    except FileNotFoundError:
        raise RexError(f"cannot find rex at {rex_bin()}; set REX_BIN")
    except subprocess.TimeoutExpired:
        raise RexError(f"rex {args[0]} took longer than {timeout}s")
    if done.returncode != 0:
        raise RexError((done.stderr or done.stdout).strip() or f"rex {args[0]} failed")
    return done.stdout


def rex_json(*args):
    out = rex(*args)
    return json.loads(out) if out.strip() else {}


def sessions():
    return rex_json("ls", "--json").get("sessions", [])


def blocks(session_id):
    return rex_json("api", "call", "-s", session_id, "session.list_blocks", "{}").get("blocks", [])


def block_call(block_id, method):
    return rex_json("block", "call", "-b", block_id, method, "{}")


def collect_status():
    panes = []
    for session in sessions():
        for block in blocks(session["session_id"]):
            if block.get("creator_name") != TERMINAL_CREATOR:
                continue
            block_id = block["block_id"]
            try:
                record = pick_record(block_call(block_id, "program_status").get("records", []))
                if record is None:
                    continue
                if is_stale(record, block_call(block_id, "process").get("foreground")):
                    continue
                title = block_call(block_id, "title").get("title", "")
            except RexError as e:  # a pane closed while we looked: skip it
                sys.stderr.write(f"skip {block_id}: {e}\n")
                continue
            panes.append(pane_summary(session, block, record, title))
    return {"panes": panes, "counts": count_states(panes)}


def capture(block_id, n):
    return last_lines(rex("capture", "-b", block_id, "--trim", "--unwrap"), n)


def send(block_id, text, enter):
    if text:
        rex("send", "-b", block_id, "--", text)
    if enter:
        rex("send-key", "-b", block_id, "enter")


def focus(block_id):
    rex("focus", block_id)


def open_layout(directory, name, agent):
    if not os.path.isdir(directory):
        raise ValueError(f"not a directory: {directory}")
    name = project_name(directory, name)
    for session in sessions():
        if session.get("label") == name:
            return {"session": session["session_id"], "reused": True}
    created = rex_json("new", name, "-c", directory, "--json", "--", *agent.split())
    session_id = created.get("session_id")
    if not session_id:
        raise RexError(f"rex new gave no session_id: {created}")
    args = ["split", "-s", session_id, "--split", "below", "--ratio", "30",
            "--focus=false", "-c", directory, "--json"]
    rex_json(*args)
    return {"session": session_id, "reused": False}


def warm_up():
    """Waits until rex runs and its server answers. Retries every 5 s, so
    /health turns ready once the Rex app starts."""
    global health_error
    while True:
        try:
            sessions()  # proves both that rex runs and that its server answers
            health_error = ""
            ready.set()
            print("rex answers", flush=True)
            return
        except (RexError, ValueError) as e:
            if health_error != str(e):
                print(f"waiting for rex: {e}", flush=True)
            health_error = str(e)
            time.sleep(5)


# ---------- HTTP ----------

class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        url = urlparse(self.path)
        q = parse_qs(url.query)
        if url.path == "/health":
            body = {"ready": ready.is_set()}
            if health_error:
                body["error"] = health_error
            self.reply(200, json.dumps(body), "application/json")
            return
        if not self.allowed():
            return
        if url.path == "/status":
            self.run(lambda: self.status_reply(q))
        elif url.path == "/capture":
            block = self.need(q, "block")
            if block:
                self.run(lambda: (200, capture(block, int(q.get("lines", ["60"])[0])), None))
        else:
            self.reply(404, "no such endpoint\n")

    def do_POST(self):
        url = urlparse(self.path)
        q = parse_qs(url.query)
        if not self.allowed():
            return
        length = int(self.headers.get("Content-Length") or 0)
        if length > MAX_BODY:
            self.reply(413, "the body is larger than 1 MiB\n")
            return
        text = self.rfile.read(length).decode("utf-8", "replace")
        if url.path == "/send":
            block = self.need(q, "block")
            if block:
                enter = q.get("enter", ["0"])[0] in ("1", "true")
                self.run(lambda: self.send_reply(block, text, enter))
        elif url.path == "/focus":
            block = self.need(q, "block")
            if block:
                self.run(lambda: (focus(block), (200, "focused\n", None))[1])
        elif url.path == "/layout":
            directory = os.path.expanduser(text.strip())
            name = q.get("name", [""])[0]
            agent = q.get("agent", ["claude"])[0]
            self.run(lambda: (200, json.dumps(open_layout(directory, name, agent)), "application/json"))
        else:
            self.reply(404, "no such endpoint\n")

    def status_reply(self, q):
        status = collect_status()
        if q.get("format", [""])[0] == "lines":
            return 200, status_lines(status["panes"]), None
        return 200, json.dumps(status), "application/json"

    def send_reply(self, block, text, enter):
        send(block, text, enter)
        return 200, "sent\n", None

    def allowed(self):
        if self.headers.get("Origin") or self.headers.get("X-Bricolo") != "1":
            self.reply(403, "send the header X-Bricolo: 1, and no Origin header\n")
            return False
        if not ready.is_set():
            self.reply(503, f"rex is not answering yet: {health_error}\n")
            return False
        return True

    def need(self, q, key):
        value = q.get(key, [""])[0]
        if not value:
            self.reply(400, f"missing ?{key}=\n")
        return value

    def run(self, work):
        try:
            status, body, content_type = work()
        except ValueError as e:
            self.reply(400, f"{e}\n")
            return
        except RexError as e:
            self.reply(502, f"rex: {e}\n")
            return
        except Exception as e:
            self.reply(500, f"{type(e).__name__}: {e}\n")
            return
        self.reply(status, body, content_type or "text/plain; charset=utf-8")

    def reply(self, status, body, content_type="text/plain; charset=utf-8"):
        data = body.encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, format, *args):
        sys.stderr.write("%s %s\n" % (self.command, format % args))


def main():
    server = ThreadingHTTPServer((HOST, PORT), Handler)
    threading.Thread(target=warm_up, daemon=True).start()
    print(f"rex sidecar listening on http://{HOST}:{PORT} (rex: {rex_bin()})", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
