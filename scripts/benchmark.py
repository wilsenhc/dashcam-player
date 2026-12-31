#!/usr/bin/env python3
"""Drive Dashcam Player through states and sample CPU, memory, disk and startup time.

Requires a release build with Rune's live inspector enabled:
    cargo build --release --features rune/tooling
Run on a graphical session with a real Pelsee card folder mounted:
    ./scripts/benchmark.py --card /home/wilsenhc/Pelsee_S3_Touch
"""

import argparse
import json
import os
import re
import signal
import socket
import statistics
import subprocess
import sys
import tempfile
import time

WINDOW = "main"
CLK_TCK = os.sysconf("SC_CLK_TCK")


def mib(kib):
    return round(kib / 1024.0, 1)


def mib_from_bytes(value):
    return round(value / (1024.0 * 1024.0), 1)


def read_proc(pid):
    stat = open(f"/proc/{pid}/stat", "rb").read().decode("utf-8", "replace")
    rest = stat.rsplit(")", 1)[1].split()
    ticks = int(rest[11]) + int(rest[12])
    status = {}
    for line in open(f"/proc/{pid}/status"):
        if ":" in line:
            key, value = line.split(":", 1)
            status[key.strip()] = value.strip()
    rss_kib = int(status["VmRSS"].split()[0])
    threads = int(status["Threads"])
    pss_kib = 0
    try:
        for line in open(f"/proc/{pid}/smaps_rollup"):
            if line.startswith("Pss:"):
                pss_kib = int(line.split()[1])
                break
    except OSError:
        pss_kib = rss_kib
    io = {}
    try:
        for line in open(f"/proc/{pid}/io"):
            key, value = line.split(":", 1)
            io[key.strip()] = int(value.strip())
    except OSError:
        pass
    return {"ticks": ticks, "rss_kib": rss_kib, "pss_kib": pss_kib, "threads": threads, "io": io}


def open_clip_path(pid):
    try:
        for name in os.listdir(f"/proc/{pid}/fd"):
            try:
                target = os.readlink(f"/proc/{pid}/fd/{name}")
            except OSError:
                continue
            if target.endswith(".TS"):
                return target
    except OSError:
        pass
    return None


def sample_state(pid, name, duration, description=""):
    start = read_proc(pid)
    t0 = time.monotonic()
    rss_samples = [start["rss_kib"]]
    pss_samples = [start["pss_kib"]]
    threads = start["threads"]
    clip = open_clip_path(pid)
    while True:
        elapsed = time.monotonic() - t0
        if elapsed >= duration:
            break
        time.sleep(min(0.5, duration - elapsed))
        snap = read_proc(pid)
        rss_samples.append(snap["rss_kib"])
        pss_samples.append(snap["pss_kib"])
        threads = snap["threads"]
        clip = clip or open_clip_path(pid)
    end = read_proc(pid)
    elapsed = time.monotonic() - t0
    cpu = (end["ticks"] - start["ticks"]) / CLK_TCK / elapsed * 100.0
    io_start, io_end = start["io"], end["io"]
    return {
        "name": name,
        "description": description,
        "duration_s": round(elapsed, 2),
        "cpu_percent_one_core": round(cpu, 1),
        "rss_avg_mib": mib(statistics.mean(rss_samples)),
        "rss_max_mib": mib(max(rss_samples)),
        "pss_avg_mib": mib(statistics.mean(pss_samples)),
        "pss_end_mib": mib(end["pss_kib"]),
        "threads": threads,
        "read_logical_mib": mib_from_bytes(io_end.get("rchar", 0) - io_start.get("rchar", 0)),
        "read_storage_mib": mib_from_bytes(io_end.get("read_bytes", 0) - io_start.get("read_bytes", 0)),
        "write_storage_mib": mib_from_bytes(io_end.get("write_bytes", 0) - io_start.get("write_bytes", 0)),
        "open_clip": os.path.basename(clip) if clip else None,
    }


class RpcError(RuntimeError):
    pass


class App:
    def __init__(self, binary, socket_path, log_path=None):
        self.socket_path = socket_path
        self.log = open(log_path, "wb") if log_path else subprocess.DEVNULL
        self.started = time.monotonic()
        self.proc = subprocess.Popen(
            [binary, "--inspect-socket", socket_path],
            stdout=self.log,
            stderr=subprocess.STDOUT,
        )
        self.sock = None
        self.file = None
        self.next_id = 0

    def connect(self, timeout=15.0):
        deadline = time.monotonic() + timeout
        while True:
            if self.proc.poll() is not None:
                raise RuntimeError(f"app exited early with code {self.proc.returncode}")
            try:
                sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                sock.settimeout(5.0)
                sock.connect(self.socket_path)
                self.sock = sock
                self.file = sock.makefile("rwb")
                return
            except OSError:
                if time.monotonic() >= deadline:
                    raise RuntimeError("timed out connecting to inspect socket")
                time.sleep(0.02)

    def call(self, method, params=None, timeout=8.0):
        self.sock.settimeout(timeout)
        self.next_id += 1
        request = {"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params or {}}
        self.file.write((json.dumps(request) + "\n").encode())
        self.file.flush()
        line = self.file.readline()
        if not line:
            raise RpcError(f"{method}: connection closed")
        response = json.loads(line)
        if "error" in response:
            error = response["error"]
            raise RpcError(f"{method}: {error.get('message', error)}")
        return response["result"]

    def tree(self, window=WINDOW):
        result = self.call("tree", {"window": window})
        nodes = []
        stack = [result["tree"]["accessibility"]]
        while stack:
            node = stack.pop()
            nodes.append(node)
            stack.extend(node.get("children", []))
        return result, nodes

    def windows(self):
        return self.call("windows", {}).get("windows", [])

    def input(self, events, window=WINDOW):
        if not isinstance(events, list):
            events = [events]
        return self.call("input", {"window": window, "events": events, "timeout": 5.0})

    def tap(self, key, window=WINDOW):
        return self.input({"type": "tap", "key": key}, window=window)

    def key(self, name, window=WINDOW):
        return self.input({"type": "key", "name": name}, window=window)

    def quit(self):
        try:
            self.call("quit", {}, timeout=2.0)
        except Exception:
            pass
        if self.file:
            try:
                self.file.close()
            except Exception:
                pass
        if self.sock:
            try:
                self.sock.close()
            except Exception:
                pass
        try:
            self.proc.wait(timeout=3.0)
        except subprocess.TimeoutExpired:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=3.0)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=3.0)
        if self.log != subprocess.DEVNULL:
            self.log.close()
        try:
            os.unlink(self.socket_path)
        except OSError:
            pass


def flatten_names(nodes):
    return [node.get("name") or "" for node in nodes]


def has_key(nodes, key):
    return any(node.get("key") == key for node in nodes)


def has_text(nodes, needle):
    return any(needle in (node.get("name") or "") for node in nodes)


def wait_until(app, predicate, timeout, description, interval=0.05):
    deadline = time.monotonic() + timeout
    last = None
    while True:
        try:
            last = app.tree()
        except RpcError:
            last = None
        if last and predicate(*last):
            return last
        if time.monotonic() >= deadline:
            raise TimeoutError(f"timed out waiting for {description}")
        time.sleep(interval)


def resolve_folder(app, path):
    app.tap("empty-folder")
    deadline = time.monotonic() + 3.0
    while True:
        try:
            app.input({"type": "file-dialog", "path": path})
            return
        except RpcError:
            if time.monotonic() >= deadline:
                raise
            time.sleep(0.05)


def visible_nodes_by_prefix(nodes, prefix, y_min, y_max):
    found = []
    for node in nodes:
        key = node.get("key") or ""
        bounds = node.get("bounds") or [0, 0, 0, 0]
        if key.startswith(prefix) and y_min <= bounds[1] <= y_max:
            found.append((bounds[1], key, node))
    return sorted(found, key=lambda item: item[0])


def choose_normal_clip(app):
    app.input({"type": "scroll", "key": "sidebar-scroll", "dy": -600, "dur": 0.4})
    time.sleep(0.7)
    _, nodes = app.tree()
    candidates = visible_nodes_by_prefix(nodes, "clip-normal-", 240.0, 830.0)
    candidates = [c for c in candidates if "[TLP]" not in c[1]]
    if not candidates:
        app.input({"type": "scroll", "key": "sidebar-scroll", "dy": -300, "dur": 0.3})
        time.sleep(0.6)
        _, nodes = app.tree()
        candidates = visible_nodes_by_prefix(nodes, "clip-normal-", 240.0, 830.0)
        candidates = [c for c in candidates if "[TLP]" not in c[1]]
    if not candidates:
        raise RuntimeError("no visible non-TLP normal clip after scrolling")
    key = candidates[0][1]
    app.tap(key)
    time.sleep(0.3)
    return key


def startup_trial(binary, timeout=15.0):
    tmpdir = tempfile.mkdtemp(prefix="dashcam-bench-")
    sock = os.path.join(tmpdir, "inspect.sock")
    app = App(binary, sock)
    first_frame = None
    last_frame = None
    last_change = None
    try:
        t0 = app.started
        app.connect(timeout=timeout)
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            windows = app.windows()
            main = next((w for w in windows if w.get("key") == "main"), None)
            now = time.monotonic()
            if main and main.get("shown") and main.get("frame", 0) > 0:
                frame = main.get("frame")
                if first_frame is None:
                    first_frame = round(now - t0, 3)
                    last_change = now
                elif frame != last_frame:
                    last_change = now
                last_frame = frame
                if now - last_change >= 0.5:
                    return {
                        "first_frame_s": first_frame,
                        "settled_s": round(last_change - t0, 3),
                    }
            time.sleep(0.01)
        if first_frame is None:
            raise TimeoutError("timed out waiting for startup first frame")
        return {"first_frame_s": first_frame, "settled_s": None}
    finally:
        app.quit()
        try:
            os.rmdir(tmpdir)
        except OSError:
            pass


def dir_size(path):
    total = 0
    if not os.path.isdir(path):
        return 0
    for root, _, files in os.walk(path):
        for name in files:
            try:
                total += os.path.getsize(os.path.join(root, name))
            except OSError:
                pass
    return total


def cache_dir():
    base = os.environ.get("XDG_CACHE_HOME") or os.path.join(os.path.expanduser("~"), ".cache")
    return os.path.join(base, "dashcam-player")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", default="target/release/dashcam-player")
    parser.add_argument("--card", default="/home/wilsenhc/Pelsee_S3_Touch")
    parser.add_argument("--startup-trials", type=int, default=3)
    parser.add_argument("--idle-sample", type=float, default=8.0)
    parser.add_argument("--playing-sample", type=float, default=10.0)
    parser.add_argument("--json-out")
    args = parser.parse_args()

    binary = os.path.abspath(args.binary)
    if not os.access(binary, os.X_OK):
        sys.exit(f"benchmark binary not executable: {binary}")
    card = os.path.abspath(args.card)
    if not os.path.isdir(card):
        sys.exit(f"card folder not found: {card}")

    cache_before = dir_size(cache_dir())
    result = {
        "binary": binary,
        "binary_bytes": os.path.getsize(binary),
        "card": card,
        "cache_dir": cache_dir(),
        "cache_mib_before": mib_from_bytes(cache_before),
        "startup_trials": [],
        "states": [],
    }

    print("Measuring cold startup...", file=sys.stderr)
    for _ in range(args.startup_trials):
        trial = startup_trial(binary)
        result["startup_trials"].append(trial)
        settled = "n/a" if trial["settled_s"] is None else f"{trial['settled_s']:.3f}s"
        print(f"  startup: first frame {trial['first_frame_s']:.3f}s, settled {settled}", file=sys.stderr)

    tmpdir = tempfile.mkdtemp(prefix="dashcam-bench-")
    sock = os.path.join(tmpdir, "inspect.sock")
    log_path = os.path.join(tmpdir, "app.log")
    app = None
    try:
        app = App(binary, sock, log_path)
        app.connect()
        wait_until(app, lambda result, nodes: has_key(nodes, "empty-folder"), 15.0, "initial window")
        time.sleep(1.2)
        pid = app.proc.pid
        states = result["states"]

        states.append(sample_state(pid, "idle-empty", args.idle_sample, "window open, no source selected"))

        t_open = time.monotonic()
        resolve_folder(app, card)
        wait_until(
            app,
            lambda result, nodes: bool(re.search(r"\d[\d,]* of [\d,]+ clips", " | ".join(flatten_names(nodes))))
            and has_text(nodes, "Paused"),
            15.0,
            "folder loaded",
        )
        result["open_folder_s"] = round(time.monotonic() - t_open, 3)
        time.sleep(1.0)

        chosen = choose_normal_clip(app)
        result["normal_clip"] = chosen
        time.sleep(0.9)
        states.append(sample_state(pid, "loaded-paused", args.idle_sample, f"normal clip selected paused ({chosen})"))

        app.tap("play-toggle")
        wait_until(app, lambda result, nodes: has_text(nodes, "Playing"), 5.0, "playing")
        time.sleep(2.0)
        states.append(sample_state(pid, "playing", args.playing_sample, "normal clip playing, windowed"))

        app.tap("fullscreen-toggle")
        wait_until(app, lambda result, nodes: has_key(nodes, "fullscreen-root"), 5.0, "fullscreen")
        time.sleep(1.5)
        states.append(sample_state(pid, "fullscreen", args.playing_sample, "normal clip playing, fullscreen"))
        app.key("Escape")
        wait_until(app, lambda result, nodes: not has_key(nodes, "fullscreen-root"), 5.0, "fullscreen exit")
        time.sleep(0.4)
        app.tap("play-toggle")
        wait_until(app, lambda result, nodes: has_text(nodes, "Paused"), 5.0, "paused after fullscreen")
        time.sleep(0.6)

        app.tap("filter-event")
        time.sleep(0.2)
        app.tap("tlp-hide")
        time.sleep(0.3)
        _, nodes = app.tree()
        count_text = next((n.get("name") for n in nodes if re.search(r"\d[\d,]* of [\d,]+ clips", n.get("name") or "")), "")
        result["filter_count"] = count_text
        event_rows = visible_nodes_by_prefix(nodes, "clip-event-", 240.0, 830.0)
        if not event_rows:
            raise RuntimeError("no visible event clip after filters")
        app.tap(event_rows[0][1])
        wait_until(app, lambda result, nodes: has_text(nodes, "Paused"), 5.0, "filtered clip loaded")
        time.sleep(0.9)
        states.append(sample_state(pid, "filtered-paused", args.idle_sample, f"Event only + Hide TLP ({count_text}), paused"))

        app.tap("play-toggle")
        wait_until(app, lambda result, nodes: has_text(nodes, "Playing"), 5.0, "filtered playing")
        time.sleep(2.0)
        states.append(sample_state(pid, "filtered-playing", args.playing_sample, "Event only + Hide TLP, playing"))
        app.tap("play-toggle")
        wait_until(app, lambda result, nodes: has_text(nodes, "Paused"), 5.0, "filtered paused")
        time.sleep(0.3)

        app.tap("clear-filters")
        time.sleep(0.2)
        app.tap("tab-photos")
        wait_until(
            app,
            lambda result, nodes: has_text(nodes, "photos") and has_key(nodes, "photo"),
            5.0,
            "photos tab",
        )
        time.sleep(1.5)
        states.append(sample_state(pid, "photos", args.idle_sample, "Photos tab, first photo displayed"))

        app.tap("tab-videos")
        wait_until(app, lambda result, nodes: has_text(nodes, "clips"), 5.0, "videos tab")
        time.sleep(0.4)
        app.tap("toolbar-about")
        deadline = time.monotonic() + 5.0
        while time.monotonic() < deadline:
            if any(w.get("key") == "about" and w.get("shown") for w in app.windows()):
                break
            time.sleep(0.05)
        else:
            raise TimeoutError("about window did not open")
        time.sleep(1.2)
        states.append(sample_state(pid, "about", args.idle_sample, "About window open over paused video"))
        try:
            app.key("Escape", window="about")
        except RpcError:
            pass
        time.sleep(0.4)
    finally:
        if app:
            app.quit()
        for name in os.listdir(tmpdir):
            try:
                os.unlink(os.path.join(tmpdir, name))
            except OSError:
                pass
        try:
            os.rmdir(tmpdir)
        except OSError:
            pass

    result["cache_mib_after"] = mib_from_bytes(dir_size(cache_dir()))
    first_frames = [t["first_frame_s"] for t in result["startup_trials"]]
    ready_times = [t["settled_s"] for t in result["startup_trials"] if t["settled_s"] is not None]
    result["startup_first_frame_median_s"] = round(statistics.median(first_frames), 3) if first_frames else None
    result["startup_settled_median_s"] = round(statistics.median(ready_times), 3) if ready_times else None

    if args.json_out:
        with open(args.json_out, "w") as handle:
            json.dump(result, handle, indent=2)
            handle.write("\n")

    if first_frames:
        print(f"\nStartup to first frame: median {statistics.median(first_frames):.3f}s "
              f"(trials: {', '.join(f'{v:.3f}' for v in first_frames)})")
    if ready_times:
        print(f"Startup to settled window: median {statistics.median(ready_times):.3f}s "
              f"(trials: {', '.join(f'{v:.3f}' for v in ready_times)})")
    print(f"Open folder / load first clip: {result.get('open_folder_s', 0):.3f}s")
    print(f"Benchmark binary: {mib_from_bytes(result['binary_bytes'])} MiB; "
          f"tile cache: {result['cache_mib_before']} -> {result['cache_mib_after']} MiB\n")
    print("| State | CPU % (1 core) | RSS avg / max (MiB) | PSS avg (MiB) | Threads | Disk read logical / storage (MiB) | Open clip |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | --- |")
    for state in result["states"]:
        clip = state["open_clip"] or "—"
        print(f"| {state['name']} | {state['cpu_percent_one_core']:.1f} | "
              f"{state['rss_avg_mib']:.1f} / {state['rss_max_mib']:.1f} | "
              f"{state['pss_avg_mib']:.1f} | {state['threads']} | "
              f"{state['read_logical_mib']:.1f} / {state['read_storage_mib']:.1f} | {clip} |")


if __name__ == "__main__":
    main()
