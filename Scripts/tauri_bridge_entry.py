#!/usr/bin/env python3
"""Frozen entry point for the Tauri JSON bridge.

The packaged desktop app uses this instead of ``main.py`` so PyInstaller does
not pull the Qt GUI (and its ~40 MB of PySide6 binaries) into the embedded
bridge payload.  The bridge speaks the same JSON protocol as
``main.py --bridge``.
"""
import multiprocessing
import sys
from pathlib import Path

ROOT_DIR = Path(__file__).resolve().parent.parent
if str(ROOT_DIR) not in sys.path:
    sys.path.insert(0, str(ROOT_DIR))

from Scripts.tauri_bridge import main  # noqa: E402


if __name__ == "__main__":
    multiprocessing.freeze_support()
    args = sys.argv[1:]
    # The controller invokes its own executable for isolated jobs and for the
    # avbtool helper.  The embedded payload must keep those entry points alive;
    # otherwise every long job would restart the JSON bridge instead.
    if args and args[0] == "--worker":
        from Scripts.worker import main as worker_main
        raise SystemExit(worker_main())
    if args and args[0] == "--avbtool":
        from Scripts.avbtool_windows import main as avbtool_main
        raise SystemExit(avbtool_main(args[1:]))
    # The host app launches this payload with `--bridge --root ...` so the
    # same file can also stand in for a full art.exe.  The bridge parser only
    # understands `--root`, so drop the dispatch flag here.
    bridge_args = [arg for arg in args if arg != "--bridge"]
    raise SystemExit(main(bridge_args))
