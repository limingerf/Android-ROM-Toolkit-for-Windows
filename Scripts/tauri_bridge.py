#!/usr/bin/env python3
"""Lightweight JSON bridge for the Rust + Tauri 2 Liquid Glass frontend.

Reads a single JSON request from stdin (or argv[1]) and prints a JSON response
to stdout so Tauri commands can invoke ArtController without modifying existing
backend code.
"""
from __future__ import annotations

import json
import os
import sys
from pathlib import Path

ROOT_DIR = Path(__file__).resolve().parent.parent
if str(ROOT_DIR) not in sys.path:
    sys.path.insert(0, str(ROOT_DIR))

from Scripts.application import ArtController, ROOT  # noqa: E402
from Scripts.version import APP_VERSION  # noqa: E402


def _controller_root() -> Path:
    """Honor ART_ROOT for development and portable previews.

    The frozen Windows build resolves ``ROOT`` to the directory containing
    ``art.exe``, which is exactly what the desktop UI needs.  During ``tauri
    dev`` the UI lives in ``tauri-ui`` and can point at a checkout or a demo
    directory explicitly instead of relying on the current working directory.
    """
    configured = os.environ.get("ART_ROOT", "").strip()
    if configured:
        return Path(configured).expanduser().resolve()
    return Path(ROOT).resolve()


def _ui_settings_path(controller: ArtController) -> Path:
    p = controller.root / "art-res" / "ui-settings.json"
    p.parent.mkdir(parents=True, exist_ok=True)
    return p


def dispatch(controller: ArtController, action: str, params: dict):
    if action == "meta":
        theme = "light"
        try:
            theme = json.loads(_ui_settings_path(controller).read_text(encoding="utf-8")).get("theme", "light")
        except Exception:
            pass
        frozen = bool(getattr(sys, "frozen", False))
        app_root = Path(ROOT).resolve()
        if frozen:
            mcp_args = ["--mcp"]
        else:
            mcp_args = [str(app_root / "Scripts" / "main.py"), "--mcp"]
        if Path(controller.root).resolve() != app_root:
            mcp_args.extend(["--root", str(controller.root)])
        return {
            "version": APP_VERSION,
            "root": str(controller.root),
            "app_root": str(app_root),
            "theme": theme if theme in ("light", "dark") else "light",
            "frozen": frozen,
            "mcp_config": {
                "mcpServers": {
                    "android-rom-toolkit": {
                        "command": sys.executable,
                        "args": mcp_args,
                    }
                }
            },
        }
    if action == "save_theme":
        theme = params.get("theme", "light")
        _ui_settings_path(controller).write_text(
            json.dumps({"theme": theme}, indent=2, ensure_ascii=False), encoding="utf-8"
        )
        return {"theme": theme}
    if action == "list_projects":
        return controller.list_projects()
    if action == "create_project":
        return controller.create_project(params["name"])
    if action == "delete_project":
        return controller.delete_project(params["project"])
    if action == "project_snapshot":
        proj = params["project"]
        return {
            "inputs": controller.list_inputs(proj),
            "partitions": controller.list_partitions(proj),
            "outputs": controller.list_outputs(proj),
        }
    if action == "import_inputs":
        return controller.import_inputs(params["project"], params["sources"])
    if action == "import_rom_archive":
        return controller.import_rom_archive(params["project"], params["source"])
    if action == "payload_partitions":
        return controller.payload_partitions(params["project"], params["source"])
    if action == "super_partitions":
        return controller.super_partitions(params["project"], params["source"])
    if action == "toolchain_status":
        return controller.toolchain_status()
    if action == "configure_tools":
        return controller.configure_tools(params.get("directory", ""), params.get("backend", "native"))
    if action == "bootstrap_tools":
        return controller.bootstrap_tools()
    if action == "get_settings":
        return controller.get_settings()
    if action == "update_settings":
        return controller.update_settings(params.get("updates", {}))
    if action == "avb_info":
        return controller.avb_info(params["image"])
    if action == "avb_verify":
        return controller.avb_verify(params["image"])
    if action == "avb_erase_footer":
        return controller.avb_erase_footer(params["image"])
    if action == "avb_add_footer":
        return controller.avb_add_footer(
            params["image"],
            kind=params.get("kind", "hash"),
            key=params.get("key"),
        )
    if action == "ota_status":
        return controller.ota_status(params["project"])
    if action == "ota_select_zip":
        return controller.ota_select_zip(params["project"], params["name"])
    if action == "ota_generate_keys":
        return controller.ota_generate_keys(params["project"])
    if action == "ota_verify":
        return controller.ota_verify(params["project"])
    if action == "ota_patch":
        return controller.ota_patch(
            params["project"],
            disable_avb=bool(params.get("disable_avb", False)),
            super_partitions=params.get("super_partitions"),
        )
    if action == "list_plugins":
        return controller.list_plugins()
    if action == "install_plugin":
        return controller.install_plugin(params["source"])
    if action == "remove_plugin":
        return controller.remove_plugin(params["name"])
    if action == "run_job_stream":
        req = controller.job_request(params["operation"], **params.get("job_params", {}))
        proc = controller.start_job(req)
        assert proc.stdout is not None
        for line in proc.stdout:
            sys.stdout.write(line)
            sys.stdout.flush()
        code = proc.wait()
        sys.stdout.write(json.dumps({"event": "finished", "code": code}, ensure_ascii=True) + "\n")
        sys.stdout.flush()
        return None
    raise ValueError(f"Unknown action: {action}")


def _configure_stdio():
    """Keep the JSON pipe UTF-8 even when launched from a GBK console."""
    for stream in (sys.stdin, sys.stdout, sys.stderr, sys.__stdout__, sys.__stderr__):
        if stream is None or not hasattr(stream, "reconfigure"):
            continue
        try:
            stream.reconfigure(encoding="utf-8", errors="replace")
        except (AttributeError, OSError, ValueError):
            pass


def main(argv: list[str] | None = None) -> int:
    _configure_stdio()
    args = list(sys.argv[1:] if argv is None else argv)
    if args and args[0] == "--root" and len(args) > 1:
        os.environ["ART_ROOT"] = args[1]
        args = args[2:]
    raw = args[0] if args else sys.stdin.read()
    payload = json.loads(raw or "{}")
    action = payload.get("action", "")
    params = payload.get("params", {}) or {}
    controller = ArtController(_controller_root())
    try:
        result = dispatch(controller, action, params)
        if action != "run_job_stream":
            sys.stdout.write(json.dumps({"ok": True, "data": result}, ensure_ascii=True))
            sys.stdout.flush()
        return 0
    except Exception as exc:
        if action == "run_job_stream":
            sys.stdout.write(json.dumps({"event": "error", "message": str(exc)}, ensure_ascii=True) + "\n")
            sys.stdout.write(json.dumps({"event": "finished", "code": 1}, ensure_ascii=True) + "\n")
        else:
            sys.stdout.write(json.dumps({"ok": False, "error": str(exc)}, ensure_ascii=True))
        sys.stdout.flush()
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
