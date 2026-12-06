# Android ROM Toolkit for Windows (A.R.T Next — Liquid Glass WPF + Rust Core)

完整重构版 A.R.T：核心引擎由 **Rust Workspace** 实现，桌面工作台由 **C# .NET 8 + WPF（自绘 Liquid Glass 主题，复刻 Tauri 版视觉）** 构建，原生支持 **GUI / CLI / MCP stdio** 三入口共享同一套底层。

## 已实现功能清单

- **纯 Rust 零外部依赖核心**：
  - 镜像/归档魔数探测（EXT4 / EROFS / F2FS / SPARSE / PAYLOAD / DAT.BR / NEW.DAT / ZIP / BOOT / SUPER）
  - Android Sparse 双向转换（`simg2img` / `img2simg`）
  - `.new.dat.br` Brotli 编解码与 `sdat2img` / `img2sdat` (v4)
  - `payload.bin` (CrAU v2) 原生解析与分区提取（REPLACE / ZERO / BZIP2 / XZ / ZSTD）
  - 回包 `fsconfig` 与 SELinux `<分区>_contexts.txt` 自动补齐（完全遵循原项目继承与末尾追加规则）
  - AVB Footer 原生读取与擦除
  - Win32 目录级大小写敏感（无管理员/开发者模式降级警告）、`\\?\` 超长路径、只读属性清理
- **外部工具链协同与安全保护**：
  - 暂存式 Super 合成（`OUT/.staging_super/` 构建 + 原子替换 + A/B 槽位去重）
  - 独立 `e2fsprogs/` 目录严格校验 EXT4，不静默切 WSL
  - OTA 扩展参数（`--add-partition` / `--disable-avb` / `--super-mode`）自动按需路由至 `wsl.exe` 扩展 `avbroot`
- **Liquid Glass WPF 桌面工作台**：工作台、镜像处理（输入 / 工作区 / Super 三段流水线）、工具链与参数、高级工具（AVB / OTA）、MCP 连接，含可展开实时日志抽屉（支持取消任务与浅 / 深色切换）

## 快速构建与实机测试

详见 [`AGENT_TEST_GUIDE.md`](AGENT_TEST_GUIDE.md) 或直接执行：

```powershell
# 一键编译、运行单元测试与实机冒烟测试
.\tests\smoke_test.ps1

# 打包绿色便携版 A.R.T-Next-Windows-amd64.zip
.\build.ps1
```
