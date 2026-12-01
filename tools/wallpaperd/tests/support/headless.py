"""Run wallpaperd graphics checks in a private Weston session."""
from contextlib import contextmanager
import os
from pathlib import Path
import subprocess
import tempfile
import time


@contextmanager
def weston():
    with tempfile.TemporaryDirectory(prefix="wd-headless-") as directory:
        runtime = Path(directory)
        runtime.chmod(0o700)
        env = dict(os.environ, XDG_RUNTIME_DIR=directory, WAYLAND_DISPLAY="test-parent")
        for key in ("WAYLAND_SOCKET", "DISPLAY", "NIRI_SOCKET"):
            env.pop(key, None)
        with (runtime / "weston.log").open("w") as log:
            parent = subprocess.Popen(
                ["weston", "--backend=headless", "--renderer=gl", "--no-config",
                 "--idle-time=0", "--socket=test-parent", "--width=1600", "--height=1000",
                 "--shell=desktop-shell.so"],
                env=env, stdout=log, stderr=log,
            )
            try:
                deadline = time.monotonic() + 10
                while not (runtime / "test-parent").exists():
                    if parent.poll() is not None or time.monotonic() > deadline:
                        raise RuntimeError((runtime / "weston.log").read_text())
                    time.sleep(0.05)
                yield env
            finally:
                parent.terminate()
                try:
                    parent.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    parent.kill()
                    parent.wait()
