"""Isolated ROM jobs with structured logs and staged output publication."""
from __future__ import annotations

import contextlib
import json
import os
import shutil
import stat
import struct
import sys
import tempfile
import traceback
import hashlib
from pathlib import Path

from Scripts.application import ArtController, ROOT
from Scripts.Primary.Utils import (
    copy_tree, enable_case_sensitive_directory, raise_on_case_collisions, remove_tree,
)
from Scripts.Primary.WorkSpace import LayoutError, ProjectLayout, partition_name

def _emit(event, **payload):
    # JSON events are consumed by Rust, not by a Windows console.  Keeping the
    # payload ASCII-only means a GBK stdout can never fail on U+FFFD produced
    # by a native tool's undecodable output; Rust turns the escapes back into
    # Unicode before the UI sees them.
    line = json.dumps({"event": event, **payload}, ensure_ascii=True) + "\n"
    stream = sys.__stdout__ or sys.stdout
    stream.write(line)
    stream.flush()


def _configure_stdio():
    """Make the JSON pipe UTF-8 even when Python inherited a GBK console."""
    for stream in (sys.stdin, sys.stdout, sys.stderr, sys.__stdout__, sys.__stderr__):
        if stream is None or not hasattr(stream, "reconfigure"):
            continue
        try:
            stream.reconfigure(encoding="utf-8", errors="replace")
        except (AttributeError, OSError, ValueError):
            pass


class _LogStream:
    def __init__(self):
        self.pending = ""
    def write(self, value):
        if isinstance(value, bytes):
            value = _decode_output(value)
        self.pending += value
        while "\n" in self.pending:
            line, self.pending = self.pending.split("\n", 1)
            _emit("log", message=line)
        return len(value)
    def flush(self):
        if self.pending:
            _emit("log", message=self.pending)
            self.pending = ""
    def isatty(self):
        return False
    @property
    def encoding(self):
        return "utf-8"
    @property
    def buffer(self):
        return self


def _decode_output(value):
    for encoding in ("utf-8", "gbk", "mbcs"):
        try:
            return value.decode(encoding)
        except (LookupError, UnicodeDecodeError):
            continue
    return value.decode("utf-8", "replace")

def _bind(layout, sparse=False, root=None):
    from Scripts.Primary.Utils import V
    from Scripts.Primary.Settings import _SETUP_DEFAULTS, normalize_setup_manifest
    from Scripts.Platform.runtime import detect_toolchain
    V.layout = layout
    V.project = layout.project_dir.name
    for key, value in {"project_dir": layout.project_dir, "input": layout.input_dir, "out": layout.out_dir,
                       "workspace": layout.workspace_dir, "config": layout.config_dir}.items():
        setattr(V, key, str(value) + os.sep)
    V.JM = True
    root = Path(root or ROOT).resolve()
    settings = root / "art-res" / "settings.json"
    V.SETUP_MANIFEST = dict(_SETUP_DEFAULTS)
    if settings.is_file():
        # A truncated settings file (killed write, full disk) must not kill
        # every job: fall back to the defaults and say so.
        try:
            loaded = json.loads(settings.read_text(encoding="utf-8"))
            if not isinstance(loaded, dict):
                raise ValueError("设置文件必须是 JSON 对象")
            V.SETUP_MANIFEST.update(normalize_setup_manifest(loaded))
        except (OSError, ValueError, TypeError) as error:
            print(f"设置文件无效，已使用默认设置：{settings} ({error})", flush=True)
    V.SETUP_MANIFEST["REPACK_SPARSE_IMG"] = "1" if sparse else "0"
    V.toolchain = detect_toolchain(root)

def _publish(pairs, *, replace=False, workspace=None):
    def _make_writable(path):
        """Allow replacement of read-only artifacts on Windows.

        Extracted ROM metadata and old OUT images often inherit the source
        archive's read-only bit.  ``os.replace`` then fails during the
        transaction backup even though the destination is inside the project.
        Only clear the write-protection bit; ownership and other mode bits are
        left intact.
        """
        try:
            # On Windows the DOS read-only attribute is not consistently
            # reflected in ``st_mode``.  Setting a normal writable file mode
            # unconditionally is safe here because the file is about to be
            # moved into a private transaction directory or replaced.
            os.chmod(path, 0o666)
        except OSError:
            pass

    # Preflight all names before moving any staged artifact.
    for source, destination in pairs:
        if not source.exists():
            raise RuntimeError(f"任务未生成预期产物：{source}")
        if not replace and (destination.exists() or destination.is_symlink()):
            raise FileExistsError(f"产物已存在，未覆盖：{destination}")
    backup_dir = None
    backups = []
    if replace:
        # Extraction is intentionally repeatable.  Move old artifacts aside
        # first, then publish the complete staged result.  A failed publish
        # restores every old path so a working workspace is never lost.
        if workspace is None:
            # Legacy callers: stay inside the project (OUT or WORKSPACE) and
            # never use the project root, which must contain only INPUT, OUT,
            # WORKSPACE and OTA_WORK.
            workspace = next((destination.parent for _, destination in pairs
                              if destination.parent.name == "config"), None)
            if workspace is None:
                workspace = pairs[0][1].parent
            if Path(workspace).name == "config":
                workspace = Path(workspace).parent
        workspace = Path(workspace)
        if not workspace.is_dir():
            workspace = workspace.parent
        # Keep the transaction directory inside the project WORKSPACE.  A
        # leftover in the project root made ProjectLayout.state() report
        # "unsupported", permanently blocking every later job on that project.
        backup_dir = Path(tempfile.mkdtemp(prefix=".art-backup-", dir=workspace))
        for index, (_source, destination) in enumerate(pairs):
            if destination.exists() or destination.is_symlink():
                _make_writable(destination)
                backup = backup_dir / str(index)
                os.replace(destination, backup)
                backups.append((backup, destination))
    moved = []
    try:
        for source, destination in pairs:
            destination.parent.mkdir(parents=True, exist_ok=True)
            os.replace(source, destination)
            moved.append((source, destination))
    except Exception:
        for source, destination in reversed(moved):
            if destination.exists() or destination.is_symlink():
                _make_writable(destination)
                os.replace(destination, source)
        for backup, destination in reversed(backups):
            if backup.exists() or backup.is_symlink():
                _make_writable(backup)
                os.replace(backup, destination)
        if backup_dir:
            remove_tree(backup_dir, ignore_errors=True)
        raise
    if backup_dir:
        remove_tree(backup_dir, ignore_errors=True)
    return [str(destination) for _, destination in pairs]


def _tree_fingerprint(root):
    """Fingerprint a workspace tree without depending on filename encoding.

    A boot ramdisk extracted by the bundled magiskboot contains symlinks that
    Cygwin materializes as reparse points Windows cannot resolve.  ``stat()``
    and ``open()`` on such an entry raise ``WinError 1920`` even though the
    path belongs to the tree, which used to abort every init_boot/vendor_boot
    extraction at the post-extraction fingerprint.  Record the name with an
    "unreadable" marker instead of failing the job; the marker is stable, so a
    later repack still compares against the same baseline.
    """
    digest = hashlib.sha256()
    root = Path(root)
    for path in sorted(root.rglob("*"), key=lambda p: p.relative_to(root).as_posix()):
        relative = path.relative_to(root).as_posix().encode("utf-8", "surrogatepass")
        try:
            status = path.stat()
        except OSError:
            digest.update(relative)
            digest.update(b"\0unreadable")
            continue
        if not stat.S_ISREG(status.st_mode):
            continue
        digest.update(relative)
        digest.update(str(status.st_size).encode())
        try:
            with path.open("rb") as stream:
                for chunk in iter(lambda: stream.read(1024 * 1024), b""):
                    digest.update(chunk)
        except OSError:
            digest.update(b"\0unreadable")
    return digest.hexdigest()


def _repack_artifacts(out_dir, partition, target):
    """Return only the files produced for the requested partition format.

    Repack helpers also write ``dynamic_partitions_op_list`` into OUT as
    metadata for later super-image work. It is not a partition artifact and
    may be held open by the GUI, so treating every file in the staging OUT
    directory as a publish candidate can make a valid image fail at the final
    rename step. Keep the publish transaction scoped to the requested image
    or OTA package and its transfer list.
    """
    out_dir = Path(out_dir)
    if target == "img":
        names = [f"{partition}.img"]
    elif target == "dat":
        names = [f"{partition}.new.dat", f"{partition}.transfer.list"]
    elif target == "dat.br":
        names = [f"{partition}.new.dat.br", f"{partition}.transfer.list"]
    else:
        raise ValueError(f"不支持的回包格式: {target}")
    artifacts = [out_dir / name for name in names if (out_dir / name).is_file()]
    if not artifacts:
        raise RuntimeError(f"回包失败，未生成 {partition} 的 {target} 产物")
    missing = [name for name in names if not (out_dir / name).is_file()]
    if target != "img" and missing:
        raise RuntimeError(f"回包缺少配套产物：{', '.join(missing)}")
    return artifacts


def _file_sha256(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _source_image(layout, partition):
    names = [partition]
    if partition.endswith(("_a", "_b")):
        names.append(partition[:-2])
    for name in names:
        for suffix in (".img", ".sparse.img", ".raw.img"):
            candidate = layout.input_dir / (name + suffix)
            if candidate.is_file():
                return candidate
    return None


def _logical_image_size(path):
    """Byte size of an image, reading the sparse header when there is one.

    ``stat().st_size`` of an Android sparse image is the length of the
    container, not the logical partition size.  Sizing a rebuild from it makes
    mke2fs/e2fsdroid fail, or publishes a partition far smaller than the
    original the user asked to preserve.
    """
    from Scripts.Primary.ImageTools import is_sparse_image
    path = Path(path)
    try:
        if is_sparse_image(str(path)):
            with path.open("rb") as stream:
                header = stream.read(28)
            if len(header) == 28:
                block_size, total_blocks = struct.unpack("<II", header[12:20])
                if block_size and total_blocks:
                    return block_size * total_blocks
    except (OSError, ValueError, struct.error):
        pass
    return path.stat().st_size


def _fixed_ext4_geometry(source_image, scratch_dir):
    """Filesystem geometry of the original vendor/odm image, or ``None``.

    vendor/odm sit on fixed-size dynamic partitions, so a rebuild has to reuse
    the original block/inode counts, UUID and label.  Sparse inputs are expanded
    first because their superblock is not at offset 1024.
    """
    if source_image is None:
        return None
    from Scripts.ReMake.ext4 import read_ext4_geometry
    from Scripts.Primary.ImageTools import is_sparse_image, sparse_to_raw
    path = Path(source_image)
    try:
        if is_sparse_image(str(path)):
            raw = Path(scratch_dir) / (path.stem + ".raw.img")
            sparse_to_raw(str(path), str(raw), temp_dir=str(scratch_dir))
            path = raw
    except (OSError, ValueError) as error:
        print(f"读取原始镜像几何失败: {error}", flush=True)
        return None
    return read_ext4_geometry(str(path))


def _sweep_stale_transactions(root):
    """Remove abandoned job/publish directories left behind by killed jobs.

    The worker stages each job in a TemporaryDirectory and publishes through a
    transaction directory; both are only cleaned up on a graceful exit, so a
    cancelled job used to leave a full copy of the ROM behind forever.  Only
    clearly abandoned entries are removed, so a concurrently running job is
    never disturbed.
    """
    import time
    cutoff = time.time() - 24 * 3600
    try:
        entries = list(Path(root).iterdir())
    except OSError:
        return
    for entry in entries:
        name = entry.name
        if not name.startswith((".art-job-", ".art-backup-")):
            continue
        try:
            if entry.is_dir() and entry.stat().st_mtime < cutoff:
                remove_tree(entry, ignore_errors=True)
        except OSError:
            continue

def _prepare_case_sensitivity(directory):
    """Mark the empty job root case-sensitive; return False when unavailable.

    Windows only allows the NTFS per-directory flag to be set while a directory
    is empty, and only for an account with the required privilege (Developer
    Mode or an elevated process).  Extraction itself does not need the flag:
    it only matters for the rare image that contains two sibling names differing
    solely by case.  Warn and keep going instead of failing the whole job.
    """
    if enable_case_sensitive_directory(directory):
        return True
    print(
        "警告：无法为本次解包启用 Windows 目录大小写敏感（需要开发者模式或管理员权限）。"
        "解包将继续；仅当镜像包含仅大小写不同的同名文件或目录时，这些名称可能无法同时保留。",
        flush=True,
    )
    return False

def execute(request):
    controller = ArtController(request["root"])
    params = request["params"]
    layout = controller._layout(params["project"])
    operation = request["operation"]
    # Reclaim what killed/cancelled jobs left behind before staging this one.
    _sweep_stale_transactions(layout.workspace_dir)
    _sweep_stale_transactions(layout.project_dir)
    with tempfile.TemporaryDirectory(prefix=".art-job-", dir=layout.workspace_dir) as temporary:
        case_sensitive = True
        if operation == "extract" and os.name == "nt":
            # Case sensitivity cannot be enabled on a populated directory. Set
            # the flag on the empty job root before ProjectLayout creates any
            # children; NTFS then propagates it to the extracted partition tree.
            # It is an optimisation, not a requirement: refusing to extract at
            # all locked every account without Developer Mode or administrator
            # rights out of payload and boot-class extraction, even though
            # ordinary Android trees contain no case-variant siblings.
            case_sensitive = _prepare_case_sensitivity(temporary)
        stage = ProjectLayout(Path(temporary) / "stage").initialize()
        _bind(stage, params.get("sparse", False), controller.root)
        if operation == "extract":
            return _extract(controller, layout, stage, params, case_sensitive)
        if operation == "convert":
            return _convert(controller, layout, stage, params)
        if operation == "repack":
            return _repack(controller, layout, stage, params)
        if operation == "repack_batch":
            return _repack_batch(controller, layout, stage, params)
        if operation == "repack_super":
            return _repack_super(controller, layout, stage, params)
        raise ValueError("未知任务")

def _extract(controller, layout, stage, params, case_sensitive=True):
    from Scripts.Primary.ImageTools import get_file_type
    from Scripts.Extract.image import decompress_img
    if os.name == "nt" and case_sensitive:
        # The job's empty temporary root was marked before initialization, so
        # these directories should inherit case sensitivity from NTFS.  A
        # missing flag only costs the ability to keep case-variant siblings
        # apart; the extractor reports that precisely when it meets one.
        for directory in (stage.workspace_dir, stage.input_dir, stage.out_dir, stage.config_dir):
            if not enable_case_sensitive_directory(directory):
                print(f"警告：{directory} 未继承大小写敏感标记，按普通目录继续解包。", flush=True)
                break
    sources = params.get("sources")
    if sources is None:
        sources = [str(p) for p in layout.input_dir.iterdir() if p.is_file()
                   and not p.name.startswith(".") and not p.name.endswith((".transfer.list", ".patch.dat"))]
    if not sources:
        raise ValueError("INPUT 中没有可提取的文件")
    for index, value in enumerate(sources):
        source = Path(value).resolve()
        if source.parent != layout.input_dir.resolve() or not source.is_file():
            raise ValueError("先将输入导入该工程的 INPUT，再执行提取")
        fmt = controller.inspect_input(source)["format"]
        _emit("progress", current=index, total=len(sources), message=source.name)
        print(f"开始提取 {source.name} [{fmt}]", flush=True)
        if fmt == "payload":
            from Scripts.Extract.payload import info, main as unpack_payload, run as unpack_payload_part
            selected = params.get("payload_partitions") or []
            if selected:
                available = {name for name, _size in info(source)}
                unknown = sorted(set(selected) - available)
                if unknown:
                    raise ValueError(f"Payload 中不存在分区：{', '.join(unknown)}")
                for name in selected:
                    unpack_payload_part(str(source), str(stage.out_dir), name)
            else:
                unpack_payload(str(source), str(stage.out_dir))
            if params.get("deep", True):
                _dispatch_extracted_images(stage, source.name)
        elif fmt == "super":
            from Scripts.Primary.SuperTools import unpack
            unpack(str(source), str(stage.out_dir), parts=params.get("super_partitions") or None,
                   temp_dir=str(stage.workspace_dir))
            if params.get("deep", True):
                _dispatch_extracted_images(stage, source.name)
        elif fmt in {"ext", "erofs", "sparse", "boot", "vendor_boot"}:
            # Legacy EXT4 repairs its working image; keep INPUT immutable.
            name = partition_name(source)
            if (stage.workspace_dir / name).exists():
                raise ValueError(f"同一批任务包含重复分区：{name}")
            copied = stage.input_dir / source.name
            shutil.copyfile(source, copied)
            if not decompress_img(str(copied), str(stage.workspace_dir / name)):
                raise RuntimeError(f"{source.name} 解包失败，原工作区保持不变")
            # Confirm that the extractor preserved case-variant names in the
            # case-sensitive staging tree before publishing it to the project.
            raise_on_case_collisions(stage.workspace_dir / name)
            # Keep an immutable baseline so a later repack can distinguish a
            # clean extraction from a workspace that the user edited.
            source_hash = _file_sha256(source)
            (stage.config_dir / f"{name}_source.json").write_text(json.dumps({
                "source_name": source.name,
                "source_sha256": source_hash,
                "workspace_sha256": _tree_fingerprint(stage.workspace_dir / name),
            }, ensure_ascii=False, indent=2), encoding="utf-8")
        elif fmt in {"dat", "dat.br"}:
            from Scripts.Extract.dat_br import decompress_dat_batch
            copied = stage.input_dir / source.name
            shutil.copyfile(source, copied)
            prefix = source.name.split(".new.dat", 1)[0]
            companions = sorted(source.parent.glob(prefix + ".transfer.list"))
            for ancillary in companions:
                shutil.copyfile(ancillary, stage.input_dir / ancillary.name)
            if not companions:
                raise ValueError(f"{source.name} 缺少对应的 transfer.list")
            decompress_dat_batch([str(copied)], 2 if fmt == "dat.br" else 3)
            if not any(stage.config_dir.glob("*_fsconfig.txt")):
                raise RuntimeError("DAT 解包未生成分区 metadata")
        elif fmt == "win":
            from Scripts.Extract.win import decompress_win
            before = set(stage.workspace_dir.iterdir())
            decompress_win([str(source)])
            if set(stage.workspace_dir.iterdir()) == before:
                raise RuntimeError("WIN 解包未生成目录")
        else:
            raise ValueError(f"暂不支持自动提取 {source.name} [{fmt}]；ZIP 请先解压后导入")
    pairs = [(p, layout.out_dir / p.name) for p in stage.out_dir.iterdir()]
    pairs += [(p, layout.workspace_dir / p.name) for p in stage.workspace_dir.iterdir()
              if p.name != "config" and not p.name.startswith(".")]
    pairs += [(p, layout.config_dir / p.name) for p in stage.config_dir.iterdir()]
    if not pairs:
        raise RuntimeError("任务没有生成产物")
    outputs = _publish(pairs, replace=True, workspace=layout.workspace_dir)
    _emit("progress", current=len(sources), total=len(sources), message="提取完成")
    return {"project": str(layout.project_dir), "workspace": str(layout.workspace_dir), "outputs": outputs}


def _dispatch_extracted_images(stage, label):
    """Run the normal image dispatcher for payload/super output images."""
    from Scripts.Extract.image import decompress_img
    images = sorted(stage.out_dir.glob("*.img"))
    if not images:
        _emit("log", message=f"{label} 未生成可继续解包的 IMG，已保留原始输出")
        return
    for image in images:
        partition = partition_name(image)
        # Super unpackers may leave the temporary unsparsed super image in
        # OUT. It is already the container being processed; sending it back
        # through extract_super re-enters the old interactive confirmation.
        if partition == "super" or image.name.startswith(".super"):
            image.unlink(missing_ok=True)
            continue
        destination = stage.workspace_dir / partition
        _emit("progress", message=f"继续解包 {image.name}")
        if decompress_img(str(image), str(destination)):
            image.unlink(missing_ok=True)

def _convert(controller, layout, stage, params):
    from Scripts.Primary.ImageTools import raw_to_sparse, sparse_to_raw, get_file_type
    source = Path(params["source"]).resolve()
    if source.parent not in {layout.input_dir.resolve(), layout.out_dir.resolve()} or not source.is_file():
        raise ValueError("转换源必须在该工程 INPUT 或 OUT 中")
    target = params["target"]
    if target not in {"raw", "sparse"}:
        raise ValueError("转换目标必须是 raw 或 sparse")
    suffix = ".raw.img" if target == "raw" else ".sparse.img"
    # ``Path.stem`` strips only the last suffix, so ``system_a.sparse.img``
    # became ``system_a.sparse.raw.img`` and every later consumer resolved the
    # partition as ``system_a.sparse``.  Use the canonical parser, which also
    # keeps repeated conversions from compounding suffixes.
    try:
        stem = partition_name(source)
    except LayoutError:
        stem = source.stem
    destination = stage.out_dir / (stem + suffix)
    function = sparse_to_raw if target == "raw" else raw_to_sparse
    function(str(source), str(destination), temp_dir=str(stage.workspace_dir))
    return {"outputs": _publish([(destination, layout.out_dir / destination.name)], replace=True,
                                workspace=layout.workspace_dir),
            "format": get_file_type(destination) if destination.exists() else target}

def _apply_repack_overrides(params):
    """Apply per-job advanced repack options to the in-process manifest."""
    from Scripts.Primary.Utils import V
    if params.get("rw") is not None:
        V.SETUP_MANIFEST["REPACK_TO_RW"] = "1" if str(params["rw"]).lower() in {"1", "rw", "true"} else "0"
    if params.get("resize") is not None:
        V.SETUP_MANIFEST["RESIZE_IMG"] = "1" if str(params["resize"]).lower() in {"1", "true"} else "0"
    if params.get("utc") is not None:
        V.SETUP_MANIFEST["UTC"] = str(params["utc"])
    if params.get("brotli_level") is not None:
        V.SETUP_MANIFEST["REPACK_BR_LEVEL"] = str(params["brotli_level"])


def _repack(controller, layout, stage, params):
    from Scripts.Primary.Utils import V
    partition = ProjectLayout.validate_component(params["partition"], "分区")
    source = layout.partition_dir(partition)
    if not source.is_dir():
        raise ValueError("分区目录不存在")
    original_format = next((p["format"] for p in controller.list_partitions(str(layout.project_dir)) if p["name"] == partition), "unknown")
    if original_format == "unknown":
        raise ValueError("缺少原始分区 metadata，不能确定回包格式")
    source_format = original_format
    output_format = params.get("filesystem", original_format)
    if source_format in {"boot", "vendor_boot"} and output_format not in {"auto", source_format}:
        raise ValueError("boot 镜像只能按原格式回包")
    if output_format not in {"ext", "erofs"}:
        output_format = original_format
    if source_format == "ext" and partition.removesuffix("_a").removesuffix("_b") in {"vendor", "odm"} and output_format != "ext":
        raise ValueError("vendor/odm 必须保持原始 EXT4 文件系统")
    if output_format == "ext":
        original_format = "ext"
    elif output_format == "erofs":
        original_format = "erofs"
    if original_format == "ext" and V.toolchain.mode == "native" and not V.toolchain.resolve("e2fsck", required=False):
        from Scripts.Platform.runtime import bootstrap_native_ext4_tools, detect_toolchain
        print("缺少 Windows 原生 EXT4 校验工具，正在补齐工具和 DLL…", flush=True)
        bootstrap_native_ext4_tools(controller.root, progress=lambda message: print(message, flush=True))
        V.toolchain = detect_toolchain(controller.root)
        V.toolchain.resolve("e2fsck")
    V.SETUP_MANIFEST["REPACK_IMAGE_SIZE"] = params.get("image_size", "auto")
    V.SETUP_MANIFEST.pop("REPACK_IMAGE_SIZE_BYTES", None)
    if V.SETUP_MANIFEST["REPACK_IMAGE_SIZE"] == "original":
        original_source = _source_image(layout, partition)
        if original_source:
            V.SETUP_MANIFEST["REPACK_IMAGE_SIZE_BYTES"] = str(_logical_image_size(original_source))
            V.SETUP_MANIFEST["REPACK_IMAGE_SIZE"] = "auto"
        else:
            V.SETUP_MANIFEST["REPACK_IMAGE_SIZE"] = "auto"
    if params.get("erofs_compressor"):
        V.SETUP_MANIFEST["REPACK_EROFS_COMPRESSOR"] = params["erofs_compressor"]
    if params.get("erofs_level") is not None:
        V.SETUP_MANIFEST["REPACK_EROFS_LEVEL"] = str(params["erofs_level"])
    # Per-job overrides for the advanced controls.  These used to live only in
    # the dialog and never reached the manifest, so changing them did nothing.
    _apply_repack_overrides(params)
    fixed_geometry = source_format == "ext" and output_format == "ext" and partition.removesuffix("_a").removesuffix("_b") in {"vendor", "odm"}
    source_image = _source_image(layout, partition) if fixed_geometry else None
    baseline = layout.config_dir / f"{partition}_source.json"
    clean_workspace = False
    if source_image and baseline.is_file():
        try:
            record = json.loads(baseline.read_text(encoding="utf-8"))
            clean_workspace = (
                record.get("source_sha256") == _file_sha256(source_image)
                and record.get("workspace_sha256") == _tree_fingerprint(source)
            )
        except (OSError, ValueError, json.JSONDecodeError):
            clean_workspace = False
    if fixed_geometry and params.get("target", "img") == "img" and source_image and (clean_workspace or not baseline.exists()):
        # A clean extraction must retain the original ext4 geometry.  Direct
        # passthrough also supports projects created by older releases that
        # predate the baseline manifest; edits in new extractions are checked.
        passthrough = stage.out_dir / (partition + ".img")
        shutil.copyfile(source_image, passthrough)
        from Scripts.Primary.ImageTools import is_sparse_image, sparse_to_raw
        check_image = passthrough
        if is_sparse_image(passthrough):
            check_image = Path(sparse_to_raw(passthrough, stage.workspace_dir / ".check.raw.img"))
        if V.toolchain.run(["e2fsck", "-fn", str(check_image)]) != 0:
            raise RuntimeError("原始 EXT4 文件系统检查未通过，未发布镜像")
        if params.get("_defer_publish"):
            return {"staged_artifacts": [str(passthrough)],
                    "format": "img", "validation": "原镜像直通，保留 vendor/odm 原始几何结构；e2fsck -fn 通过"}
        return {"outputs": _publish([(passthrough, layout.out_dir / passthrough.name)], replace=True,
                                    workspace=layout.workspace_dir),
                "format": "img", "validation": "原镜像直通，保留 vendor/odm 原始几何结构；e2fsck -fn 通过"}
    geometry = None
    if fixed_geometry:
        # vendor/odm are fixed-size EXT4 partitions.  Once the workspace has been
        # edited the image must be rebuilt around the new tree, but it has to keep
        # the original geometry (block/inode counts, UUID, label) and the exact
        # partition size, otherwise the super metadata and fstab no longer line
        # up.  Pin the rebuild to the source image's geometry instead of refusing.
        geometry = _fixed_ext4_geometry(source_image, stage.workspace_dir)
        if geometry is None:
            raise ValueError(
                "vendor/odm 工作区已修改，但读不到原始镜像的 EXT4 几何信息。"
                "请确认 INPUT 目录下仍有未修改的 <分区>.img，或把工作区恢复为未修改状态。"
            )
        V.SETUP_MANIFEST["REPACK_IMAGE_SIZE_BYTES"] = str(geometry["size_bytes"])
        V.SETUP_MANIFEST["REPACK_IMAGE_SIZE"] = "auto"
    if original_format == "ext":
        for tool in ("mke2fs", "e2fsdroid", "e2fsck"):
            V.toolchain.resolve(tool)
    copy_tree(source, stage.workspace_dir / partition)
    for meta in layout.config_dir.glob(partition + "_*"):
        shutil.copy2(meta, stage.config_dir / meta.name)
    copied = str(stage.workspace_dir / partition)
    fsconfig = str(stage.config_dir / (partition + "_fsconfig.txt"))
    contexts = str(stage.config_dir / (partition + "_contexts.txt"))
    target = params.get("target", "img")
    if target not in {"img", "dat", "dat.br"}:
        raise ValueError("不支持的回包格式")
    if original_format == "boot" and target != "img":
        raise ValueError("boot 只能回包为 IMG")
    flag = {"img": 8, "dat": 10, "dat.br": 11}[target]
    if original_format == "boot":
        from Scripts.ReMake.boot import boot_repack
        boot_repack(copied, str(stage.out_dir))
    else:
        if not Path(fsconfig).is_file() or not Path(contexts).is_file():
            raise ValueError("缺少 fsconfig 或 SELinux contexts")
        if original_format == "ext":
            from Scripts.ReMake.ext4 import recompress_ext4
            info_path = stage.config_dir / (partition + "_info.txt")
            recompress_ext4(copied, fsconfig, contexts,
                            str(info_path) if info_path.is_file() else None, flag,
                            geometry=geometry)
        else:
            from Scripts.ReMake.erofs import recompress_erofs
            recompress_erofs(copied, fsconfig, contexts, None, flag)
    artifacts = _repack_artifacts(stage.out_dir, partition, target)
    validation = "工具成功返回；尚未进行设备启动验证"
    image = stage.out_dir / (partition + ".img")
    if original_format == "ext" and image.is_file():
        from Scripts.Primary.ImageTools import is_sparse_image, sparse_to_raw
        check_image = image
        if is_sparse_image(image):
            check_image = Path(sparse_to_raw(image, stage.workspace_dir / ".check.raw.img"))
        if V.toolchain.run(["e2fsck", "-fn", str(check_image)]) != 0:
            raise RuntimeError("EXT4 文件系统检查未通过")
        validation = "e2fsck -fn 通过；尚未进行设备启动验证"
        if geometry:
            # A rebuilt vendor/odm must keep the exact shape of the original, or
            # the partition no longer matches the super metadata and fstab.
            from Scripts.ReMake.ext4 import read_ext4_geometry
            rebuilt = read_ext4_geometry(str(check_image))
            if rebuilt is None:
                raise RuntimeError("回包产物不是可识别的 EXT4 镜像，已阻止发布")
            drift = [key for key in ("block_size", "blocks", "inodes", "uuid")
                     if rebuilt.get(key) != geometry.get(key)]
            if drift:
                raise RuntimeError(
                    "vendor/odm 重建后的文件系统几何与原始镜像不一致（%s），已阻止发布"
                    % "、".join(drift)
                )
            validation = ("保留原始 EXT4 几何（块大小/块数/inode/UUID）；"
                          "e2fsck -fn 通过；尚未进行设备启动验证")
    # The job staged a copy of the metadata, so keep the labels completed
    # during this repack in the project file where the user can correct them.
    completed_contexts = stage.config_dir / (partition + "_contexts.txt")
    if completed_contexts.is_file():
        from Scripts.Primary.FileConfigPatcher import persist_context_rules
        persist_context_rules(str(layout.config_dir / completed_contexts.name), str(completed_contexts))
    if params.get("_defer_publish"):
        return {"staged_artifacts": [str(path) for path in artifacts], "format": target,
                "validation": validation}
    pairs = [(path, layout.out_dir / path.name) for path in artifacts]
    return {"outputs": _publish(pairs, replace=True, workspace=layout.workspace_dir), "format": target,
            "validation": validation}


def _repack_batch(controller, layout, stage, params):
    partitions = params.get("partitions") or []
    if not partitions:
        raise ValueError("请选择至少一个工作区分区")
    outputs = []
    validations = []
    collected = stage.workspace_dir / ".batch-repack-artifacts"
    collected.mkdir()
    for index, partition in enumerate(partitions):
        _emit("progress", current=index, total=len(partitions), message=f"回包 {partition}")
        result = _repack(controller, layout, stage,
                         {**params, "partition": partition, "_defer_publish": True})
        for artifact_name in result.get("staged_artifacts", []):
            artifact = Path(artifact_name)
            destination = collected / artifact.name
            if destination.exists():
                raise FileExistsError(f"批量回包产生重名产物：{destination.name}")
            os.replace(artifact, destination)
        if result.get("validation"):
            validations.append(f"{partition}: {result['validation']}")
    _emit("progress", current=len(partitions), total=len(partitions), message="批量回包完成")
    artifacts = sorted(path for path in collected.iterdir() if path.is_file())
    outputs = _publish([(path, layout.out_dir / path.name) for path in artifacts], replace=True,
                       workspace=layout.workspace_dir)
    return {"outputs": outputs, "format": params.get("target", "img"),
            "validation": "；".join(validations)}


def _repack_super(controller, layout, stage, params):
    sources = params.get("sources") or []
    if not sources:
        raise ValueError("请选择至少一个 OUT/INPUT 镜像")
    super_type = int(params.get("super_type", 0))
    if super_type not in {0, 1, 2}:
        raise ValueError("super 类型必须是 0、1 或 2")
    copied = []
    allowed = {layout.input_dir.resolve(), layout.out_dir.resolve()}
    seen = set()

    def slot_of(path):
        stem = partition_name(path)
        return stem[-2:] if stem.endswith(("_a", "_b")) else ""

    for value in sources:
        source = Path(value).resolve()
        if source.parent not in allowed or not source.is_file() or source.suffix.lower() != ".img":
            raise ValueError("super 输入必须是工程 INPUT 或 OUT 下的 IMG")
        # ``Path.stem`` leaves an extra suffix for ``system_a.sparse.img``
        # and ``system_a.raw.img``.  Use the canonical image-name parser so
        # sparse/raw variants are grouped into the same logical partition.
        logical_name = partition_name(source)
        if logical_name.endswith(("_a", "_b")):
            logical_name = logical_name[:-2]
        if logical_name in seen:
            # A/B projects often list both slots; the builder derives the
            # other slot from INPUT, so passing both defined <name>_a twice
            # and made lpmake reject the metadata.
            continue
        seen.add(logical_name)
        variants = [source]
        if super_type == 1:
            # Stage both slots (and sparse/raw spellings) even when the user
            # only selected one of them; otherwise the B slot silently became
            # a zero-sized partition.
            for directory in (layout.input_dir, layout.out_dir):
                for candidate in directory.glob(logical_name + "*.img"):
                    if not candidate.is_file() or candidate in variants:
                        continue
                    try:
                        stem = partition_name(candidate)
                    except LayoutError:
                        continue
                    if stem in {logical_name, logical_name + "_a", logical_name + "_b"}:
                        variants.append(candidate)
        primary = next((path for path in variants if slot_of(path) == "_a"), None)
        primary = primary or next((path for path in variants if not slot_of(path)), source)
        for variant in variants:
            destination = stage.input_dir / variant.name
            if destination.exists():
                continue
            shutil.copyfile(variant, destination)
        copied.append((logical_name, str(stage.input_dir / primary.name)))
    from Scripts.ReMake.super import repack_super
    if not repack_super(copied, super_type, 1 if params.get("sparse", False) else 0):
        raise RuntimeError("super.img 合成失败")
    # Only the finished container is a publishable artifact.  A failed lpmake
    # run used to leave its partial .super.img.build / super.img.raw behind,
    # and every file in the staging OUT directory was published.
    artifact = stage.out_dir / "super.img"
    if not artifact.is_file():
        raise RuntimeError("super 回包失败，未生成 super.img")
    return {"outputs": _publish([(artifact, layout.out_dir / artifact.name)], replace=True,
                                workspace=layout.workspace_dir),
            "format": "super", "super_type": super_type}

def main():
    _configure_stdio()
    log = _LogStream()
    try:
        request = json.loads(sys.stdin.readline())
        with contextlib.redirect_stdout(log), contextlib.redirect_stderr(log):
            result = execute(request)
        log.flush()
        _emit("result", data=result)
    except BaseException as error:
        log.flush()
        _emit("error", message=f"{type(error).__name__}: {error}")
        sys.exit(1)

if __name__ == "__main__":
    main()
