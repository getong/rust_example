import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "script" / "build-docker.sh"
TRIXIE = ["rust:1-trixie", "debian:trixie-slim"]
MIRROR_TRIXIE = ["registry.example/rust:1-trixie", "registry.example/debian:trixie-slim"]


class BuildDockerTest(unittest.TestCase):
    def run_build(self, cached=(), pull_failures=0, build_exit=0, **settings):
        with tempfile.TemporaryDirectory(prefix="olpc build test ") as directory:
            root = Path(directory)
            docker = root / "docker"
            docker.write_text(f"#!{sys.executable}\n" + '''
import json
import os
from pathlib import Path
import sys

arguments = sys.argv[1:]
log = Path(os.environ["MOCK_DOCKER_LOG"])
previous = [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []
with log.open("a") as output:
    output.write(json.dumps(arguments) + "\\n")
if arguments[:2] == ["image", "inspect"]:
    cached = json.loads(os.environ["MOCK_CACHED_IMAGES"])
    sys.exit(0 if all(image in cached for image in arguments[2:]) else 1)
if arguments[0] == "pull":
    attempts = sum(call == arguments for call in previous)
    sys.exit(1 if attempts < int(os.environ["MOCK_PULL_FAILURES"]) else 0)
if arguments[0] == "build":
    sys.exit(int(os.environ["MOCK_BUILD_EXIT"]))
if arguments[0] == "push":
    sys.exit(0)
sys.exit(2)
''')
            docker.chmod(0o755)
            sleep = root / "sleep"
            sleep.write_text("#!/bin/sh\nexit 0\n")
            sleep.chmod(0o755)
            lock = root / "Cargo.lock"
            lock.touch()
            environment = os.environ.copy()
            for name in (
                "BUILDER_IMAGE", "RUNTIME_IMAGE", "IMAGE", "TAG", "PUSH", "CARGO_JOBS",
                "CARGO_REGISTRY_MIRROR", "CARGO_OFFLINE", "RUN_TLS_TESTS",
            ):
                environment.pop(name, None)
            environment.update({
                "PATH": f"{root}{os.pathsep}{environment['PATH']}",
                "CARGO_HOME_DIR": str(root / "cargo home"),
                "WORKSPACE_LOCK": str(lock),
                "TMPDIR": str(root),
                "MOCK_DOCKER_LOG": str(root / "docker.jsonl"),
                "MOCK_CACHED_IMAGES": json.dumps(list(cached)),
                "MOCK_PULL_FAILURES": str(pull_failures),
                "MOCK_BUILD_EXIT": str(build_exit),
                **settings,
            })
            result = subprocess.run(
                ["bash", str(SCRIPT)], env=environment, capture_output=True, text=True,
                timeout=10,
            )
            calls = [json.loads(line) for line in (root / "docker.jsonl").read_text().splitlines()]
            self.assertEqual(list(root.glob("olpc-cargo-lock.*")), [])
            return result, calls

    def assert_images(self, result, calls, expected):
        self.assertEqual(result.returncode, 0, result.stderr)
        builds = [call for call in calls if call[0] == "build"]
        self.assertEqual(len(builds), 1)
        self.assertIn(f"BUILDER_IMAGE={expected[0]}", builds[0])
        self.assertIn(f"RUNTIME_IMAGE={expected[1]}", builds[0])
        self.assertIn("--pull=false", builds[0])

    def test_uses_cached_trixie_pair(self):
        result, calls = self.run_build(cached=TRIXIE + MIRROR_TRIXIE)
        self.assert_images(result, calls, TRIXIE)
        self.assertFalse(any(call[0] == "pull" for call in calls))

    def test_pulls_missing_trixie_runtime_without_switching_images(self):
        result, calls = self.run_build(cached=TRIXIE[:1] + MIRROR_TRIXIE)
        self.assert_images(result, calls, TRIXIE)
        self.assertEqual([call for call in calls if call[0] == "pull"], [["pull", TRIXIE[1]]])

    def test_downloads_only_missing_base_images(self):
        for cached in ([], TRIXIE[:1], TRIXIE[1:]):
            with self.subTest(cached=cached):
                result, calls = self.run_build(cached=cached)
                self.assert_images(result, calls, TRIXIE)
                self.assertEqual(
                    [call for call in calls if call[0] == "pull"],
                    [["pull", image] for image in TRIXIE if image not in cached],
                )

    def test_explicit_image_preserves_other_trixie_default(self):
        for settings, expected in (
            ({"BUILDER_IMAGE": TRIXIE[0]}, TRIXIE),
            ({"RUNTIME_IMAGE": TRIXIE[1]}, TRIXIE),
            ({"BUILDER_IMAGE": MIRROR_TRIXIE[0]}, [MIRROR_TRIXIE[0], TRIXIE[1]]),
            ({"RUNTIME_IMAGE": MIRROR_TRIXIE[1]}, [TRIXIE[0], MIRROR_TRIXIE[1]]),
        ):
            with self.subTest(settings=settings):
                result, calls = self.run_build(cached=MIRROR_TRIXIE, **settings)
                self.assert_images(result, calls, expected)

    def test_preserves_custom_images_build_options_and_push(self):
        images = MIRROR_TRIXIE
        result, calls = self.run_build(
            cached=images, BUILDER_IMAGE=images[0], RUNTIME_IMAGE=images[1],
            IMAGE="myrepo/olpc", TAG="test", PUSH="1", CARGO_JOBS="8",
            CARGO_OFFLINE="true", RUN_TLS_TESTS="true",
            CARGO_REGISTRY_MIRROR="sparse+https://example.com/index/",
        )
        self.assert_images(result, calls, images)
        build = next(call for call in calls if call[0] == "build")
        for argument in (
            "CARGO_JOBS=8", "CARGO_OFFLINE=true", "RUN_TLS_TESTS=true",
            "CARGO_REGISTRY_MIRROR=sparse+https://example.com/index/", "myrepo/olpc:test",
        ):
            self.assertIn(argument, build)
        self.assertEqual(calls[-1], ["push", "myrepo/olpc:test"])

    def test_retries_transient_pull_failures_before_building(self):
        result, calls = self.run_build(cached=TRIXIE[:1], pull_failures=2)
        self.assert_images(result, calls, TRIXIE)
        self.assertEqual([call for call in calls if call[0] == "pull"], [["pull", TRIXIE[1]]] * 3)
        self.assertEqual(calls[-1][0], "build")

    def test_stops_after_three_failed_pulls_without_building_or_pushing(self):
        result, calls = self.run_build(cached=TRIXIE[:1], pull_failures=100, PUSH="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(TRIXIE[1], result.stderr)
        self.assertIn("BUILDER_IMAGE and RUNTIME_IMAGE", result.stderr)
        self.assertEqual([call for call in calls if call[0] == "pull"], [["pull", TRIXIE[1]]] * 3)
        self.assertFalse(any(call[0] in ("build", "push") for call in calls))

    def test_does_not_push_when_build_fails(self):
        result, calls = self.run_build(cached=TRIXIE, build_exit=42, PUSH="1")
        self.assertEqual(result.returncode, 42)
        self.assertFalse(any(call[0] == "push" for call in calls))


if __name__ == "__main__":
    unittest.main()
