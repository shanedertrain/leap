#!/usr/bin/env python3
"""Pure-stdlib semantic prototype for R05: snapshots, patches, undo/redo,
atomic crash-safe save/reopen. Arrow-native performance is NOT covered here.
"""
from __future__ import annotations

import hashlib
import json
import os
import tempfile
from pathlib import Path


class RowIdExhaustedError(RuntimeError):
    pass

class StaleBaseError(RuntimeError):
    pass


def _checksum(payload) -> str:
    blob = json.dumps(payload, sort_keys=True, separators=(",", ":"), default=str).encode()
    return hashlib.sha256(blob).hexdigest()


class Dataset:
    def __init__(self, dataset_id, columns, seed_row=0, metadata=None):
        self.dataset_id = dataset_id
        self.columns = list(columns)
        self._next_row_id = seed_row
        self._deleted = set()
        self._rows = {}  # row_id -> dict[col, value]
        self.metadata = dict(metadata or {})
        self._schema_hash = _checksum(self.columns)

    def allocate_row_id(self):
        if self._next_row_id >= 2**64 - 1:
            raise RowIdExhaustedError("uint64 row id exhausted")
        rid = self._next_row_id
        self._next_row_id += 1
        return rid

    def insert_row(self, values):
        rid = self.allocate_row_id()
        row = {c: values.get(c) for c in self.columns}
        self._rows[rid] = row
        self._deleted.discard(rid)
        return rid

    def delete_row(self, rid):
        if rid not in self._rows or rid in self._deleted:
            raise KeyError(f"row {rid} not present")
        self._deleted.add(rid)

    def set_cell(self, rid, col, value):
        if rid not in self._rows or rid in self._deleted:
            raise KeyError(f"row {rid} not present")
        if col not in self.columns:
            raise KeyError(f"column {col} not present")
        self._rows[rid][col] = value

    def delete_cell(self, rid, col):
        if rid not in self._rows or rid in self._deleted:
            raise KeyError(f"row {rid} not present")
        if col not in self.columns:
            raise KeyError(f"column {col} not present")
        self._rows[rid][col] = None

    def snapshot(self, version_id, parent=None):
        rows = {str(rid): dict(row) for rid, row in self._rows.items() if rid not in self._deleted}
        snap = {
            "dataset_id": self.dataset_id,
            "version_id": version_id,
            "parent_versions": list(parent or []),
            "row_count": len(rows),
            "column_schema_hash": self._schema_hash,
            "rows": rows,
            "deleted_ids": sorted(self._deleted),
            "next_row_id": self._next_row_id,
            "metadata": dict(self.metadata),
            "checksum": None,
        }
        snap["checksum"] = _checksum({k: v for k, v in snap.items() if k != "checksum"})
        return snap

    def verify_checksum(self, snap):
        c = snap.get("checksum")
        if not c:
            return False
        body = {k: v for k, v in snap.items() if k != "checksum"}
        return _checksum(body) == c


class SnapshotStore:
    """Immutable snapshots + reversible patches + undo/redo."""

    def __init__(self, dataset, version_counter=0):
        self.dataset = dataset
        self.snapshots = {}
        self.patches = []  # (patch_id, base_version, ops, redo_state)
        self._history = []  # snapshot version ids
        self._redo_branch = []
        self.version = version_counter
        self._commit_version = 0

    def _next_version(self):
        self.version += 1
        return f"v{self.version}"

    def current_snapshot(self):
        # latest committed snapshot; if none, materialize one from dataset
        if not self._history:
            vid = self._next_version()
            self.snapshots[vid] = self.dataset.snapshot(vid)
            self._history = [vid]
            return self.snapshots[vid]
        return self.snapshots[self._history[-1]]

    def commit(self, ops, expected_base=None):
        snap = self.current_snapshot()
        if expected_base is not None and expected_base != snap["version_id"]:
            raise StaleBaseError(f"base {expected_base} != current {snap['version_id']}")
        # validate
        for op in ops:
            kind = op["op"]
            if kind in ("cell_set", "cell_delete"):
                rid, col = op["row_id"], op["column"]
                rid_known = rid in self.dataset._rows and rid not in self.dataset._deleted
                if not rid_known or col not in self.dataset.columns:
                    raise ValueError(f"invalid {kind}")
            elif kind == "row_insert":
                pass  # id allocated at apply time
            elif kind == "row_delete":
                rid = op["row_id"]
                if rid not in self.dataset._rows or rid in self.dataset._deleted:
                    raise ValueError("invalid row_delete")
            elif kind == "metadata_edit":
                if not isinstance(op.get("key"), str) or not op["key"]:
                    raise ValueError("invalid metadata_edit")
            else:
                raise ValueError(f"unknown op {kind}")
        base = snap["version_id"]
        new_deleted = set(snap["deleted_ids"])
        new_rows = {int(rid): dict(r) for rid, r in snap["rows"].items()}
        new_metadata = dict(snap.get("metadata", {}))
        next_id = snap["next_row_id"]
        for op in ops:
            kind = op["op"]
            if kind == "cell_set":
                new_rows[op["row_id"]][op["column"]] = op["value"]
            elif kind == "cell_delete":
                new_rows[op["row_id"]][op["column"]] = None
            elif kind == "row_insert":
                if next_id >= 2**64 - 1:
                    raise RowIdExhaustedError()
                rid = next_id
                next_id += 1
                new_rows[rid] = {c: op.get("values", {}).get(c) for c in self.dataset.columns}
                op["allocated_row_id"] = rid
            elif kind == "row_delete":
                new_deleted.add(op["row_id"])
            elif kind == "metadata_edit":
                new_metadata[op["key"]] = op["value"]
        # rebuild dataset state from new rows
        self.dataset._rows = {rid: dict(r) for rid, r in new_rows.items()}
        self.dataset._deleted = set(new_deleted)
        self.dataset._next_row_id = next_id
        self.dataset.metadata = dict(new_metadata)
        vid = self._next_version()
        new_snap = self.dataset.snapshot(vid, parent=[base])
        self.snapshots[vid] = new_snap
        self._history.append(vid)
        self._redo_branch = []  # new edit invalidates redo
        self.patches.append({"patch_id": f"p{len(self.patches)+1}", "base_version": base, "ops": ops, "new_version": vid})
        return new_snap

    def undo(self):
        if len(self._history) <= 1:
            return None
        vid = self._history.pop()
        self._redo_branch.append(vid)
        snap = self._history[-1]
        # restore dataset to base snapshot
        base = self.snapshots[snap]
        self._restore_from(base)
        return base

    def redo(self):
        if not self._redo_branch:
            return None
        vid = self._redo_branch.pop()
        snap = self.snapshots[vid]
        self._restore_from(snap)
        self._history.append(vid)
        return snap

    def _restore_from(self, snap):
        self.dataset._rows = {int(rid): dict(r) for rid, r in snap["rows"].items()}
        self.dataset._deleted = set(snap["deleted_ids"])
        self.dataset._next_row_id = snap["next_row_id"]
        self.dataset.metadata = dict(snap.get("metadata", {}))


def save_project(store, project_dir):
    """Atomic save: write temp objects, fsync, rename, then commit manifest."""
    project_dir = Path(project_dir)
    tmp_dir = project_dir / "tmp"
    tmp_dir.mkdir(parents=True, exist_ok=True)
    obj_dir = project_dir / "objects"
    obj_dir.mkdir(parents=True, exist_ok=True)
    snap = store.current_snapshot()
    obj_name = f"snapshot-{snap['version_id']}-{snap['checksum'][:16]}.json"
    obj_path = obj_dir / obj_name
    staged = tmp_dir / obj_name
    with open(staged, "w", encoding="utf-8") as f:
        json.dump(snap, f, indent=2, sort_keys=True)
        f.flush()
        os.fsync(f.fileno())
    os.replace(staged, obj_path)
    manifest = {
        "format": "r05-project",
        "format_version": 1,
        "dataset_id": snap["dataset_id"],
        "snapshot_version": snap["version_id"],
        "object": obj_name,
        "checksum": snap["checksum"],
    }
    manifest_staged = tmp_dir / "manifest.json"
    with open(manifest_staged, "w", encoding="utf-8") as f:
        json.dump(manifest, f, indent=2, sort_keys=True)
        f.flush()
        os.fsync(f.fileno())
    os.replace(manifest_staged, project_dir / "project.json")
    return project_dir / "project.json"


def load_project(project_dir):
    """Reopen: validate manifest and referenced object."""
    project_dir = Path(project_dir)
    manifest = json.loads((project_dir / "project.json").read_text())
    obj_path = project_dir / "objects" / manifest["object"]
    snap = json.loads(obj_path.read_text())
    if not snap.get("checksum") or not Dataset("", []).verify_checksum(snap):
        raise ValueError("snapshot checksum mismatch")
    if snap["version_id"] != manifest["snapshot_version"]:
        raise ValueError("manifest/snapshot version mismatch")
    ds = Dataset(snap["dataset_id"], [])
    ds._rows = {int(rid): r for rid, r in snap["rows"].items()}
    ds._deleted = set(snap["deleted_ids"])
    ds._next_row_id = snap["next_row_id"]
    ds.metadata = dict(snap.get("metadata", {}))
    # clean orphan staged files
    tmp_dir = project_dir / "tmp"
    if tmp_dir.exists():
        for f in tmp_dir.iterdir():
            f.unlink()
    store = SnapshotStore(ds, version_counter=int(snap["version_id"].lstrip("v")))
    store.snapshots[snap["version_id"]] = snap
    store._history = [snap["version_id"]]
    return store
