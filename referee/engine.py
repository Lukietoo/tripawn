"""Runs one engine and talks UCI to it. The engine is treated as untrusted code."""

import itertools
import os
import selectors
import subprocess
import time

IMAGE = "rust:1.90-slim-bookworm"
_ids = itertools.count()
_TICK = os.sysconf("SC_CLK_TCK")


class EngineError(Exception):
    """The engine crashed, hung, or broke the protocol."""


class Engine:
    def __init__(self, path, name, cpu=None, sandbox=False, options=()):
        self.name = name
        self.container = None
        path = os.path.abspath(path)
        if sandbox:
            # No network, no writable disk, no other processes, no extra threads.
            self.container = f"tripawn-{os.getpid()}-{next(_ids)}"
            command = [
                "docker", "run", "--rm", "-i", "--name", self.container, "--network", "none",
                "--read-only", "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
                "--user", "65534:65534", "--pids-limit", "1", "--memory", "512m", "--memory-swap", "512m",
                "-v", f"{path}:/engine:ro",
            ]  # fmt: skip
            if cpu is not None:
                command += ["--cpuset-cpus", str(cpu)]
            command += [IMAGE, "/engine"]
        else:
            command = [path] if cpu is None else ["taskset", "-c", str(cpu), path]
        self.process = subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, bufsize=0
        )
        self.buffer = b""
        self.selector = selectors.DefaultSelector()
        self.selector.register(self.process.stdout, selectors.EVENT_READ)
        self.send("uci")
        self.wait_for("uciok", 30)
        for option in options:
            key, value = option.split("=")
            self.send(f"setoption name {key} value {value}")
        self.pid = self.process.pid
        if sandbox:
            found = subprocess.run(
                ["docker", "inspect", "-f", "{{.State.Pid}}", self.container], capture_output=True, text=True, check=True
            )
            self.pid = int(found.stdout)

    def send(self, line):
        try:
            self.process.stdin.write(line.encode() + b"\n")
        except OSError as e:
            raise EngineError("the engine exited") from e

    def read_line(self, deadline):
        while b"\n" not in self.buffer:
            left = deadline - time.perf_counter()
            if left <= 0 or not self.selector.select(left):
                raise EngineError("the engine did not answer in time")
            data = os.read(self.process.stdout.fileno(), 65536)
            if not data:
                raise EngineError("the engine exited")
            self.buffer += data
            if len(self.buffer) > 1 << 20:
                raise EngineError("the engine sent too much output")
        line, self.buffer = self.buffer.split(b"\n", 1)
        return line.decode(errors="replace").strip()

    def wait_for(self, word, seconds):
        """Reads until a line starts with `word`, and returns that line."""
        deadline = time.perf_counter() + seconds
        while True:
            line = self.read_line(deadline)
            if line.split(" ")[0] == word:
                return line

    def new_game(self):
        self.send("ucinewgame")
        self.send("isready")
        self.wait_for("readyok", 10)

    def cpu_seconds(self):
        """CPU time used so far. Read from outside, so the engine cannot misreport it."""
        try:
            with open(f"/proc/{self.pid}/stat") as f:
                fields = f.read().rsplit(")", 1)[1].split()
        except OSError as e:
            raise EngineError("the engine exited") from e
        return (int(fields[11]) + int(fields[12])) / _TICK

    def close(self):
        if self.container:
            subprocess.run(["docker", "kill", self.container], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.process.kill()
        self.process.wait()
        self.selector.close()
        self.process.stdin.close()
        self.process.stdout.close()
