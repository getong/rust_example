import importlib.util
import os
from pathlib import Path
import sys
import tempfile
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
        with mock.patch.object(sys, "argv", argv), mock.patch.dict(os.environ, {}, clear=True), mock.patch.object(k8s_view_shards, "secret_data", return_value=None), mock.patch.object(k8s_view_shards, "forwarded_port", side_effect=lambda namespace, pod: 3100 + int(pod.rsplit("-", 1)[1]) + (100 if "meta" in pod else 0)), mock.patch.object(k8s_view_shards.subprocess, "call", return_value=0) as run:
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
            self.assertIn(f"http://127.0.0.1:{3200 + ordinal}", command)

    def test_metadata_only_does_not_require_business_nodes(self):
        command = self.launch("--metadata-only")
        self.assertNotIn("--node", command)
        self.assertEqual(command.count("--metadata-node"), 3)

    def test_secret_is_passed_through_private_files(self):
        data = {"client.token": b"a" * 48, "ca.crt": b"test CA"}
        with tempfile.TemporaryDirectory() as directory, mock.patch.dict(os.environ, {}, clear=True), mock.patch.object(k8s_view_shards, "secret_data", return_value=data):
            scheme, environment = k8s_view_shards.viewer_environment("example", directory)
            self.assertEqual(scheme, "https")
            for variable, name in (("OLPC_HTTP_TOKEN_FILE", "client.token"), ("OLPC_HTTP_CA_FILE", "ca.crt")):
                target = Path(environment[variable])
                self.assertEqual(target.read_bytes(), data[name])
                self.assertEqual(target.stat().st_mode & 0o777, 0o600)

    def test_existing_credential_files_are_reused(self):
        with mock.patch.dict(os.environ, {"OLPC_HTTP_TOKEN_FILE": "/token", "OLPC_HTTP_CA_FILE": "/ca"}, clear=True), mock.patch.object(k8s_view_shards, "secret_data") as lookup:
            scheme, environment = k8s_view_shards.viewer_environment("example", "/unused")
            self.assertEqual(scheme, "https")
            self.assertEqual(environment["OLPC_HTTP_TOKEN_FILE"], "/token")
            lookup.assert_not_called()

    def test_cargo_launcher_uses_main_package_with_gui_feature(self):
        command = self.launch(binary=None)
        manifest = SCRIPT.parent / "Cargo.toml"
        self.assertEqual(command[:12], ["cargo", "run", "--manifest-path", str(manifest), "-p", "openraft_libp2p_cluster", "--features", "gui", "--bin", "olpc-view", "--", "--node"])
        self.assertEqual(command.count("--node"), 9)
        self.assertEqual(command.count("--metadata-node"), 3)


if __name__ == "__main__":
    unittest.main()
