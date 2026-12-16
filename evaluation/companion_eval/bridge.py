"""Subprocess manager for the headless Rust `companion-eval-bridge` binary."""

from __future__ import annotations

import json
import os
import subprocess
import threading
import time
from pathlib import Path
from typing import Any


class BridgeError(RuntimeError):
    """Raised when the Rust bridge returns an error or terminates unexpectedly."""


class CompanionBridge:
    """Manages an isolated `companion-eval-bridge` process communicating via NDJSON stdio."""

    def __init__(self, binary_path: Path, build_cmd: list[str] | None = None, repo_root: Path | None = None) -> None:
        self.binary_path = Path(binary_path)
        self.build_cmd = build_cmd or ["cargo", "build", "-p", "companion-eval-bridge"]
        self.repo_root = repo_root or self.binary_path.resolve().parents[2]
        self._proc: subprocess.Popen[str] | None = None
        self._lock = threading.Lock()
        self._next_id = 1
        self._stderr_lines: list[str] = []
        self._stderr_thread: threading.Thread | None = None
        self.started = False

    def ensure_binary(self) -> None:
        if self.binary_path.exists():
            return
        env = os.environ.copy()
        env.setdefault("CARGO_BUILD_JOBS", "2")
        res = subprocess.run(
            self.build_cmd,
            cwd=str(self.repo_root),
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        if res.returncode != 0 or not self.binary_path.exists():
            raise BridgeError(f"failed to build companion-eval-bridge: {res.stderr[-2000:]}")

    def launch(self) -> None:
        self.ensure_binary()
        if self._proc is not None and self._proc.poll() is None:
            return
        env = os.environ.copy()
        env.setdefault("RUST_LOG", "warn")
        self._proc = subprocess.Popen(
            [str(self.binary_path)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
            cwd=str(self.repo_root),
            env=env,
        )
        self._stderr_lines = []
        self._stderr_thread = threading.Thread(target=self._pump_stderr, daemon=True)
        self._stderr_thread.start()
        self.started = False

    def _pump_stderr(self) -> None:
        assert self._proc is not None and self._proc.stderr is not None
        for line in self._proc.stderr:
            self._stderr_lines.append(line.rstrip("\n"))
            if len(self._stderr_lines) > 2000:
                self._stderr_lines = self._stderr_lines[-1000:]

    def call(self, op: str, params: dict[str, Any] | None = None, timeout: float = 35.0) -> Any:
        with self._lock:
            if self._proc is None or self._proc.poll() is not None:
                raise BridgeError(f"bridge process not running before op='{op}'; stderr={self.stderr_tail()}")
            req_id = self._next_id
            self._next_id += 1
            payload = json.dumps({"id": req_id, "op": op, "params": params or {}}) + "\n"
            assert self._proc.stdin is not None and self._proc.stdout is not None
            try:
                self._proc.stdin.write(payload)
                self._proc.stdin.flush()
            except OSError as exc:
                raise BridgeError(f"failed writing op='{op}': {exc}") from exc

            result_box: dict[str, Any] = {}
            err_box: list[BaseException] = []

            def _read_line() -> None:
                try:
                    assert self._proc is not None and self._proc.stdout is not None
                    raw = self._proc.stdout.readline()
                    if not raw:
                        err_box.append(BridgeError(f"bridge EOF during op='{op}'; stderr={self.stderr_tail()}"))
                        return
                    result_box["resp"] = json.loads(raw)
                except BaseException as exc:  # noqa: BLE001
                    err_box.append(exc)

            reader = threading.Thread(target=_read_line, daemon=True)
            reader.start()
            reader.join(timeout=timeout)
            if reader.is_alive():
                self.kill()
                raise BridgeError(f"bridge timed out after {timeout}s waiting for op='{op}'")
            if err_box:
                raise err_box[0]
            resp = result_box["resp"]
            if not resp.get("ok"):
                raise BridgeError(f"bridge op='{op}' failed: {resp.get('error')}")
            if op == "start":
                self.started = True
            elif op == "shutdown":
                self.started = False
            return resp.get("data")

    def start_runtime(
        self,
        data_dir: Path,
        dreadnought_url: str,
        model_id: str | None = None,
        max_context_tokens: int | None = None,
        extra: dict[str, Any] | None = None,
    ) -> Any:
        self.launch()
        params: dict[str, Any] = {
            "data_dir": str(data_dir),
            "dreadnought_url": dreadnought_url,
        }
        if model_id is not None:
            params["model_id"] = model_id
        if max_context_tokens is not None:
            params["max_context_tokens"] = max_context_tokens
        if extra:
            params.update(extra)
        return self.call("start", params, timeout=30.0)

    def shutdown(self) -> None:
        if self._proc is None:
            return
        try:
            if self._proc.poll() is None and self.started:
                self.call("shutdown", timeout=10.0)
        except Exception:  # noqa: BLE001
            pass
        finally:
            self.kill()

    def kill(self) -> None:
        if self._proc is not None:
            try:
                if self._proc.poll() is None:
                    self._proc.terminate()
                    try:
                        self._proc.wait(timeout=3.0)
                    except subprocess.TimeoutExpired:
                        self._proc.kill()
                        self._proc.wait(timeout=2.0)
            finally:
                self._proc = None
                self.started = False

    def restart(
        self,
        data_dir: Path,
        dreadnought_url: str,
        model_id: str | None = None,
        max_context_tokens: int | None = None,
        extra: dict[str, Any] | None = None,
    ) -> Any:
        self.shutdown()
        time.sleep(0.05)
        return self.start_runtime(
            data_dir=data_dir,
            dreadnought_url=dreadnought_url,
            model_id=model_id,
            max_context_tokens=max_context_tokens,
            extra=extra,
        )

    def stderr_tail(self, max_lines: int = 25) -> str:
        return "\n".join(self._stderr_lines[-max_lines:])
