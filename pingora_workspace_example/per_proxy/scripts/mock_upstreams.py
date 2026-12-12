import argparse
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        body = json.dumps(
            {"upstream": self.server.route, "path": self.path}
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def main():
    parser = argparse.ArgumentParser(description="Run stable and beta demo upstreams")
    parser.add_argument("--stable-port", type=int, default=8081)
    parser.add_argument("--beta-port", type=int, default=8082)
    args = parser.parse_args()
    servers = []
    workers = []
    try:
        for route, port in (("stable", args.stable_port), ("beta", args.beta_port)):
            server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
            server.daemon_threads = True
            server.route = route
            servers.append(server)
        for server in servers:
            worker = threading.Thread(target=server.serve_forever, daemon=True)
            worker.start()
            workers.append(worker)
            print(f"{server.route}: http://127.0.0.1:{server.server_port}", flush=True)
        threading.Event().wait()
    except KeyboardInterrupt:
        pass
    finally:
        for server, worker in zip(servers, workers):
            server.shutdown()
            worker.join()
        for server in servers:
            server.server_close()


if __name__ == "__main__":
    main()
