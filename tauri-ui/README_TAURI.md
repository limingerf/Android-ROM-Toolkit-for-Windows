# Android ROM Toolkit — Rust + Tauri 2 液态玻璃桌面端

## 目录结构（解压至仓库根目录）
- `Scripts/tauri_bridge.py`：轻量 Python JSON 桥接层，零侵入复用现有 `Scripts/application.py` (`ArtController`)
- `tauri-ui/`：Rust + Tauri 2 桌面端工程（内置 Win11 `window-vibrancy` Acrylic 亚克力透明窗体 + 液态玻璃前端）

## 本地开发与提 PR 步骤
```bash
# 1. 解压到你的 Android-ROM-Toolkit-for-Windows 仓库根目录
# 2. 进入 tauri-ui 安装 Tauri CLI 并启动开发模式
cd tauri-ui
npm install
npm run dev

# 3. 构建 Windows 发行安装包 (.exe / .msi)
npm run build

# 4. 提交分支并提 PR
git checkout -b feat/tauri-liquid-glass-ui
git add Scripts/tauri_bridge.py tauri-ui
git commit -m "feat(ui): add Rust + Tauri 2 Liquid Glass desktop frontend"
git push -u origin feat/tauri-liquid-glass-ui
```
