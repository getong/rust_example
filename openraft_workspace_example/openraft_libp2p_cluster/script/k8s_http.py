import argparse
import atexit
import base64
import functools
import json
import os
import pathlib
import re
import secrets
import select
import ssl
import subprocess
import time
import urllib.request


SECRET_NAME = "olpc-http-security"
SECURITY_FILES = ("credentials.json", "client.token", "ca.crt", "tls.crt", "tls.key")
FORWARDS = {}


def kubectl(namespace, *arguments, **options):
    return subprocess.run(
        ["kubectl", "--request-timeout=15s", "-n", namespace, *arguments],
        check=True, **options,
    )


def secret_data(namespace):
    response = kubectl(namespace, "get", "secret", SECRET_NAME, "--ignore-not-found",
                       "-o", "json", capture_output=True, text=True).stdout.strip()
    if not response:
        return None
    return {name: base64.b64decode(value, validate=True)
            for name, value in json.loads(response)["data"].items()}


def openssl(*arguments):
    subprocess.run(["openssl", *arguments], check=True, stdout=subprocess.DEVNULL,
                   stderr=subprocess.PIPE)


def bootstrap(namespace, directory):
    os.umask(0o077)
    if not re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", namespace):
        raise ValueError("invalid Kubernetes namespace")
    directory = pathlib.Path(directory)
    directory.mkdir(parents=True, exist_ok=True)
    data = secret_data(namespace)
    if data is not None:
        if not set(SECURITY_FILES) <= data.keys():
            raise ValueError(f"{SECRET_NAME} is incomplete; restore the original HTTP security Secret")
        for name in SECURITY_FILES:
            path = directory / name
            path.write_bytes(data[name])
            path.chmod(0o600)
    else:
        token = secrets.token_urlsafe(48)
        (directory / "client.token").write_text(token)
        (directory / "credentials.json").write_text(json.dumps([{
            "subject": "kubernetes-automation", "role": "admin", "token": token,
            "expires_unix_secs": int(time.time()) + 365 * 86400,
        }]))
        openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-sha256",
                "-days", "3650", "-subj", "/CN=OLPC Kubernetes HTTP CA",
                "-addext", "basicConstraints=critical,CA:TRUE",
                "-addext", "keyUsage=critical,keyCertSign,cRLSign",
                "-addext", "subjectKeyIdentifier=hash",
                "-keyout", str(directory / "ca.key"), "-out", str(directory / "ca.crt"))
        openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-sha256",
                "-subj", "/CN=olpc-http", "-keyout", str(directory / "tls.key"),
                "-out", str(directory / "tls.csr"))
        names = ["IP:127.0.0.1", "DNS:localhost"]
        for service in ("olpc-meta", "olpc-data", "olpc-api"):
            names.extend([f"DNS:{service}", f"DNS:{service}.{namespace}",
                          f"DNS:{service}.{namespace}.svc", f"DNS:{service}.{namespace}.svc.cluster.local",
                          f"DNS:*.{service}.{namespace}.svc.cluster.local"])
        extensions = directory / "tls.ext"
        extensions.write_text("basicConstraints=critical,CA:FALSE\n"
                              "subjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n"
                              "keyUsage=critical,digitalSignature,keyEncipherment\n"
                              "extendedKeyUsage=serverAuth\nsubjectAltName=" + ",".join(names) + "\n")
        openssl("x509", "-req", "-in", str(directory / "tls.csr"),
                "-CA", str(directory / "ca.crt"), "-CAkey", str(directory / "ca.key"),
                "-set_serial", str(secrets.randbits(128) or 1), "-days", "365", "-sha256",
                "-extfile", str(extensions), "-out", str(directory / "tls.crt"))
        kubectl(namespace, "create", "secret", "generic", SECRET_NAME,
                *(f"--from-file={name}={directory / name}" for name in SECURITY_FILES))
    credentials = json.loads((directory / "credentials.json").read_text())
    token = (directory / "client.token").read_text().strip()
    if not any(item.get("token") == token and item.get("role") == "admin"
               and item.get("expires_unix_secs", 0) > time.time() for item in credentials):
        raise ValueError(f"{SECRET_NAME} requires an unexpired admin credential")
    openssl("x509", "-in", str(directory / "tls.crt"), "-checkend", "86400", "-noout")
    openssl("verify", "-CAfile", str(directory / "ca.crt"), str(directory / "tls.crt"))
    headers = directory / "client.headers"
    headers.write_text(f"Authorization: Bearer {token}\n")
    headers.chmod(0o600)
    print(f"HTTP authentication and TLS ready: Secret/{SECRET_NAME}")


@functools.cache
def security(namespace):
    token_file = os.environ.get("OLPC_HTTP_TOKEN_FILE")
    ca_file = os.environ.get("OLPC_HTTP_CA_FILE")
    if token_file and ca_file:
        token = pathlib.Path(token_file).read_text().strip()
        context = ssl.create_default_context(cafile=ca_file)
    else:
        data = secret_data(namespace)
        if data is None:
            return None
        token = data["client.token"].decode().strip()
        context = ssl.create_default_context(cadata=data["ca.crt"].decode())
    if not 32 <= len(token) <= 256 or not token.isascii() or not all(33 <= ord(char) <= 126 for char in token):
        raise ValueError("invalid HTTP credential; restore the HTTP security Secret")
    return token, context


class RejectRedirects(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, response, status, message, headers, new_url):
        return None


def open_url(request, timeout, context=None):
    opener = urllib.request.build_opener(
        urllib.request.ProxyHandler({}), RejectRedirects(),
        urllib.request.HTTPSHandler(context=context),
    )
    return opener.open(request, timeout=timeout)


def stop_forward(process):
    if process.poll() is not None:
        return
    process.terminate()
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait(timeout=5)


def forwarded_port(namespace, pod):
    existing = FORWARDS.get((namespace, pod))
    if existing is not None and existing[0].poll() is None:
        return existing[1]
    process = subprocess.Popen(
        ["kubectl", "--request-timeout=15s", "-n", namespace, "port-forward",
         "--address=127.0.0.1", "--pod-running-timeout=10s", f"pod/{pod}", ":3000"],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    atexit.register(stop_forward, process)
    if not select.select([process.stdout], [], [], 15)[0]:
        stop_forward(process)
        raise subprocess.TimeoutExpired(process.args, 15)
    output = process.stdout.readline()
    address = re.search(r"Forwarding from 127\.0\.0\.1:(\d+)", output)
    if address is None:
        stop_forward(process)
        raise subprocess.CalledProcessError(1, process.args, stderr=output)
    port = address.group(1)
    FORWARDS[(namespace, pod)] = (process, port)
    return port


def invalidate_forward(namespace, pod):
    existing = FORWARDS.pop((namespace, pod), None)
    if existing is not None:
        stop_forward(existing[0])


def main():
    parser = argparse.ArgumentParser(description="Prepare persistent Kubernetes HTTP authentication and TLS")
    parser.add_argument("--namespace", required=True)
    parser.add_argument("--directory", required=True)
    options = parser.parse_args()
    bootstrap(options.namespace, options.directory)


if __name__ == "__main__":
    main()
