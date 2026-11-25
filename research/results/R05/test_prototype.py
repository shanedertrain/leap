#!/usr/bin/env python3
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import prototype as proto


def make_store():
    ds = proto.Dataset("ds1", ["x", "g"])
    store = proto.SnapshotStore(ds)
    return ds, store


class SnapshotPatchTests(unittest.TestCase):
    def test_snapshot_immutable_after_edit(self):
        ds, store = make_store()
        r1 = ds.insert_row({"x": 1.0, "g": "A"})
        r2 = ds.insert_row({"x": 2.0, "g": "B"})
        snap_before = store.current_snapshot()
        snap_id = snap_before["version_id"]
        snap_hash = snap_before["checksum"]
        store.commit([{"op": "cell_set", "row_id": r1, "column": "x", "value": 9.0}])
        # old snapshot unchanged
        old = store.snapshots[snap_id]
        self.assertEqual(old["checksum"], snap_hash)
        self.assertEqual(old["rows"][str(r1)]["x"], 1.0)

    def test_sort_stable_row_ids(self):
        ds, store = make_store()
        ids = [ds.insert_row({"x": float(i), "g": "A"}) for i in range(5)]
        snap = store.current_snapshot()
        sorted_rows = sorted(snap["rows"].items(), key=lambda kv: kv[1]["x"], reverse=True)
        # sort must not change ids
        self.assertEqual([int(k) for k, _ in sorted_rows], [4, 3, 2, 1, 0])
        snap2 = store.current_snapshot()
        self.assertEqual(set(snap2["rows"].keys()), set(snap["rows"].keys()))

    def test_undo_redo_and_redo_invalidation(self):
        ds, store = make_store()
        r = ds.insert_row({"x": 1.0, "g": "A"})
        store.current_snapshot()
        store.commit([{"op": "cell_set", "row_id": r, "column": "x", "value": 2.0}])
        snap_v2 = store._history[-1]
        store.undo()
        self.assertEqual(store.dataset._rows[r]["x"], 1.0)
        store.redo()
        self.assertEqual(store.dataset._rows[r]["x"], 2.0)
        self.assertEqual(store._history[-1], snap_v2)
        # new edit after undo invalidates redo
        store.undo()
        store.commit([{"op": "cell_set", "row_id": r, "column": "x", "value": 5.0}])
        self.assertIsNone(store.redo())
        self.assertEqual(store.dataset._rows[r]["x"], 5.0)

    def test_stale_base_rejected(self):
        ds, store = make_store()
        r = ds.insert_row({"x": 1.0, "g": "A"})
        base = store.current_snapshot()["version_id"]
        store.commit([{"op": "cell_set", "row_id": r, "column": "x", "value": 2.0}])
        with self.assertRaises(proto.StaleBaseError):
            store.commit([{"op": "cell_set", "row_id": r, "column": "x", "value": 3.0}], expected_base=base)

    def test_cell_delete_marks_missing_and_undo_restores(self):
        ds, store = make_store()
        r = ds.insert_row({"x": 1.5, "g": "A"})
        store.current_snapshot()
        store.commit([{"op": "cell_delete", "row_id": r, "column": "x"}])
        self.assertIsNone(store.dataset._rows[r]["x"])
        store.undo()
        self.assertEqual(store.dataset._rows[r]["x"], 1.5)

    def test_metadata_edit_is_versioned_and_undo_restores(self):
        ds, store = make_store()
        base = store.current_snapshot()
        store.commit([{"op": "metadata_edit", "key": "label", "value": "wave 1"}])
        committed = store.current_snapshot()
        self.assertEqual(committed["metadata"]["label"], "wave 1")
        # the base snapshot stays immutable
        self.assertNotIn("label", store.snapshots[base["version_id"]]["metadata"])
        store.undo()
        self.assertEqual(store.dataset.metadata, {})

    def test_metadata_and_cell_delete_survive_save_reopen(self):
        ds, store = make_store()
        r = ds.insert_row({"x": 1.5, "g": "A"})
        store.current_snapshot()
        store.commit([
            {"op": "cell_delete", "row_id": r, "column": "x"},
            {"op": "metadata_edit", "key": "units", "value": "mg"},
        ])
        with tempfile.TemporaryDirectory() as td:
            proj = Path(td) / "proj"
            proto.save_project(store, proj)
            reopened = proto.load_project(proj)
            self.assertIsNone(reopened.dataset._rows[r]["x"])
            self.assertEqual(reopened.dataset.metadata["units"], "mg")

    def test_row_id_never_reused_after_delete(self):
        ds, store = make_store()
        r = ds.insert_row({"x": 1.0, "g": "A"})
        store.current_snapshot()
        store.commit([{"op": "row_delete", "row_id": r}])
        store.commit([{"op": "row_insert", "values": {"x": 9.0, "g": "Z"}}])
        live_ids = set(store.dataset._rows)
        self.assertNotIn(r, live_ids)
        self.assertEqual(len(live_ids), 1)
        ids_now = list(live_ids)
        self.assertNotIn(r, ids_now)


class CrashRecoveryTests(unittest.TestCase):
    def test_save_reopen_roundtrip(self):
        ds, store = make_store()
        r = ds.insert_row({"x": 42.0, "g": "A"})
        store.current_snapshot()
        store.commit([{"op": "cell_set", "row_id": r, "column": "x", "value": 43.0}])
        with tempfile.TemporaryDirectory() as td:
            proj = Path(td) / "proj"
            proto.save_project(store, proj)
            reopened = proto.load_project(proj)
            self.assertEqual(reopened.dataset._rows[r]["x"], 43.0)
            self.assertEqual(reopened.current_snapshot()["dataset_id"], "ds1")

    def test_orphan_tmp_files_cleaned(self):
        ds, store = make_store()
        r = ds.insert_row({"x": 1.0, "g": "A"})
        store.current_snapshot()
        with tempfile.TemporaryDirectory() as td:
            proj = Path(td) / "proj"
            proj.mkdir()
            (proj / "tmp").mkdir()
            (proj / "tmp" / "junk.json").write_text("{}")
            store.current_snapshot()
            proto.save_project(store, proj)
            proto.load_project(proj)
            self.assertEqual(list((proj / "tmp").iterdir()), [])

    def test_checksum_mismatch_detected(self):
        ds, store = make_store()
        r = ds.insert_row({"x": 1.0, "g": "A"})
        store.current_snapshot()
        with tempfile.TemporaryDirectory() as td:
            proj = Path(td) / "proj"
            proto.save_project(store, proj)
            manifest = json.loads((proj / "project.json").read_text())
            obj = proj / "objects" / manifest["object"]
            obj.write_text(obj.read_text().replace("1.0", "2.0", 1))
            with self.assertRaises(ValueError):
                proto.load_project(proj)


class RepositoryHygieneTests(unittest.TestCase):
    """Guard the defect the gate reported: compiled bytecode tracked in git.

    scripts/check.sh runs ``python3 -m py_compile`` on every .py file, which
    recreates ``__pycache__/*.pyc`` on disk on every check. Deleting bytecode
    from disk is therefore not durable; .gitignore only affects untracked
    paths and cannot untrack committed files. The durable invariant is that
    no bytecode path is tracked, which this test asserts.
    """

    def test_no_compiled_bytecode_is_tracked(self):
        root = Path(__file__).resolve().parent
        while not (root / ".git").exists():
            if root == root.parent:
                self.skipTest("not inside a git work tree")
            root = root.parent
        if shutil.which("git") is None:
            self.skipTest("git executable not available")
        out = subprocess.run(
            ["git", "-C", str(root), "ls-files", "--", "research/results/R05"],
            capture_output=True,
            text=True,
            check=True,
        )
        tracked = [
            line
            for line in out.stdout.splitlines()
            if "__pycache__" in line or line.endswith((".pyc", ".pyo"))
        ]
        self.assertEqual(tracked, [], f"compiled bytecode must never be tracked: {tracked}")


if __name__ == "__main__":
    unittest.main()
