import contextlib
import http.server
import json
import os
import pathlib
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.error
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import k8s_http
import k8s_shards


class HttpSecurityTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory(prefix="olpc-http-test-")
        cls.directory = pathlib.Path(cls.temporary.name)
        with mock.patch.object(k8s_http, "secret_data", return_value=None), \
                mock.patch.object(k8s_http, "kubectl"):
            k8s_http.bootstrap("test-cluster", cls.directory)
        cls.token = (cls.directory / "client.token").read_text()

    @classmethod
    def tearDownClass(cls):
        cls.temporary.cleanup()

    @contextlib.contextmanager
    def server(self, tls=True):
        received = []
        token = self.token

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *arguments):
                pass

            def do_GET(self):
                received.append((self.path, dict(self.headers), None))
                if self.path == "/redirect":
                    self.send_response(302)
                    self.send_header("Location", "/destination")
                    self.end_headers()
                    return
                if self.path == "/missing":
                    self.send_error(404)
                    return
                if tls and self.headers.get("Authorization") != f"Bearer {token}":
                    self.send_error(401)
                    return
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b'{"ok":true}')

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                received.append((self.path, dict(self.headers), body))
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b'{"ok":true}')

        server = http.server.HTTPServer(("127.0.0.1", 0), Handler)
        if tls:
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.load_cert_chain(self.directory / "tls.crt", self.directory / "tls.key")
            server.socket = context.wrap_socket(server.socket, server_side=True)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        client_context = ssl.create_default_context(cafile=self.directory / "ca.crt")
        try:
            with mock.patch.object(k8s_shards, "forwarded_port", return_value=str(server.server_port)), \
                    mock.patch.object(k8s_shards, "security", return_value=(self.token, client_context)):
                yield received
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=5)

    def test_generated_certificate_passes_strict_tls_and_authenticated_request(self):
        with self.server() as received:
            self.assertEqual(k8s_shards.request("test-cluster", "pod", "/metadata/shop"), {"ok": True})
        self.assertEqual(received[0][1]["Authorization"], f"Bearer {self.token}")

    def test_existing_secret_preserves_credentials_certificates_and_permissions(self):
        data = {name: (self.directory / name).read_bytes() for name in k8s_http.SECURITY_FILES}
        with tempfile.TemporaryDirectory(prefix="olpc-http-restore-") as temporary, \
                mock.patch.object(k8s_http, "secret_data", return_value=data), \
                mock.patch.object(k8s_http, "kubectl") as command:
            restored = pathlib.Path(temporary)
            k8s_http.bootstrap("test-cluster", restored)
            for name, expected in data.items():
                self.assertEqual((restored / name).read_bytes(), expected)
                self.assertEqual((restored / name).stat().st_mode & 0o777, 0o600)
            self.assertEqual((restored / "client.headers").stat().st_mode & 0o777, 0o600)
            command.assert_not_called()

    def test_migration_request_has_idempotency_and_current_timestamp(self):
        with self.server() as received:
            response = k8s_shards.request("test-cluster", "pod", "/shards/split",
                                         {"group_id": "users", "key": "m"},
                                         idempotency_key="k8s-operation-1")
            self.assertTrue(response["ok"])
        self.assertEqual(received[0][1]["Idempotency-Key"], "k8s-operation-1")
        self.assertLess(abs(int(received[0][1]["X-Operation-Timestamp"]) - time.time()), 5)

    def test_untrusted_certificate_never_falls_back_to_plaintext(self):
        with self.server() as received, \
                mock.patch.object(k8s_shards, "security", return_value=(self.token, ssl.create_default_context())), \
                mock.patch.dict(os.environ, {"OLPC_K8S_ALLOW_LEGACY_HTTP": "1"}):
            with self.assertRaisesRegex(ValueError, "certificate validation failed"):
                k8s_shards.request("test-cluster", "pod", "/metadata/shop")
        self.assertEqual(received, [])

    def test_legacy_read_fallback_sends_no_credential(self):
        with self.server(tls=False) as received, \
                mock.patch.dict(os.environ, {"OLPC_K8S_ALLOW_LEGACY_HTTP": "1"}):
            self.assertEqual(k8s_shards.request("test-cluster", "pod", "/metadata/shop"), {"ok": True})
        self.assertEqual(len(received), 1)
        self.assertNotIn("Authorization", received[0][1])

    def test_legacy_read_preserves_http_error_status(self):
        with self.server(tls=False), \
                mock.patch.dict(os.environ, {"OLPC_K8S_ALLOW_LEGACY_HTTP": "1"}):
            with self.assertRaises(subprocess.CalledProcessError) as error:
                k8s_shards.request("test-cluster", "pod", "/missing")
        self.assertEqual(error.exception.returncode, 404)

    def test_post_never_falls_back_to_plaintext(self):
        with self.server(tls=False) as received, \
                mock.patch.dict(os.environ, {"OLPC_K8S_ALLOW_LEGACY_HTTP": "1"}):
            with self.assertRaises(OSError):
                k8s_shards.request("test-cluster", "pod", "/metadata/shop", {"key": "value"})
        self.assertEqual(received, [])

    def test_redirect_is_not_followed_with_credentials(self):
        with self.server() as received:
            with self.assertRaises(subprocess.CalledProcessError) as error:
                k8s_shards.request("test-cluster", "pod", "/redirect")
        self.assertEqual(error.exception.returncode, 302)
        self.assertEqual(len(received), 1)

    def test_missing_secret_fields_are_rejected_without_replacement(self):
        with tempfile.TemporaryDirectory(prefix="olpc-http-invalid-") as temporary, \
                mock.patch.object(k8s_http, "secret_data", return_value={}), \
                mock.patch.object(k8s_http, "kubectl") as command:
            with self.assertRaisesRegex(ValueError, "incomplete"):
                k8s_http.bootstrap("test-cluster", temporary)
        command.assert_not_called()

    def test_expired_credential_is_rejected_without_replacement(self):
        data = {name: (self.directory / name).read_bytes() for name in k8s_http.SECURITY_FILES}
        credentials = json.loads(data["credentials.json"])
        credentials[0]["expires_unix_secs"] = int(time.time()) - 1
        data["credentials.json"] = json.dumps(credentials).encode()
        with tempfile.TemporaryDirectory(prefix="olpc-http-expired-") as temporary, \
                mock.patch.object(k8s_http, "secret_data", return_value=data), \
                mock.patch.object(k8s_http, "kubectl") as command:
            with self.assertRaisesRegex(ValueError, "unexpired admin credential"):
                k8s_http.bootstrap("test-cluster", temporary)
        command.assert_not_called()

    def test_metadata_read_tries_next_node_after_transport_failure(self):
        with mock.patch.object(k8s_shards, "request", side_effect=[
            urllib.error.URLError(ConnectionRefusedError()), {"version": 24},
        ]) as request:
            self.assertEqual(k8s_shards.metadata_request("test-cluster", "shop"), {"version": 24})
        self.assertEqual(request.call_count, 2)


if __name__ == "__main__":
    unittest.main()
