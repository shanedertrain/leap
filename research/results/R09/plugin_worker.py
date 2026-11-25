#!/usr/bin/env python3
"""Offline R09 prototype plugin worker. NDJSON over stdio, stdlib only.

Methods: handshake_ack (auto-responds), ping, describe, run (with optional
sleep/crash/big behaviors for crash-isolation testing), cancel.
"""
import json
import os
import sys

PROTOCOL_VERSION = "1.0.0"
MANIFEST_ID = "r09-prototype-worker"


def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def error(req_id, code, message):
    send({"jsonrpc": "2.0", "id": req_id, "error": {"code": code, "message": message}})


def main():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except Exception:
            error(None, "invalid_message", "not valid JSON")
            continue
        req_id = req.get("id")
        method = req.get("method")
        params = req.get("params") or {}
        if method == "handshake":
            pv = params.get("protocol_version", "")
            try:
                major = int(str(pv).split(".")[0])
            except Exception:
                major = -1
            if major != 1:
                error(req_id, "protocol_mismatch", f"unsupported protocol {pv}")
                continue
            send({
                "jsonrpc": "2.0", "id": req_id, "result": {
                    "protocol_version": PROTOCOL_VERSION,
                    "server_name": "r09-prototype-worker",
                    "server_version": "0.1.0",
                    "capabilities": ["read_dataset", "no_network", "no_filesystem"],
                    "manifest_id": MANIFEST_ID,
                    "manifest_version": "0.1.0",
                }
            })
        elif method == "ping":
            send({"jsonrpc": "2.0", "id": req_id, "result": {"pong": True}})
        elif method == "describe":
            send({"jsonrpc": "2.0", "id": req_id, "result": {"registry": [{
                "id": "r09.echo", "label": "Echo", "version": "0.1.0",
                "input_schema": {"type": "object"}, "output_schema": {"type": "object"}
            }]}})
        elif method == "run":
            behavior = params.get("behavior", "ok")
            if behavior == "crash":
                os._exit(42)
            if behavior == "sleep":
                import time
                time.sleep(float(params.get("seconds", 30)))
            if behavior == "big":
                send({"jsonrpc": "2.0", "id": req_id, "result": {"data": "x" * (2 * 1024 * 1024)}})
                continue
            send({"jsonrpc": "2.0", "id": req_id, "result": {"echo": params.get("input", {})}})
        elif method == "cancel":
            send({"jsonrpc": "2.0", "id": req_id, "result": {"cancelled": True}})
        else:
            error(req_id, "invalid_message", f"unknown method {method}")


if __name__ == "__main__":
    main()
