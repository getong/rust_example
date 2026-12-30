import copy
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1] / "script"))
import k8s_shards


class KubernetesShardsTest(unittest.TestCase):
    def test_byte_split_defaults_and_explicit_zero(self):
        with mock.patch.dict(os.environ, {}, clear=True):
            self.assertEqual(k8s_shards.shard_settings()["split_bytes"], 536870912)
            self.assertEqual(k8s_shards.shard_settings()["split_keys"], 0)
        with mock.patch.dict(os.environ, {"SHARD_SPLIT_BYTES": "0", "SHARD_SPLIT_KEYS": "12"}):
            self.assertEqual(k8s_shards.shard_settings()["split_bytes"], 0)
            self.assertEqual(k8s_shards.shard_settings()["split_keys"], 12)
        with mock.patch.dict(os.environ, {"SHARD_SPLIT_BYTES": "-1"}):
            with self.assertRaises(ValueError):
                k8s_shards.shard_settings()

    def setUp(self):
        self.peers = {f"olpc-data-{ordinal}": f"peer-{ordinal}" for ordinal in range(9)}
        self.layout = k8s_shards.desired_layout(self.peers, "example")
        self.current = {
            "version": 1,
            "groups": {
                name: {"collection": name, "start": None, "end": None, "replicas": replicas}
                for name, replicas in self.layout["groups"].items()
            },
            "placement_nodes": [
                (peer, node) for name in k8s_shards.COLLECTIONS
                for peer, node in self.layout["groups"][name].items()
            ],
            "migrations": [], "pending_cleanup": [],
        }
        self.boundaries = {name: ["m"] for name in k8s_shards.COLLECTIONS}

    def test_collections_have_disjoint_three_voter_pools(self):
        pools = [set(self.layout["groups"][name]) for name in k8s_shards.COLLECTIONS]
        self.assertEqual([len(pool) for pool in pools], [3, 3, 3])
        self.assertEqual(len(set.union(*pools)), 9)
        self.assertEqual(self.layout["groups"]["tasks"], self.layout["groups"]["users"])

    def test_new_nodes_must_be_registered_before_moving(self):
        self.current["placement_nodes"] = self.current["placement_nodes"][:3]
        self.current["groups"]["orders"]["replicas"] = self.layout["groups"]["users"]
        self.assertIsNone(k8s_shards.next_operation(self.current, self.layout, self.boundaries))

    def test_old_replicas_move_without_changing_the_bootstrap_layout(self):
        self.current["groups"]["orders"]["replicas"] = self.layout["groups"]["users"]
        boundaries = {name: [] for name in k8s_shards.COLLECTIONS}
        before = copy.deepcopy(self.current)
        path, body = k8s_shards.next_operation(self.current, self.layout, boundaries)
        self.assertEqual(path, "/shards/move")
        self.assertEqual(body["group_id"], "orders")
        self.assertEqual(set(body["target_nodes"]), set(self.layout["groups"]["orders"]))
        self.assertEqual(self.current, before)

    def test_split_respects_the_collection_pool_and_is_idempotent(self):
        for collection in k8s_shards.COLLECTIONS:
            path, body = k8s_shards.next_operation(self.current, self.layout, self.boundaries)
            self.assertEqual(path, "/shards/split")
            self.assertEqual(body["group_id"], collection)
            self.assertEqual(set(body["target_replicas"]), set(self.layout["groups"][collection]))
            self.current["groups"][collection]["end"] = "m"
            self.current["groups"][f"{collection}-s1"] = {
                "collection": collection, "start": "m", "end": None,
                "replicas": self.layout["groups"][collection],
            }
        self.assertEqual(k8s_shards.next_operation(self.current, self.layout, self.boundaries), ())

    def test_pending_cleanup_prevents_another_migration(self):
        self.current["pending_cleanup"] = [{"id": "previous-split"}]
        self.assertIsNone(k8s_shards.next_operation(self.current, self.layout, self.boundaries))

    def test_automatic_shards_keep_their_scheduler_selected_replicas(self):
        self.current["groups"]["users"]["end"] = "t"
        self.current["groups"]["users-s1"] = {
            "collection": "users", "start": "t", "end": None,
            "replicas": self.layout["groups"]["orders"],
        }
        boundaries = {name: [] for name in k8s_shards.COLLECTIONS}
        self.assertEqual(k8s_shards.next_operation(self.current, self.layout, boundaries), ())

    def test_unsorted_or_excessive_boundaries_are_rejected(self):
        boundaries = {"users": ["z", "m"], "orders": ["m"], "products": ["m"]}
        with mock.patch.dict(os.environ, {"SHARD_BOUNDARIES": json.dumps(boundaries)}):
            with self.assertRaises(ValueError):
                k8s_shards.shard_boundaries()
        with mock.patch.dict(os.environ, {"SHARD_MAX_GROUPS_PER_COLLECTION": "1"}):
            with self.assertRaises(ValueError):
                k8s_shards.shard_boundaries()

    def test_unlimited_and_large_collection_limits_accept_more_than_64_shards(self):
        boundaries = {name: [f"key-{index:03}" for index in range(128)] for name in k8s_shards.COLLECTIONS}
        with mock.patch.dict(os.environ, {"SHARD_BOUNDARIES": json.dumps(boundaries)}, clear=True):
            self.assertEqual(k8s_shards.shard_settings()["max_groups_per_collection"], 0)
            self.assertEqual(k8s_shards.shard_boundaries(), boundaries)
        for limit in ("0", "1024"):
            with mock.patch.dict(os.environ, {
                "SHARD_BOUNDARIES": json.dumps(boundaries), "SHARD_MAX_GROUPS_PER_COLLECTION": limit,
            }, clear=True):
                self.assertEqual(k8s_shards.shard_boundaries(), boundaries)
        for limit in ("64", "-1"):
            with mock.patch.dict(os.environ, {
                "SHARD_BOUNDARIES": json.dumps(boundaries), "SHARD_MAX_GROUPS_PER_COLLECTION": limit,
            }, clear=True):
                with self.assertRaises(ValueError):
                    k8s_shards.shard_boundaries()

    def test_prepare_preserves_layout_without_updating_old_metadata(self):
        original = {"groups": {name: self.layout["groups"]["users"] for name in self.layout["groups"]}}
        settings = k8s_shards.shard_settings()
        record = {
            "version": 2, "layout": original, "topology": self.current,
            "settings": {**settings, "auto_balance": not settings["auto_balance"]}, "config": {},
        }
        with tempfile.TemporaryDirectory() as directory:
            pathlib.Path(directory, "peers.txt").write_text("".join(f"{name} {peer}\n" for name, peer in self.peers.items()))
            options = type("Options", (), {"namespace": "example", "cluster": "shop", "state_dir": directory})()
            with mock.patch.object(k8s_shards.subprocess, "check_output", return_value="statefulset/olpc-meta"), mock.patch.object(
                k8s_shards, "metadata_request", return_value=record
            ) as metadata:
                k8s_shards.prepare(options)
            self.assertEqual(json.loads(pathlib.Path(directory, "layout.json").read_text()), original)
            self.assertEqual(json.loads(pathlib.Path(directory, "desired-layout.json").read_text()), self.layout)
            metadata.assert_called_once_with("example", "shop")

    def test_configure_retries_conflicts_and_preserves_current_record(self):
        settings = k8s_shards.shard_settings()
        record = {
            "version": 2, "layout": self.layout, "topology": self.current,
            "settings": {**settings, "max_groups_per_collection": 64},
            "config": {"schema": {"users": {"primary_key": "id"}}},
        }
        newer = {**record, "version": 3, "topology": {**self.current, "version": 2}}
        conflict = subprocess.CalledProcessError(409, ["POST"])
        options = type("Options", (), {"namespace": "example", "cluster": "shop", "timeout": 10})()
        with mock.patch.object(k8s_shards, "metadata_request", side_effect=[record, conflict, newer, {}]) as metadata, mock.patch.object(k8s_shards.time, "sleep"):
            k8s_shards.configure(options)
        body = metadata.call_args_list[-1].args[2]
        self.assertEqual(body["expected_version"], 3)
        self.assertEqual(body["layout"], newer["layout"])
        self.assertEqual(body["topology"], newer["topology"])
        self.assertEqual(body["config"], newer["config"])
        self.assertEqual(body["settings"], settings)

    def test_configure_waits_for_metadata_restart_and_accepts_new_cluster(self):
        options = type("Options", (), {"namespace": "example", "cluster": "shop", "timeout": 10})()
        unavailable = subprocess.CalledProcessError(503, ["GET"], stderr="leader unavailable")
        with mock.patch.object(k8s_shards, "metadata_request", side_effect=[unavailable, None]) as metadata, mock.patch.object(k8s_shards.time, "sleep"):
            k8s_shards.configure(options)
        self.assertEqual(metadata.call_count, 2)

    def test_configure_does_not_retry_invalid_settings(self):
        options = type("Options", (), {"namespace": "example", "cluster": "shop", "timeout": 10})()
        invalid = subprocess.CalledProcessError(400, ["GET"], stderr="invalid settings")
        with mock.patch.object(k8s_shards, "metadata_request", side_effect=invalid) as metadata:
            with self.assertRaises(subprocess.CalledProcessError):
                k8s_shards.configure(options)
        metadata.assert_called_once()


if __name__ == "__main__":
    unittest.main()
