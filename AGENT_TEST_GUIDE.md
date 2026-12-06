# Windows 实机测试指南（面向自动化测试 Agent）

本指南用于引导 Windows 实机 Agent 自动完成编译、单元测试、FFI 绑定校验、冒烟测试与打包验收。

## 1. 环境前置检查

```powershell
rustc --version      # 需 >= 1.78 (x86_64-pc-windows-msvc)
cargo --version
dotnet --version     # 需 >= 8.0
```

## 2. 一键全自动验证（推荐）

直接运行内置冒烟脚本：

```powershell
powershell -ExecutionPolicy Bypass -File .\tests\smoke_test.ps1
```

该脚本将依次验证：
1. `cargo test --workspace`（覆盖 `art-fs-win` 冲突检测/WSL 路径转换与 `art-core` Sparse 往返编解码）。
2. `cargo build --workspace --release`（编译 `art_core.dll`、`art-cli.exe`、`art-mcp.exe`，并触发 `csbindgen` 刷新 `NativeMethods.g.cs`）。
3. 使用 `art-cli.exe` 在临时目录创建 `DNA_SmokeTest` 工程、生成测试镜像、执行 `img2simg` -> `simg2img` 字节级一致性比对、以及 `autofill-meta` 校验。
4. 向 `art-mcp.exe` 发送标准 JSON-RPC `initialize` 与 `tools/list` 请求，验证 MCP stdio 管道响应正常。
5. 执行 `dotnet build dotnet\Art.Next.sln -c Release` 验证 C# WPF（Liquid Glass）解决方案零报错编译。

## 3. 完整绿色便携包构建

```powershell
powershell -ExecutionPolicy Bypass -File .\build.ps1
```

产物位于 `dist\A.R.T-Next-Windows-amd64\art.exe` 与 `dist\A.R.T-Next-Windows-amd64.zip`。
若需测试完整解包/回包/Super/AVB 链路，请将原仓库的 `art-res\bin-win-amd64\`（含 `e2fsprogs\`、`lpmake.exe`、`lpunpack.exe`、`mkfs.erofs.exe`、`extract.erofs.exe`、`avbroot.exe` 等）复制到 `dist\A.R.T-Next-Windows-amd64\art-res\bin-win-amd64\`。
