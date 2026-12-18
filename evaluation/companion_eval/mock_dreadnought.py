"""Deterministic mock Dreadnought HTTP/SSE server and non-mutating live proxy."""

from __future__ import annotations

import http.client
import json
import re
import threading
import time
import urllib.parse
from dataclasses import dataclass, field
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any


@dataclass
class RecordedRequest:
    """Single HTTP request observed by the mock/proxy server."""

    seq: int
    ts_ms: int
    method: str
    path: str
    body: dict[str, Any]
    task_kind: str
    rule_id: str | None
    response_preview: str


def classify_prompt_kind(messages: list[dict[str, Any]]) -> str:
    sys_txt = "\n".join(str(m.get("content", "")) for m in messages if m.get("role") == "system")
    if "Extract up to" in sys_txt:
        return "cove_questions"
    if "Answer the verification question using ONLY" in sys_txt:
        return "cove_blind_qa"
    if "Compare the Draft" in sys_txt:
        return "cove_cross_check"
    if "Revise the draft" in sys_txt:
        return "cove_revise"
    if "appraise the subtle emotional shift" in sys_txt:
        return "emotion_appraisal"
    if "You are a memory extraction engine" in sys_txt:
        return "engram_extract"
    if "Classify the user turn into one JSON object" in sys_txt or "Classify the user's message" in sys_txt:
        return "context_classify"
    if "turn_summary" in sys_txt or "Summarize" in sys_txt:
        return "summary"
    return "chat"


def _match_rule(rule: dict[str, Any], body: dict[str, Any], task_kind: str, seq: int) -> bool:
    cond = rule.get("match", {})
    if "kind" in cond and cond["kind"] != task_kind:
        return False
    if "call_index" in cond and int(cond["call_index"]) != seq:
        return False
    msgs = body.get("messages", [])
    sys_txt = "\n".join(str(m.get("content", "")) for m in msgs if m.get("role") == "system")
    usr_msgs = [str(m.get("content", "")) for m in msgs if m.get("role") == "user"]
    last_user = usr_msgs[-1] if usr_msgs else ""
    all_txt = "\n".join(str(m.get("content", "")) for m in msgs)
    if "last_user_contains" in cond and cond["last_user_contains"] not in last_user:
        return False
    if "last_user_regex" in cond and not re.search(cond["last_user_regex"], last_user):
        return False
    if "system_contains" in cond and cond["system_contains"] not in sys_txt:
        return False
    if "any_message_contains" in cond and cond["any_message_contains"] not in all_txt:
        return False
    if "history_contains" in cond and not any(cond["history_contains"] in str(m.get("content", "")) for m in msgs[:-1]):
        return False
    return True


def _default_reply(task_kind: str, body: dict[str, Any]) -> str:
    msgs = body.get("messages", [])
    last_user = next((str(m.get("content", "")) for m in reversed(msgs) if m.get("role") == "user"), "")
    if task_kind == "cove_questions":
        return json.dumps({"questions": ["What facts establish the main claim?"]})
    if task_kind == "cove_blind_qa":
        return f"Evidence check result based solely on retrieved context for: {last_user[:120]}"
    if task_kind == "cove_cross_check":
        return json.dumps({"discrepancies": []})
    if task_kind == "cove_revise":
        return last_user.splitlines()[-1] if last_user else "Verified response."
    if task_kind == "emotion_appraisal":
        return json.dumps({"d_pleasure": 0.0, "d_arousal": 0.0, "d_dominance": 0.0, "direction_tag": "neutral", "has_memory_cue": False})
    if task_kind == "engram_extract":
        return json.dumps({"facts": []})
    if task_kind == "context_classify":
        return json.dumps({"category": "temporary_context", "confidence": 0.7})
    if body.get("_recall_echo"):
        return "\n".join(str(m.get("content", "")) for m in msgs)
    return f"Acknowledged: {last_user[:120]}"


@dataclass
class MockServerConfig:
    model_id: str = "mock-dreadnought-qwen3.5"
    max_model_len: int = 8192
    rules: list[dict[str, Any]] = field(default_factory=list)
    forward_to: str | None = None


class MockDreadnoughtServer:
    """Thread-safe HTTP/SSE mock Dreadnought server or pass-through live proxy."""

    def __init__(self, config: MockServerConfig | None = None) -> None:
        self.config = config or MockServerConfig()
        self._lock = threading.Lock()
        self._records: list[RecordedRequest] = []
        self._seq = 0
        self._kind_seq: dict[str, int] = {}
        self._server: ThreadingHTTPServer | None = None
        self._thread: threading.Thread | None = None

    @property
    def url(self) -> str:
        assert self._server is not None
        host, port = self._server.server_address
        return f"http://{host}:{port}"

    def set_rules(self, rules: list[dict[str, Any]]) -> None:
        with self._lock:
            self.config.rules = list(rules)

    def clear_records(self) -> None:
        with self._lock:
            self._records.clear()
            self._seq = 0
            self._kind_seq.clear()

    def records(self) -> list[RecordedRequest]:
        with self._lock:
            return list(self._records)

    def start(self) -> str:
        parent = self

        class _Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
                return

            def do_GET(self) -> None:  # noqa: N802
                if parent.config.forward_to:
                    self._proxy_get()
                    return
                if self.path.startswith("/health"):
                    self._send_json(200, {"status": "ok"})
                    return
                if self.path.startswith("/v1/models"):
                    self._send_json(
                        200,
                        {
                            "object": "list",
                            "data": [{"id": parent.config.model_id, "max_model_len": parent.config.max_model_len}],
                        },
                    )
                    return
                self._send_json(404, {"error": "not found"})

            def do_POST(self) -> None:  # noqa: N802
                length = int(self.headers.get("Content-Length", "0"))
                raw = self.rfile.read(length) if length > 0 else b"{}"
                try:
                    body = json.loads(raw.decode("utf-8"))
                except Exception:  # noqa: BLE001
                    body = {"_raw": raw.decode("utf-8", errors="replace")}

                if parent.config.forward_to:
                    self._proxy_post(body, raw)
                    return

                task_kind = classify_prompt_kind(body.get("messages", []))
                with parent._lock:
                    parent._seq += 1
                    seq = parent._seq
                    kseq = parent._kind_seq.get(task_kind, 0) + 1
                    parent._kind_seq[task_kind] = kseq
                    matched: dict[str, Any] | None = None
                    for r in parent.config.rules:
                        if _match_rule(r, body, task_kind, kseq):
                            matched = r
                            break

                if matched and matched.get("delay_ms"):
                    time.sleep(float(matched["delay_ms"]) / 1000.0)

                status_code = int(matched.get("http_status", 200)) if matched else 200
                if status_code != 200:
                    err_body = matched.get("error_body", {"error": "simulated error"}) if matched else {"error": "error"}
                    parent._record(seq, self.command, self.path, body, task_kind, matched, f"HTTP {status_code}")
                    self._send_json(status_code, err_body)
                    return

                content = matched.get("reply") if matched and "reply" in matched else _default_reply(task_kind, body)
                if matched and matched.get("reply_from_system_prefix"):
                    msgs = body.get("messages", [])
                    content = "\n".join(str(m.get("content", "")) for m in msgs if m.get("role") == "system")
                if matched and matched.get("empty_response"):
                    content = ""
                reasoning = matched.get("reasoning") if matched else None
                full_text = f"<think>{reasoning}</think>\n{content}" if reasoning else str(content)
                parent._record(seq, self.command, self.path, body, task_kind, matched, full_text[:200])

                if body.get("stream"):
                    self._send_sse(full_text, matched or {})
                else:
                    self._send_json(
                        200,
                        {
                            "id": f"chatcmpl-{seq}",
                            "object": "chat.completion",
                            "model": body.get("model") or parent.config.model_id,
                            "choices": [{"index": 0, "message": {"role": "assistant", "content": full_text}, "finish_reason": "stop"}],
                            "usage": {"prompt_tokens": 16, "completion_tokens": max(1, len(full_text.split()))},
                        },
                    )

            def _send_json(self, code: int, payload: Any) -> None:
                data = json.dumps(payload).encode("utf-8")
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(data)
                self.wfile.flush()
                self.close_connection = True

            def _send_sse(self, text: str, rule: dict[str, Any]) -> None:
                chunks = rule.get("stream_chunks")
                if not chunks:
                    step = max(4, len(text) // 4) if len(text) > 8 else max(1, len(text))
                    chunks = [text[i : i + step] for i in range(0, len(text), step)] if text else []
                chunk_delay = float(rule.get("chunk_delay_ms", 8)) / 1000.0
                drop_after = rule.get("drop_after_chunks")
                omit_done = bool(rule.get("omit_done", False))
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Cache-Control", "no-cache")
                self.send_header("Connection", "close")
                self.end_headers()
                try:
                    for idx, piece in enumerate(chunks):
                        if drop_after is not None and idx >= int(drop_after):
                            self.wfile.flush()
                            self.close_connection = True
                            return
                        ev = {"id": f"cmpl-chunk-{idx}", "choices": [{"index": 0, "delta": {"content": piece}, "finish_reason": None}]}
                        self.wfile.write(f"data: {json.dumps(ev)}\n\n".encode("utf-8"))
                        self.wfile.flush()
                        if chunk_delay > 0:
                            time.sleep(chunk_delay)
                    fin = {"id": "cmpl-done", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": {"completion_tokens": max(1, len(text.split()))}}
                    self.wfile.write(f"data: {json.dumps(fin)}\n\n".encode("utf-8"))
                    if not omit_done:
                        self.wfile.write(b"data: [DONE]\n\n")
                    self.wfile.flush()
                except OSError:
                    pass
                finally:
                    self.close_connection = True

            def _proxy_get(self) -> None:
                parsed = urllib.parse.urlparse(parent.config.forward_to or "")
                conn = http.client.HTTPConnection(parsed.hostname, parsed.port or 80, timeout=120)
                conn.request("GET", self.path)
                resp = conn.getresponse()
                raw = resp.read()
                self.send_response(resp.status)
                for k, v in resp.getheaders():
                    if k.lower() not in {"transfer-encoding", "connection"}:
                        self.send_header(k, v)
                self.send_header("Content-Length", str(len(raw)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(raw)
                self.wfile.flush()
                self.close_connection = True
                conn.close()

            def _proxy_post(self, body: dict[str, Any], raw_req: bytes) -> None:
                parsed = urllib.parse.urlparse(parent.config.forward_to or "")
                conn = http.client.HTTPConnection(parsed.hostname, parsed.port or 80, timeout=180)
                headers = {"Content-Type": "application/json", "Content-Length": str(len(raw_req))}
                conn.request("POST", self.path, body=raw_req, headers=headers)
                resp = conn.getresponse()
                task_kind = classify_prompt_kind(body.get("messages", []))
                with parent._lock:
                    parent._seq += 1
                    seq = parent._seq
                resp_headers = [(k, v) for k, v in resp.getheaders() if k.lower() not in {"transfer-encoding", "connection", "content-length"}]
                ctype = (resp.getheader("Content-Type") or "").lower()
                is_sse = "text/event-stream" in ctype or bool(body.get("stream"))
                captured: list[bytes] = []
                aborted = False
                try:
                    if is_sse:
                        self.send_response(resp.status)
                        for k, v in resp_headers:
                            self.send_header(k, v)
                        self.send_header("Connection", "close")
                        self.end_headers()
                        while True:
                            chunk = resp.read(1024)
                            if not chunk:
                                break
                            captured.append(chunk)
                            self.wfile.write(chunk)
                            self.wfile.flush()
                    else:
                        full_raw = resp.read()
                        captured.append(full_raw)
                        self.send_response(resp.status)
                        for k, v in resp_headers:
                            self.send_header(k, v)
                        self.send_header("Content-Length", str(len(full_raw)))
                        self.send_header("Connection", "close")
                        self.end_headers()
                        self.wfile.write(full_raw)
                        self.wfile.flush()
                except (BrokenPipeError, ConnectionResetError):
                    aborted = True
                finally:
                    self.close_connection = True
                    conn.close()
                    raw_resp = b"".join(captured).decode("utf-8", errors="replace")
                    preview = f"[client_aborted] {raw_resp[:260]}" if aborted else raw_resp[:300]
                    parent._record(seq, "POST", self.path, body, task_kind, {"id": "live_proxy"}, preview)

        self._server = ThreadingHTTPServer(("127.0.0.1", 0), _Handler)
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()
        return self.url

    def _record(
        self,
        seq: int,
        method: str,
        path: str,
        body: dict[str, Any],
        task_kind: str,
        matched: dict[str, Any] | None,
        preview: str,
    ) -> None:
        rec = RecordedRequest(
            seq=seq,
            ts_ms=int(time.time() * 1000),
            method=method,
            path=path,
            body=body,
            task_kind=task_kind,
            rule_id=matched.get("id") if matched else None,
            response_preview=preview,
        )
        with self._lock:
            self._records.append(rec)

    def stop(self) -> None:
        if self._server is not None:
            self._server.shutdown()
            self._server.server_close()
            self._server = None
        if self._thread is not None:
            self._thread.join(timeout=2.0)
            self._thread = None
