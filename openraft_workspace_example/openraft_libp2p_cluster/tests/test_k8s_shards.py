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

    def test_prepare_preserves_existing_layout_and_retries_metadata_conflicts(self):
        original = {"groups": {name: self.layout["groups"]["users"] for name in self.layout["groups"]}}
        settings = k8s_shards.shard_settings()
        record = {
            "version": 2, "layout": original, "topology": self.current,
            "settings": {**settings, "auto_balance": not settings["auto_balance"]}, "config": {},
        }
        newer = {**record, "version": 3}
        conflict = subprocess.CalledProcessError(409, ["POST"])
        with tempfile.TemporaryDirectory() as directory:
            pathlib.Path(directory, "peers.txt").write_text("".join(f"{name} {peer}\n" for name, peer in self.peers.items()))
            options = type("Options", (), {"namespace": "example", "cluster": "shop", "state_dir": directory})()
            with mock.patch.object(k8s_shards.subprocess, "check_output", return_value="statefulset/olpc-meta"), mock.patch.object(
                k8s_shards, "metadata_request", side_effect=[record, conflict, newer, {**newer, "settings": settings}]
            ) as metadata:
                k8s_shards.prepare(options)
            self.assertEqual(json.loads(pathlib.Path(directory, "layout.json").read_text()), original)
            self.assertEqual(json.loads(pathlib.Path(directory, "desired-layout.json").read_text()), self.layout)
            self.assertEqual(metadata.call_args_list[-1].args[2]["expected_version"], 3)


if __name__ == "__main__":
    unittest.main()
