import json
from pathlib import Path
import sys
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "script"))
import bulk_crud


class BulkCrudTest(unittest.TestCase):
    def test_range_keys_include_every_physical_shard(self):
        topology = {"groups": {
            "users": {"collection": "users", "start": None, "end": "m"},
            "users-s1": {"collection": "users", "start": "m", "end": None},
            "orders": {"collection": "orders", "start": "a", "end": "a\0z"},
        }}
        shards = bulk_crud.plan(topology, ["users", "orders"], 20, "unique")
        self.assertEqual(len(shards), 3)
        for shard in shards:
            for ordinal in range(20):
                key = f"{shard['prefix']}{ordinal:010d}"
                self.assertTrue(shard["start"] is None or key >= shard["start"])
                self.assertTrue(shard["end"] is None or key < shard["end"])
        with self.assertRaises(ValueError):
            bulk_crud.plan(topology, ["missing"], 20, "unique")
        with self.assertRaises(ValueError):
            bulk_crud.key_prefix("a", "a\0", "unique")

    def test_concurrent_http_crud_retries_and_retention(self):
        values = {}
        lock = threading.Lock()
        failures = [True]
        lost_delete = [True]

        class Handler(BaseHTTPRequestHandler):
            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                key = body["group_id"], body["key"]
                with lock:
                    if failures[0]:
                        failures[0] = False
                        self.send_error(503)
                        return
                    if self.path == "/read":
                        result = {"ok": True, "found": key in values, "value": values.get(key)}
                    elif self.path == "/delete":
                        existed = values.pop(key, None) is not None
                        if lost_delete[0]:
                            lost_delete[0] = False
                            self.send_error(503)
                            return
                        result = {"ok": existed, "error": None}
                    else:
                        if self.path == "/update" and key not in values:
                            raise AssertionError("update before create")
                        values[key] = body["value"]
                        result = {"ok": True}
                encoded = json.dumps(result).encode()
                self.send_response(200)
                self.send_header("Content-Length", str(len(encoded)))
                self.end_headers()
                self.wfile.write(encoded)

            def log_message(self, *args):
                pass

        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            node = f"http://127.0.0.1:{server.server_port}"
            client = bulk_crud.Client([node], retries=2)
            shards = [{"collection": "users", "group_id": f"users-{index}", "prefix": f"{index}:"} for index in range(2)]
            retained = bulk_crud.run_workload(client, shards, 20, 4, 5, 8)
            self.assertEqual(retained, 32)
            self.assertEqual(len(values), 32)
            self.assertTrue(all(json.loads(value)["revision"] == 2 for value in values.values()))
            self.assertEqual(client.counts["/write"], 40)
            self.assertEqual(client.counts["/update"], 40)
            self.assertEqual(client.counts["/delete"], 8)
            self.assertEqual(client.counts["retries"], 2)
        finally:
            server.shutdown()
            thread.join()
            server.server_close()


if __name__ == "__main__":
    unittest.main()
