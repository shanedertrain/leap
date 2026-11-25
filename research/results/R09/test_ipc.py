#!/usr/bin/env python3
"""Offline R09 subprocess IPC/cancel/crash-isolation prototype tests."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from host import PluginHost, PluginError  # noqa: E402


class HandshakeTest(unittest.TestCase):
    def test_handshake_success(self):
        with PluginHost() as h:
            ack = h.handshake()
            self.assertEqual(ack["manifest_id"], "r09-prototype-worker")
            self.assertIn("no_network", ack["capabilities"])

    def test_handshake_protocol_mismatch(self):
        with PluginHost() as h:
            with self.assertRaises(PluginError) as ctx:
                h.request("handshake", {"protocol_version": "99.0.0", "client_name": "x"})
            self.assertEqual(ctx.exception.code, "protocol_mismatch")


class CallTest(unittest.TestCase):
    def test_ping_roundtrip(self):
        with PluginHost() as h:
            self.assertTrue(h.request("ping")["pong"])

    def test_describe_registry(self):
        with PluginHost() as h:
            reg = h.request("describe")["registry"]
            self.assertEqual(reg[0]["id"], "r09.echo")

    def test_run_echo(self):
        with PluginHost() as h:
            res = h.request("run", {"input": {"v": 1}})
            self.assertEqual(res["echo"], {"v": 1})


class TimeoutCancelCrashTest(unittest.TestCase):
    def test_timeout_kills_hung_worker(self):
        with PluginHost() as h:
            h.handshake()
            with self.assertRaises(PluginError) as ctx:
                h.request("run", {"behavior": "sleep", "seconds": 30}, timeout_ms=300)
            self.assertEqual(ctx.exception.code, "timeout")

    def test_explicit_cancel_terminates_process_tree(self):
        host = PluginHost()
        host.handshake()
        try:
            with self.assertRaises(PluginError) as ctx:
                host.request("run", {"behavior": "sleep", "seconds": 30}, timeout_ms=300)
        finally:
            host.terminate()
        self.assertEqual(ctx.exception.code, "timeout")
        try:
            os.kill(host.proc.pid, 0)
            alive = True
        except Exception:
            alive = False
        self.assertFalse(alive, "worker process should be dead")

    def test_crash_isolation(self):
        with PluginHost() as h:
            h.handshake()
            with self.assertRaises(PluginError) as ctx:
                h.request("run", {"behavior": "crash"}, timeout_ms=3000)
            self.assertEqual(ctx.exception.code, "crashed")

    def test_oversized_message_rejected(self):
        with PluginHost() as h:
            h.handshake()
            with self.assertRaises(PluginError) as ctx:
                h.request("run", {"behavior": "big"}, timeout_ms=5000)
            self.assertEqual(ctx.exception.code, "oversized_message")


if __name__ == "__main__":
    unittest.main()
