import importlib.util
import json
from pathlib import Path
import sys
import unittest
from unittest import mock


SCRIPT = Path(__file__).resolve().parents[1] / "script"
sys.path.insert(0, str(SCRIPT))
SPEC = importlib.util.spec_from_file_location("k8s_check_clusters", SCRIPT / "k8s-check-clusters.py")
k8s_check_clusters = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(k8s_check_clusters)


class ClusterSamplesTest(unittest.TestCase):
    def topology(self):
        groups = {"tasks": {"collection": "tasks", "start": None, "end": None}}
        for collection in k8s_check_clusters.COLLECTIONS:
            for ordinal, (start, end) in enumerate(((None, "m"), ("m", "t"), ("t", None))):
                groups[f"{collection}-{ordinal}"] = {"collection": collection, "start": start, "end": end}
        return {"groups": groups}

    def test_samples_cover_every_business_range_and_are_repeatable(self):
        topology = self.topology()
        rows = k8s_check_clusters.sample_rows(topology, "demo", "ok", 3)
        self.assertEqual(rows, k8s_check_clusters.sample_rows(topology, "demo", "ok", 3))
        self.assertEqual(len(rows), 27)
        self.assertEqual(len({(collection, key) for collection, _, key, _ in rows}), 27)
        for collection, group_id, key, value in rows:
            self.assertNotEqual(collection, "tasks")
            group = topology["groups"][group_id]
            self.assertTrue(group["start"] is None or key >= group["start"])
            self.assertTrue(group["end"] is None or key < group["end"])
            record = json.loads(value)
            self.assertEqual(record["collection"], collection)
            self.assertEqual(record["key"], key)
            self.assertIsInstance(record["sample"], int)

    def test_invalid_key_range_is_rejected_before_writing(self):
        with self.assertRaisesRegex(ValueError, "exceeds shard"):
            k8s_check_clusters.sample_rows(self.topology(), "z", "ok", 3)

    def test_reset_pages_all_collections_and_checks_uncertain_delete(self):
        def respond(namespace, pod, path, body):
            if path == "/scan":
                if body["cursor"] is None:
                    return {"entries": [{"key": "first"}], "cursor": "next-page"}
                self.assertEqual(body["cursor"], "next-page")
                return {"entries": [{"key": "second"}], "cursor": None}
            if path == "/delete":
                return {"ok": body["key"] != "second"}
            self.assertEqual(path, "/read")
            return {"ok": True, "found": False}

        with mock.patch.object(k8s_check_clusters, "request", side_effect=respond) as request:
            k8s_check_clusters.reset_data("example")
        deletions = [call.args[3] for call in request.call_args_list if call.args[2] == "/delete"]
        self.assertEqual(len(deletions), 6)
        self.assertEqual({body["group_id"] for body in deletions}, set(k8s_check_clusters.COLLECTIONS))

    def test_reset_does_not_ignore_failed_deletes(self):
        responses = [{"entries": [{"key": "first"}], "cursor": None}, {"ok": False}, {"ok": True, "found": True}]
        with mock.patch.object(k8s_check_clusters, "request", side_effect=responses):
            with self.assertRaises(AssertionError):
                k8s_check_clusters.reset_data("example")


if __name__ == "__main__":
    unittest.main()
