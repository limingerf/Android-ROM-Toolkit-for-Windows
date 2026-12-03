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
# 在仓库根执行：先构建无头 Python 桥接（CI 自动执行这一步）
pyinstaller --onefile --console --name art-bridge `
  --paths . --exclude-module PySide6 --exclude-module PyQt5 --exclude-module PyQt6 `
  --exclude-module tkinter --exclude-module matplotlib --exclude-module numpy `
  --distpath .bridge-dist Scripts\tauri_bridge_entry.py
New-Item -ItemType Directory -Force tauri-ui\src-tauri\binaries | Out-Null
Copy-Item .bridge-dist\art-bridge.exe tauri-ui\src-tauri\binaries\art-bridge.exe -Force

cd tauri-ui
npm run tauri -- build --no-bundle
# 输出：src-tauri/target/release/android-rom-toolkit-tauri.exe
```

构建脚本会把 `src-tauri/binaries/art-bridge.exe` 嵌入主程序；发布产物只有一个 exe，不要求用户另放 `art.exe` 或安装 Python。

GitHub Actions 会在 `tauri-ui/**` 或桥接入口变更时自动构建并上传 `art-tauri-windows` 产物。

## 后端查找顺序

1. `ART_BRIDGE_EXE` 指定的外部桥接（调试用，不能指向 Tauri 主程序自身）。
2. 源码仓库的 `Scripts/tauri_bridge.py`（开发模式，用 `ART_PYTHON` 或 `python`）。
3. 发布版内嵌的 `art-bridge.exe`，首次运行释放到 `%LOCALAPPDATA%\AndroidRomToolkit\bridge`。
4. 旧便携目录同级的 `art.exe`（兼容旧布局；如果它其实是 Tauri 主程序则拒绝启动）。

因此正常发布只需要把 Tauri exe 放进包含 `art-res/` 和 `DNA_*` 工程的目录，双击即可；**不要**把 Tauri exe 改名成 `art.exe` 去覆盖原来的 CLI 后端。`art.exe --bridge` 是旧的隐藏入口，内置桥接已经不再依赖它。
