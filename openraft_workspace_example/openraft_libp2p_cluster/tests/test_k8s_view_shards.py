import importlib.util
from pathlib import Path
import sys
import unittest
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / "script"
sys.path.insert(0, str(SCRIPT))
SPEC = importlib.util.spec_from_file_location("k8s_view_shards", SCRIPT / "k8s-view-shards.py")
k8s_view_shards = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(k8s_view_shards)


class KubernetesViewerTest(unittest.TestCase):
    def launch(self, *extra, binary="/tmp/olpc-view"):
        argv = ["k8s-view-shards.py", "--namespace", "example", "--check", *extra]
        if binary:
            argv.extend(["--binary", binary])
        with mock.patch.object(sys, "argv", argv), mock.patch.object(k8s_view_shards, "api_url", return_value="http://localhost:8001"), mock.patch.object(k8s_view_shards.subprocess, "call", return_value=0) as run:
            with self.assertRaises(SystemExit) as result:
                k8s_view_shards.main()
        self.assertEqual(result.exception.code, 0)
        return run.call_args.args[0]

    def test_default_connects_to_business_and_metadata_nodes(self):
        command = self.launch()
        self.assertEqual(command.count("--node"), 9)
        self.assertEqual(command.count("--metadata-node"), 3)
        self.assertIn("--check", command)
        for ordinal in range(3):
            self.assertIn(f"http://localhost:8001/api/v1/namespaces/example/pods/olpc-meta-{ordinal}:3000/proxy", command)

    def test_metadata_only_does_not_require_business_nodes(self):
        command = self.launch("--metadata-only")
        self.assertNotIn("--node", command)
        self.assertEqual(command.count("--metadata-node"), 3)

    def test_cargo_launcher_uses_main_package_with_gui_feature(self):
        command = self.launch(binary=None)
        manifest = SCRIPT.parent / "Cargo.toml"
        self.assertEqual(command[:12], ["cargo", "run", "--manifest-path", str(manifest), "-p", "openraft_libp2p_cluster", "--features", "gui", "--bin", "olpc-view", "--", "--node"])
        self.assertEqual(command.count("--node"), 9)
        self.assertEqual(command.count("--metadata-node"), 3)


if __name__ == "__main__":
    unittest.main()
