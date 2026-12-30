import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "script" / "k8s-run-clusters.sh"


class KubernetesDeploymentTest(unittest.TestCase):
    def run_deployment(self, directory, image_id="first", configure_exit=0):
        root = Path(directory)
        tools = root / "tools"
        tools.mkdir(exist_ok=True)
        source = '''
import json
import os
from pathlib import Path
import sys

tool = Path(sys.argv[0]).name
arguments = sys.argv[1:]
with open(os.environ["MOCK_LOG"], "a") as output:
    output.write(json.dumps([tool, *arguments]) + "\\n")
if tool == "python3":
    if arguments and arguments[0].endswith("k8s_shards.py"):
        mode = arguments[1]
        if mode == "prepare":
            directory = Path(os.environ["STATE_DIR"])
            (directory / "layout.json").write_text('{"groups":{}}')
        sys.exit(int(os.environ["MOCK_CONFIGURE_EXIT"]) if mode == "configure" else 0)
    os.execv(sys.executable, [sys.executable, *arguments])
if tool == "docker":
    if arguments[:2] == ["image", "inspect"]:
        if arguments[arguments.index("--format") + 1] != '{{json .Config}} {{json .RootFS.Layers}} {{.Os}} {{.Architecture}}':
            sys.exit(4)
        print(json.dumps({"image": os.environ["MOCK_IMAGE_ID"]}))
    elif arguments[0] == "run":
        for role, count in (("meta", 3), ("data", 9)):
            for ordinal in range(count):
                print(f"olpc-{role}-{ordinal} peer-{role}-{ordinal}")
    else:
        sys.exit(2)
    sys.exit(0)
if arguments[:1] == ["-n"]:
    arguments = arguments[2:]
if arguments[0] == "cluster-info":
    sys.exit(0)
if arguments[:2] == ["get", "configmap"]:
    print('{"data":{"SHARD_MAX_GROUPS_PER_COLLECTION":"0"}}')
elif arguments[:2] in (["get", "secret"], ["get", "pvc"]):
    pass
elif arguments[0] == "create":
    if "-f" in arguments:
        print(Path(arguments[arguments.index("-f") + 1]).read_text())
    else:
        print('{"kind":"List","items":[]}')
elif arguments[0] == "apply":
    if arguments[arguments.index("-f") + 1] == "-":
        sys.stdin.read()
elif arguments[0] != "rollout":
    sys.exit(3)
'''
        for name in ("docker", "kubectl", "python3"):
            executable = tools / name
            executable.write_text(f"#!{sys.executable}\n" + source)
            executable.chmod(0o700)
        environment = os.environ.copy()
        environment.update({
            "PATH": str(tools) + os.pathsep + environment["PATH"],
            "NS": "example", "IMAGE": "test-image", "TAG": "same-tag",
            "SKIP_BUILD": "1", "LOAD_MODE": "none", "STATE_DIR": str(root / "state"),
            "SHARD_SPLIT_KEYS": "0", "SHARD_SPLIT_BYTES": "536870912",
            "SHARD_MAX_GROUPS_PER_COLLECTION": "0", "SHARD_AUTO_BALANCE": "false",
            "SHARD_BOUNDARIES": '{"users":["m"],"orders":["m"],"products":["m"]}',
            "MOCK_LOG": str(root / "calls.jsonl"), "MOCK_IMAGE_ID": image_id,
            "MOCK_CONFIGURE_EXIT": str(configure_exit),
        })
        result = subprocess.run([str(SCRIPT)], env=environment, capture_output=True, text=True, timeout=30)
        calls = [json.loads(line) for line in (root / "calls.jsonl").read_text().splitlines()]
        return result, calls

    def test_rollout_order_and_image_change_under_the_same_tag(self):
        with tempfile.TemporaryDirectory() as directory:
            result, calls = self.run_deployment(directory)
            self.assertEqual(result.returncode, 0, result.stderr)
            operations = []
            for tool, *arguments in calls:
                if tool == "kubectl" and "-l" in arguments:
                    operations.append(arguments[arguments.index("-l") + 1])
                elif tool == "kubectl" and "rollout" in arguments:
                    operations.append(arguments[arguments.index("status") + 1])
                elif tool == "python3" and arguments[0].endswith("k8s_shards.py"):
                    operations.append(arguments[1])
            self.assertEqual(operations, ["validate", "prepare", "app!=olpc-data", "statefulset/olpc-meta",
                                          "configure", "app=olpc-data", "statefulset/olpc-data", "reconcile"])
            manifest_path = Path(directory, "state", "metadata-business.yaml")
            first_manifest = manifest_path.read_text()
            first_checksum = hashlib.sha256(b'{"image": "first"}\n').hexdigest()
            self.assertEqual(first_manifest.count(f"checksum/olpc-image: {first_checksum}"), 2)
            result, _ = self.run_deployment(directory)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(first_manifest, manifest_path.read_text())
            result, _ = self.run_deployment(directory, image_id="second")
            self.assertEqual(result.returncode, 0, result.stderr)
            second_manifest = manifest_path.read_text()
            second_checksum = hashlib.sha256(b'{"image": "second"}\n').hexdigest()
            self.assertEqual(second_manifest.count(f"checksum/olpc-image: {second_checksum}"), 2)
            self.assertNotEqual(first_manifest, second_manifest)

    def test_failed_metadata_update_stops_before_data_rollout(self):
        with tempfile.TemporaryDirectory() as directory:
            result, calls = self.run_deployment(directory, configure_exit=42)
            self.assertEqual(result.returncode, 42, result.stderr)
            self.assertFalse(any("app=olpc-data" in call for call in calls))
            self.assertFalse(any("statefulset/olpc-data" in call for call in calls))


if __name__ == "__main__":
    unittest.main()
