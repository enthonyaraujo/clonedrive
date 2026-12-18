"""Independent loopback comparison. Run from the repository root on Fedora."""
import argparse
import hashlib
import http.server
from pathlib import Path
import statistics
import subprocess
import tempfile
import threading
import time


class Source(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def do_HEAD(self):
        self.serve(False)

    def do_GET(self):
        self.serve(True)

    def serve(self, body):
        length = len(self.server.payload)
        start, end = 0, length - 1
        if "Range" in self.headers:
            left, right = self.headers["Range"].removeprefix("bytes=").split("-")
            start = int(left)
            if right:
                end = min(int(right), end)
            self.send_response(206)
            self.send_header("Content-Range", f"bytes {start}-{end}/{length}")
        else:
            self.send_response(200)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(end - start + 1))
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Last-Modified", "Wed, 15 Dec 2021 12:00:00 GMT")
        self.end_headers()
        if body:
            try:
                for i in range(start, end + 1, 65536):
                    if self.server.delay:
                        time.sleep(self.server.delay)
                    self.wfile.write(self.server.payload[i:min(end + 1, i + 65536)])
            except (ConnectionResetError, BrokenPipeError):
                pass


def run(args, folder, server):
    data = server.payload
    sha = hashlib.sha256(data).hexdigest()
    md5 = hashlib.md5(data, usedforsecurity=False).hexdigest()
    url = f"http://127.0.0.1:{server.server_port}"
    env = {"HOME": str(folder), "PATH": "/usr/bin:/bin", "NO_PROXY": "127.0.0.1", "LC_ALL": "C"}
    cases = [(f"current-{n}", args.probe, n) for n in args.slots]
    if args.before:
        cases.append(("previous", args.before, 3))
    for n in args.slots:
        cases.append((f"rclone-{n}", None, n))
    for delay in [0.00625, 0]:
        server.delay = delay
        results = {name: [] for name, _, _ in cases}
        for repeat in range(args.runs):
            order = cases[repeat % len(cases):] + cases[:repeat % len(cases)]
            for name, probe, slots in order:
                dest = folder / f"{name}-{repeat}.bin"
                if probe:
                    command = [probe.resolve(), url, dest, str(slots), str(len(data)), sha, md5]
                else:
                    command = ["rclone", "--config", "/dev/null", "copyto", ":http:data",
                               dest, "--http-url", url + "/", "--multi-thread-streams",
                               str(slots), "--multi-thread-cutoff", "1M", "--multi-thread-chunk-size",
                               "4M", "--retries", "1"]
                start = time.perf_counter()
                subprocess.run(["/usr/bin/time", "-f", "%U %S %M", "-o", "usage", *command],
                               cwd=folder, env=env, check=True, timeout=90)
                elapsed = time.perf_counter() - start
                user, system, rss = map(float, (folder / "usage").read_text().split())
                with dest.open("rb") as stream:
                    if hashlib.file_digest(stream, "sha256").hexdigest() != sha:
                        raise ValueError(f"checksum mismatch for {name}")
                dest.unlink()
                results[name].append((elapsed, user + system, rss / 1024))
        print(f"{args.mib} MiB, delay per 64 KiB per request {delay}s, {args.runs} runs", flush=True)
        for name, measurements in results.items():
            medians = [statistics.median(col) for col in zip(*measurements)]
            print(name, "median seconds, CPU seconds, peak MiB", *(round(v, 3) for v in medians), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--probe", type=Path, default=Path("target/release/examples/download_probe"))
    parser.add_argument("--before", type=Path)
    parser.add_argument("--slots", nargs="+", type=int, choices=range(1, 9), default=[3, 8])
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--mib", type=int, choices=[32, 64, 128], default=64)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(("127.0.0.1", 0), Source) as host:
        host.payload = bytes(range(256)) * (4096 * options.mib)
        threading.Thread(target=host.serve_forever, daemon=True).start()
        try:
            run(options, Path(tmp), host)
        finally:
            host.shutdown()
