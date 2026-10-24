"""Shared helpers for the iterm-orchestrator test graph. Every node talks to one container, `iterm-orchestrator-tg`,
running the iterm-orchestrator daemon with the fake iTerm backend, so nothing touches the host's iTerm2."""
from __future__ import annotations

import json
import subprocess
import time
import urllib.error
import urllib.request
from pathlib import Path

CONTAINER = "iterm-orchestrator-tg"
LABEL = "iterm-orchestrator-test-graph=1"
IMAGE = "iterm-orchestrator-test:tg"
TOKEN = "iterm-orchestrator-test-token"
REPO_ROOT = Path(__file__).resolve().parents[2]


def sh(*args: str, input: str | None = None, check: bool = True, timeout: int = 600) -> subprocess.CompletedProcess:
    out = subprocess.run(list(args), input=input, capture_output=True, text=True, timeout=timeout)
    if check and out.returncode != 0:
        raise RuntimeError(f"{' '.join(args[:4])}... exited {out.returncode}: {out.stderr.strip()[-2000:]}")
    return out


def sh_bytes(*args: str, timeout: int = 120) -> bytes:
    out = subprocess.run(list(args), capture_output=True, timeout=timeout)
    if out.returncode != 0:
        raise RuntimeError(f"{' '.join(args[:4])}... exited {out.returncode}: {out.stderr.decode()[-2000:]}")
    return out.stdout


def dexec(script: str, input: str | None = None, check: bool = True) -> str:
    """Run a shell snippet inside the container."""
    return sh("docker", "exec", "-i", CONTAINER, "sh", "-c", script, input=input, check=check).stdout


def put_file(path: str, content: str) -> None:
    dexec(f"mkdir -p \"$(dirname '{path}')\" && cat > '{path}'", input=content)


def read_file(path: str) -> str:
    return dexec(f"cat '{path}' 2>/dev/null || true")


def base_url() -> str:
    port = sh("docker", "port", CONTAINER, "47621/tcp").stdout.strip().splitlines()[0]
    return f"http://{port}"


def _decode(raw: str):
    try:
        return json.loads(raw) if raw else None
    except json.JSONDecodeError:
        return raw  # /hook and /health answer plain text


def api(method: str, path: str, body: dict | None = None, ok_statuses=(200,)):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(base_url() + path, data=data, method=method,
                                 headers={"content-type": "application/json", "x-iterm-orchestrator-token": TOKEN})
    try:
        with urllib.request.urlopen(req, timeout=15) as r:
            return _decode(r.read().decode())
    except urllib.error.HTTPError as e:
        if e.code in ok_statuses:
            return _decode(e.read().decode())
        raise RuntimeError(f"{method} {path} -> {e.code}: {e.read().decode()[:500]}") from e


def hook(pane: str, event: str, session_id: str, cwd: str, transcript: str, provider: str = "claude") -> None:
    api("POST", f"/hook/{provider}", {"provider": provider, "pane": f"w0t1p0:{pane}", "payload": {
        "hook_event_name": event, "session_id": session_id, "cwd": cwd, "transcript_path": transcript}})


def panes_file() -> list[dict]:
    return json.loads(read_file("/fake/sessions.json") or "[]")


def set_panes(panes: list[dict]) -> None:
    put_file("/fake/sessions.json.tmp", json.dumps(panes, indent=2))
    dexec("mv /fake/sessions.json.tmp /fake/sessions.json")


def update_pane(pane_id: str, **fields) -> None:
    panes = panes_file()
    for p in panes:
        if p["id"] == pane_id:
            p.update(fields)
    set_panes(panes)


def transcript_line(role: str, text: str) -> str:
    return json.dumps({"type": role, "message": {"content": [{"type": "text", "text": text}]}})


def wait_until(fn, timeout: float = 20.0, every: float = 0.5, what: str = "condition"):
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        try:
            last = fn()
            if last:
                return last
        except Exception as e:  # noqa: BLE001 — keep polling, report the last error
            last = e
        time.sleep(every)
    raise TimeoutError(f"timed out after {timeout}s waiting for {what}; last={last!r}")


def session(session_id: str) -> dict:
    return api("GET", f"/sessions/{session_id}")


def writes() -> list[dict]:
    return [json.loads(l) for l in read_file("/fake/writes.jsonl").splitlines() if l.strip()]


def finish(result_cls, node_id: str, checks: dict[str, bool], **publish):
    """Pass only if every named check holds; every check is recorded as an assertion."""
    failed = [k for k, ok in checks.items() if not ok]
    r = result_cls.fail(node_id, "failed: " + ", ".join(failed)) if failed else result_cls.pass_(node_id)
    for k, ok in checks.items():
        r = r.assertion(k, bool(ok))
    for k, v in publish.items():
        r = r.publish(k, str(v))
    return r
