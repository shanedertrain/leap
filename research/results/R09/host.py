#!/usr/bin/env python3
"""Offline R09 prototype host: spawns plugin subprocess, NDJSON handshake,
timeout/cancel, oversized-message rejection. Stdlib only."""
import json
import os
import signal
import subprocess
import sys
import threading

WORKER = os.path.join(os.path.dirname(os.path.abspath(__file__)), "plugin_worker.py")
MAX_LINE_BYTES = 1024 * 1024


class PluginError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


class PluginHost:
    def __init__(self, worker=WORKER, env_allowlist=None):
        env = {k: v for k, v in os.environ.items() if env_allowlist is None or k in env_allowlist}
        # offline sandbox: drop network-ish vars that are not strictly needed
        env.pop("HTTP_PROXY", None)
        env.pop("HTTPS_PROXY", None)
        self.proc = subprocess.Popen(
            [sys.executable, worker],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            env=env, start_new_session=True,
        )
        self._id = 0
        self._lock = threading.Lock()

    def _next_id(self):
        with self._lock:
            self._id += 1
            return self._id

    def _read_line(self, deadline_s):
        import time
        # reader thread for deadline enforcement
        box = {}
        def reader():
            line = self.proc.stdout.readline()
            box["line"] = line
        t = threading.Thread(target=reader, daemon=True)
        t.start()
        t.join(deadline_s)
        if "line" not in box:
            raise PluginError("timeout", "plugin did not respond in time")
        line = box["line"]
        if line == b"":
            raise PluginError("crashed", "plugin closed stdout (crash or exit)")
        if len(line) > MAX_LINE_BYTES:
            raise PluginError("oversized_message", f"line exceeds {MAX_LINE_BYTES} bytes")
        try:
            return json.loads(line)
        except Exception:
            raise PluginError("invalid_message", "line is not valid JSON")

    def request(self, method, params=None, timeout_ms=30000):
        req_id = self._next_id()
        req = {"jsonrpc": "2.0", "id": req_id, "method": method, "params": params or {}}
        try:
            self.proc.stdin.write((json.dumps(req) + "\n").encode())
            self.proc.stdin.flush()
        except Exception:
            raise PluginError("crashed", "plugin stdin closed")
        resp = self._read_line(timeout_ms / 1000.0)
        if resp.get("id") != req_id:
            raise PluginError("invalid_message", "response id mismatch")
        if "error" in resp:
            err = resp["error"] or {}
            raise PluginError(err.get("code", "internal"), err.get("message", "unknown error"))
        return resp.get("result")

    def handshake(self, timeout_ms=10000):
        result = self.request("handshake", {
            "protocol_version": "1.0.0",
            "client_name": "r09-prototype-host",
            "client_version": "0.1.0",
            "capabilities": ["read_dataset"],
        }, timeout_ms=timeout_ms)
        if not isinstance(result, dict) or "protocol_version" not in result:
            raise PluginError("protocol_mismatch", "malformed handshake_ack")
        return result

    def cancel(self):
        try:
            self.terminate()
        except Exception:
            pass
        raise PluginError("cancelled", "cancelled by host")

    def terminate(self):
        try:
            os.killpg(self.proc.pid, signal.SIGTERM)
        except Exception:
            pass
        try:
            self.proc.wait(timeout=1.0)
        except Exception:
            try:
                os.killpg(self.proc.pid, signal.SIGKILL)
            except Exception:
                pass
            self.proc.wait(timeout=2.0)
        for f in (self.proc.stdin, self.proc.stdout):
            try:
                if f: f.close()
            except Exception:
                pass

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.terminate()
        return False
