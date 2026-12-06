//! AVB Footer 原生解析/擦除 + AVB 签名与 OTA 修补调度（支持内置/自定义密钥、FEC、按需 WSL 扩展 avbroot）。

use crate::runner::run_command_streaming;
use crate::task::TaskContext;
use crate::toolchain::ToolchainPaths;
use crate::{ArtError, ArtResult};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const AVB_FOOTER_MAGIC: &[u8; 4] = b"AVBf";
const AVB_FOOTER_SIZE: u64 = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AvbFooterInfo {
    pub has_footer: bool,
    pub version_major: u32,
    pub version_minor: u32,
    pub original_image_size: u64,
    pub vbmeta_offset: u64,
    pub vbmeta_size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AvbSignRequest {
    pub image_path: String,
    pub partition_name: String,
    pub key_mode: String, // "none" | "rsa2048" | "rsa4096" | "custom"
    pub custom_pem_path: String,
    pub generate_fec: bool,
    pub auto_size: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OtaPatchRequest {
    pub input_ota_zip: String,
    pub output_ota_zip: String,
    pub key_avb_path: String,
    pub key_ota_path: String,
    pub cert_ota_path: String,
    pub extra_args: Vec<String>,
}

/// 纯 Rust 读取镜像末尾 64 字节 AVB Footer。
pub fn inspect_avb_footer(image_path: &Path) -> ArtResult<AvbFooterInfo> {
    let mut f = File::open(image_path)?;
    let len = f.metadata()?.len();
    if len < AVB_FOOTER_SIZE {
        return Ok(AvbFooterInfo {
            has_footer: false,
            version_major: 0,
            version_minor: 0,
            original_image_size: len,
            vbmeta_offset: 0,
            vbmeta_size: 0,
        });
    }
    f.seek(SeekFrom::End(-(AVB_FOOTER_SIZE as i64)))?;
    let mut buf = [0u8; 64];
    f.read_exact(&mut buf)?;
    if &buf[0..4] != AVB_FOOTER_MAGIC {
        return Ok(AvbFooterInfo {
            has_footer: false,
            version_major: 0,
            version_minor: 0,
            original_image_size: len,
            vbmeta_offset: 0,
            vbmeta_size: 0,
        });
    }
    Ok(AvbFooterInfo {
        has_footer: true,
        version_major: u32::from_be_bytes(buf[4..8].try_into().unwrap()),
        version_minor: u32::from_be_bytes(buf[8..12].try_into().unwrap()),
        original_image_size: u64::from_be_bytes(buf[12..20].try_into().unwrap()),
        vbmeta_offset: u64::from_be_bytes(buf[20..28].try_into().unwrap()),
        vbmeta_size: u64::from_be_bytes(buf[28..36].try_into().unwrap()),
    })
}

/// 纯 Rust 去除 AVB Footer（截断回 original_image_size）。
pub fn erase_avb_footer(image_path: &Path) -> ArtResult<u64> {
    let info = inspect_avb_footer(image_path)?;
    if !info.has_footer {
        return Ok(info.original_image_size);
    }
    let f = OpenOptions::new().write(true).open(image_path)?;
    f.set_len(info.original_image_size)?;
    Ok(info.original_image_size)
}

/// 计算 AVB 哈希树 + FEC + Footer 所需的自动分区大小（4KB 对齐）。
pub fn calculate_auto_partition_size(logical_size: u64, with_fec: bool) -> u64 {
    let aligned = logical_size.div_ceil(4096) * 4096;
    let hashtree_overhead = (aligned / 128).max(65536);
    let fec_overhead = if with_fec { (aligned / 128).max(65536) } else { 0 };
    let total = aligned + hashtree_overhead + fec_overhead + 131_072;
    total.div_ceil(4096) * 4096
}

/// 通过 Windows 原生 `avbroot` 对镜像执行 AVB 哈希树签名与可选 FEC 生成。
pub async fn sign_image_avb(
    req: &AvbSignRequest,
    toolchain: &ToolchainPaths,
    ctx: &TaskContext,
) -> ArtResult<String> {
    let img = Path::new(&req.image_path);
    if !img.is_file() {
        return Err(ArtError::InvalidProject(format!("镜像不存在: {}", req.image_path)));
    }
    if req.key_mode.eq_ignore_ascii_case("none") {
        let new_len = erase_avb_footer(img)?;
        return Ok(format!("已选择无签名，已清理 AVB Footer，当前大小 {new_len} bytes"));
    }

    let avbroot = toolchain
        .find_tool("avbroot")
        .ok_or_else(|| ArtError::Toolchain("未找到 avbroot.exe，请在工具链页自动补齐".into()))?;

    let logical_size = img.metadata()?.len();
    let part_size = if req.auto_size {
        calculate_auto_partition_size(logical_size, req.generate_fec)
    } else {
        logical_size
    };

    let mut args = vec![
        "avb".to_string(),
        "pack".to_string(),
        "--input".to_string(),
        req.image_path.clone(),
        "--partition-name".to_string(),
        req.partition_name.clone(),
        "--partition-size".to_string(),
        part_size.to_string(),
    ];
    if !req.custom_pem_path.trim().is_empty() && req.key_mode == "custom" {
        args.push("--key".to_string());
        args.push(req.custom_pem_path.clone());
    }
    if !req.generate_fec {
        args.push("--do-not-generate-fec".to_string());
    }

    ctx.progress(25, "调用 avbroot 执行 AVB 签名");
    run_command_streaming(&avbroot, &args, None, ctx).await?;
    ctx.progress(100, "AVB 签名完成");
    Ok(format!("已完成 {} 的 AVB 签名（目标大小 {} bytes）", req.partition_name, part_size))
}

/// OTA 修补：普通参数走 Windows 原生 avbroot；含 `--add-partition`/`--disable-avb`/`--super-mode` 自动按需走 `wsl.exe` 扩展版。
pub async fn patch_ota(
    req: &OtaPatchRequest,
    toolchain: &ToolchainPaths,
    ctx: &TaskContext,
) -> ArtResult<String> {
    let needs_wsl = ToolchainPaths::requires_wsl_extended_avbroot(&req.extra_args);
    let mut args = vec![
        "ota".to_string(),
        "patch".to_string(),
        "--input".to_string(),
        if needs_wsl {
            art_fs_win::windows_path_to_wsl(Path::new(&req.input_ota_zip))
        } else {
            req.input_ota_zip.clone()
        },
        "--output".to_string(),
        if needs_wsl {
            art_fs_win::windows_path_to_wsl(Path::new(&req.output_ota_zip))
        } else {
            req.output_ota_zip.clone()
        },
    ];
    if !req.key_avb_path.is_empty() {
        args.push("--key-avb".to_string());
        args.push(if needs_wsl {
            art_fs_win::windows_path_to_wsl(Path::new(&req.key_avb_path))
        } else {
            req.key_avb_path.clone()
        });
    }
    if !req.key_ota_path.is_empty() {
        args.push("--key-ota".to_string());
        args.push(if needs_wsl {
            art_fs_win::windows_path_to_wsl(Path::new(&req.key_ota_path))
        } else {
            req.key_ota_path.clone()
        });
    }
    if !req.cert_ota_path.is_empty() {
        args.push("--cert-ota".to_string());
        args.push(if needs_wsl {
            art_fs_win::windows_path_to_wsl(Path::new(&req.cert_ota_path))
        } else {
            req.cert_ota_path.clone()
        });
    }
    args.extend(req.extra_args.clone());

    if needs_wsl {
        ctx.log("INFO", "检测到 OTA 扩展参数，按需通过 wsl.exe 调用兼容 avbroot");
        let wsl_bin = art_fs_win::windows_path_to_wsl(&toolchain.wsl_avbroot_bin);
        let mut wsl_args = vec!["--".to_string(), wsl_bin];
        wsl_args.extend(args);
        run_command_streaming(Path::new("wsl.exe"), &wsl_args, None, ctx).await?;
    } else {
        let avbroot = toolchain
            .find_tool("avbroot")
            .ok_or_else(|| ArtError::Toolchain("未找到 Windows 原生 avbroot.exe".into()))?;
        run_command_streaming(&avbroot, &args, None, ctx).await?;
    }
    Ok(format!("OTA 修补完成: {}", req.output_ota_zip))
}
