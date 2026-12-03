# Android ROM Toolkit — Rust + Tauri 2 液态玻璃桌面端

## 目录结构

- `Scripts/tauri_bridge.py`：轻量 JSON 桥接层，复用现有 `Scripts/application.py` 的 `ArtController`。
- `tauri-ui/`：Rust + Tauri 2 桌面端工程，内置 Win11 `window-vibrancy` Acrylic 亚克力窗体与液态玻璃前端。
- `tauri-ui/dist/`：前端（离线打包了 Tailwind 与 Lucide，不依赖 CDN）。

## 开发模式

```powershell
cd tauri-ui
npm install
# 源码仓库里用 Python 桥接；ART_PYTHON 指向带依赖的 Python
$env:ART_ROOT = (Resolve-Path ..).Path
$env:ART_PYTHON = "C:\path\to\python.exe"
npm run tauri -- dev
```

如果当前目录就是仓库根，`find_repo_root()` 会自动向上找到 `Scripts/tauri_bridge.py`，`ART_ROOT` 可省略。

## 构建 Windows 可执行文件

```powershell
cd tauri-ui
npm run tauri -- build --no-bundle
# 输出：src-tauri/target/release/android-rom-toolkit-tauri.exe
```

GitHub Actions 也会在 `tauri-ui/**` 变更时自动构建并上传 `art-tauri-windows` 产物。

## 与冻结版 art.exe 配合

Tauri 后端按以下顺序寻找桥接：

1. `ART_BRIDGE_EXE` 指定的程序（会追加 `--bridge --root <ART_ROOT>`）。
2. 仓库内的 `Scripts/tauri_bridge.py`（用 `ART_PYTHON` 或 `python` 启动）。
3. Tauri exe 同目录的 `art.exe`（调用 `art.exe --bridge --root <ART_ROOT>`）。

因此发布时可以：

- 把 `art.exe`、`art-res/` 和 Tauri exe 放在同一目录；
- 设置 `ART_ROOT` 指向包含 `DNA_*` 工程与 `art-res/` 的目录；
- 双击 Tauri exe 即可，无需安装 Python。

`art.exe --bridge` 是 `Scripts/main.py` 新增的隐藏入口，不会改变原有 `--gui` / `--mcp` 行为。
