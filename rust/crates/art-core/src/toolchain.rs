//! 工具链解析、诊断与自动补齐（含 SHA256 校验）。

use crate::task::TaskContext;
use crate::{ArtError, ArtResult};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::env;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExecutionBackend {
    NativeWindows,
    Wsl,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDiagnostic {
    pub name: String,
    pub category: String,
    pub found: bool,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolchainDiagnostics {
    pub backend: ExecutionBackend,
    pub native_bin_dir: String,
    pub e2fsprogs_dir: String,
    pub wsl_available: bool,
    pub tools: Vec<ToolDiagnostic>,
}

#[derive(Debug, Clone)]
pub struct ToolchainPaths {
    pub backend: ExecutionBackend,
    pub art_res_dir: PathBuf,
    pub native_bin_dir: PathBuf,
    pub e2fsprogs_dir: PathBuf,
    pub wsl_avbroot_bin: PathBuf,
}

impl ToolchainPaths {
    pub fn resolve(art_res_dir: &Path, configured_tools_dir: Option<&str>, configured_backend: Option<&str>) -> Self {
        let backend = match env::var("ART_BACKEND").ok().as_deref().or(configured_backend) {
            Some(v) if v.eq_ignore_ascii_case("wsl") => ExecutionBackend::Wsl,
            _ => ExecutionBackend::NativeWindows,
        };

        let native_bin_dir = env::var("ART_WINDOWS_TOOLS")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| configured_tools_dir.filter(|s| !s.trim().is_empty()).map(|s| s.to_string()))
            .map(PathBuf::from)
            .unwrap_or_else(|| art_res_dir.join("bin-win-amd64"));

        let e2fsprogs_dir = native_bin_dir.join("e2fsprogs");
        let wsl_avbroot_bin = art_res_dir.join("bin-amd64").join("avbroot");

        Self {
            backend,
            art_res_dir: art_res_dir.to_path_buf(),
            native_bin_dir,
            e2fsprogs_dir,
            wsl_avbroot_bin,
        }
    }

    pub fn resolve_builtin_key(&self, key_mode: &str) -> Option<PathBuf> {
        let filename = match key_mode.to_ascii_lowercase().as_str() {
            "rsa2048" => "testkey_rsa2048.pem",
            "rsa4096" => "testkey_rsa4096.pem",
            _ => return None,
        };
        let mut candidates = Vec::new();
        if let Some(parent) = self.art_res_dir.parent() {
            candidates.push(parent.join("assets").join("keys").join(filename));
        }
        candidates.push(self.art_res_dir.join("keys").join(filename));
        candidates.push(PathBuf::from("assets").join("keys").join(filename));
        if let Ok(exe) = env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("assets").join("keys").join(filename));
            }
        }
        candidates.into_iter().find(|p| p.is_file())
    }

    pub fn find_tool(&self, name: &str) -> Option<PathBuf> {
        let candidates = [
            self.native_bin_dir.join(name),
            self.native_bin_dir.join(format!("{name}.exe")),
            self.e2fsprogs_dir.join(name),
            self.e2fsprogs_dir.join(format!("{name}.exe")),
        ];
        candidates.into_iter().find(|p| p.is_file())
    }

    pub fn requires_wsl_extended_avbroot(ota_args: &[String]) -> bool {
        ota_args.iter().any(|arg| {
            arg == "--add-partition" || arg == "--disable-avb" || arg == "--super-mode"
        })
    }

    pub fn diagnose(&self) -> ToolchainDiagnostics {
        let checks = [
            ("avbroot", "AVB / OTA"),
            ("imgkit", "通用解包/打包 (EXT4/EROFS/F2FS/Super)"),
            ("e2fsck", "EXT4 校验 (e2fsprogs)"),
            ("resize2fs", "EXT4 缩放 (e2fsprogs)"),
            ("make_ext4fs", "EXT4 打包"),
            ("mke2fs", "EXT4 打包"),
            ("e2fsdroid", "EXT4 打包"),
            ("extract.erofs", "EROFS 解包"),
            ("mkfs.erofs", "EROFS 打包"),
            ("lpmake", "Super 合成"),
            ("lpunpack", "Super 解包"),
            ("magiskboot", "Boot 修补"),
        ];

        let tools = checks
            .iter()
            .map(|(name, cat)| {
                if let Some(p) = self.find_tool(name) {
                    ToolDiagnostic {
                        name: name.to_string(),
                        category: cat.to_string(),
                        found: true,
                        path: p.to_string_lossy().to_string(),
                    }
                } else {
                    ToolDiagnostic {
                        name: name.to_string(),
                        category: cat.to_string(),
                        found: false,
                        path: String::new(),
                    }
                }
            })
            .collect();

        let wsl_available = {
            let mut cmd = std::process::Command::new("wsl.exe");
            cmd.arg("--status");
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }
            cmd.output().map(|o| o.status.success()).unwrap_or(false)
        };

        ToolchainDiagnostics {
            backend: self.backend,
            native_bin_dir: self.native_bin_dir.to_string_lossy().to_string(),
            e2fsprogs_dir: self.e2fsprogs_dir.to_string_lossy().to_string(),
            wsl_available,
            tools,
        }
    }
}

/// 下载并校验 SHA256 后原子落盘（用于自动补齐官方 Windows x64 avbroot 等工具）。
pub async fn download_and_verify(
    url: &str,
    expected_sha256: Option<&str>,
    dest: &Path,
    ctx: &TaskContext,
) -> ArtResult<String> {
    ctx.log("INFO", format!("开始下载: {url}"));
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let resp = reqwest::Client::builder()
        .user_agent("ART-Next-Rust/2.0")
        .build()
        .map_err(|e| ArtError::Network(e.to_string()))?
        .get(url)
        .send()
        .await
        .map_err(|e| ArtError::Network(e.to_string()))?;

    if !resp.status().is_success() {
        return Err(ArtError::Network(format!("HTTP 状态异常: {}", resp.status())));
    }

    let total = resp.content_length().unwrap_or(0);
    let tmp = dest.with_extension("download.tmp");
    let mut file = File::create(&tmp)?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut stream = resp.bytes_stream();

    while let Some(chunk) = stream.next().await {
        if ctx.is_cancelled() {
            let _ = std::fs::remove_file(&tmp);
            return Err(ArtError::Cancelled);
        }
        let data = chunk.map_err(|e| ArtError::Network(e.to_string()))?;
        file.write_all(&data)?;
        hasher.update(&data);
        downloaded += data.len() as u64;
        if total > 0 {
            let pct = ((downloaded * 100) / total) as u8;
            ctx.progress(pct, format!("下载中 ({downloaded}/{total} bytes)"));
        }
    }
    file.flush()?;
    drop(file);

    let actual_sha = hex::encode(hasher.finalize());
    if let Some(exp) = expected_sha256 {
        if !exp.eq_ignore_ascii_case(&actual_sha) {
            let _ = std::fs::remove_file(&tmp);
            return Err(ArtError::Network(format!(
                "SHA256 校验失败: 期望 {exp}，实际 {actual_sha}"
            )));
        }
    }

    let _ = art_fs_win::clear_readonly_and_remove(dest);
    std::fs::rename(&tmp, dest)?;
    Ok(actual_sha)
}
