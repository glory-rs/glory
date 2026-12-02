"""Read-only sparse index for verifying a release before its first upload."""

from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import threading
import urllib.error
import urllib.request


@contextmanager
def staged_registry(index_url="https://index.crates.io", download_url="https://static.crates.io/crates"):
    entries = {}
    archives = {}

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path == "/config.json":
                data = json.dumps({"dl": base + "/crates/{crate}/{crate}-{version}.crate"}).encode()
            elif self.path in entries:
                data = entries[self.path]
            elif self.path in archives:
                data = archives[self.path].read_bytes()
            else:
                upstream = (download_url + self.path.removeprefix("/crates")
                            if self.path.startswith("/crates/") else index_url + self.path)
                self.send_response(302)
                self.send_header("Location", upstream)
                self.end_headers()
                return
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def log_message(self, *args):
            pass

    def stage(archive, index, expected_checksum):
        # Cargo 1.98 writes the registry entry as part of 'package --registry'.
        # Keep its exact dependencies, renamed features and archive checksum.
        index_file, = (path for path in index.rglob("*") if path.is_file())
        record = json.loads(index_file.read_bytes())
        name, version = record["name"], record["vers"]
        if archive.name != f"{name}-{version}.crate" or record["cksum"] != expected_checksum:
            raise ValueError("Cargo staging index differs from the verified archive")
        route = "/" + index_file.relative_to(index).as_posix()
        try:
            with urllib.request.urlopen(index_url + route, timeout=30) as response:
                previous = response.read().splitlines()
        except urllib.error.HTTPError as error:
            if error.code != 404:
                raise
            error.close()
            previous = []
        # Preserve other versions required by transitive registry dependencies.
        lines = [line for line in previous if json.loads(line)["vers"] != version]
        archives[f"/crates/{name}/{archive.name}"] = archive
        entries[route] = b"\n".join([*lines, index_file.read_bytes()]) + b"\n"

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        base = f"http://127.0.0.1:{server.server_port}"
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield ["--config", 'source.crates-io.replace-with="release-preview"',
                   "--config", f'source.release-preview.registry="sparse+{base}/"'], stage
        finally:
            server.shutdown()
            thread.join()
