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

/// 生成 `avbroot avb pack` 所需的默认 AVB TOML 描述（支持 HashTree + 可选 FEC 或 Boot Hash）。
fn build_default_avb_toml(
    partition_name: &str,
    raw_size: u64,
    algorithm_type: &str,
    generate_fec: bool,
) -> String {
    let is_hash_only = matches!(
        partition_name.to_ascii_lowercase().as_str(),
        "boot" | "init_boot" | "vendor_boot" | "recovery" | "dtbo" | "vendor_kernel_boot"
    );
    let header_reserved = "00".repeat(80);
    let footer_reserved = "00".repeat(28);
    let desc_block = if is_hash_only {
        format!(
            "[[header.descriptors]]\n\
             type = \"Hash\"\n\
             image_size = {raw_size}\n\
             hash_algorithm = \"sha256\"\n\
             partition_name = \"{partition_name}\"\n\
             salt = \"\"\n\
             root_digest = \"\"\n\
             flags = 0\n\
             reserved = \"{desc_reserved}\"\n",
            desc_reserved = "00".repeat(60)
        )
    } else {
        let fec_roots = if generate_fec { 2 } else { 0 };
        format!(
            "[[header.descriptors]]\n\
             type = \"HashTree\"\n\
             dm_verity_version = 1\n\
             image_size = {raw_size}\n\
             tree_offset = {raw_size}\n\
             tree_size = 0\n\
             data_block_size = 4096\n\
             hash_block_size = 4096\n\
             fec_num_roots = {fec_roots}\n\
             fec_offset = {raw_size}\n\
             fec_size = 0\n\
             hash_algorithm = \"sha256\"\n\
             partition_name = \"{partition_name}\"\n\
             salt = \"\"\n\
             root_digest = \"\"\n\
             flags = 0\n\
             reserved = \"{desc_reserved}\"\n",
            desc_reserved = "00".repeat(60)
        )
    };

    format!(
        "image_size = {raw_size}\n\n\
         [header]\n\
         required_libavb_version_major = 1\n\
         required_libavb_version_minor = 0\n\
         algorithm_type = \"{algorithm_type}\"\n\
         hash = \"\"\n\
         signature = \"\"\n\
         public_key = \"\"\n\
         public_key_metadata = \"\"\n\
         rollback_index = 0\n\
         flags = 0\n\
         rollback_index_location = 0\n\
         release_string = \"avbtool 1.3.0\"\n\
         reserved = \"{header_reserved}\"\n\n\
         {desc_block}\n\
         [footer]\n\
         version_major = 1\n\
         version_minor = 0\n\
         original_image_size = {raw_size}\n\
         vbmeta_offset = 0\n\
         vbmeta_size = 0\n\
         reserved = \"{footer_reserved}\"\n"
    )
}

/// 通过 Windows 原生 `avbroot avb pack` 对镜像执行 AVB 哈希树/哈希签名与可选 FEC 生成。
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
        .ok_or_else(|| ArtError::Toolchain("未找到 avbroot.exe，请在工具链页配置工具目录".into()))?;

    let key_path = if req.key_mode.eq_ignore_ascii_case("custom") {
        let p = std::path::PathBuf::from(req.custom_pem_path.trim());
        if !p.is_file() {
            return Err(ArtError::InvalidProject(format!(
                "自定义 AVB 密钥不存在: {}",
                req.custom_pem_path
            )));
        }
        p
    } else {
        toolchain
            .resolve_builtin_key(&req.key_mode)
            .ok_or_else(|| {
                ArtError::Toolchain(format!(
                    "未找到内置密钥 {}（请检查 assets/keys/testkey_{}.pem）",
                    req.key_mode,
                    req.key_mode.to_ascii_lowercase()
                ))
            })?
    };

    let algorithm_type = match req.key_mode.to_ascii_lowercase().as_str() {
        "rsa2048" => "Sha256Rsa2048",
        _ => "Sha256Rsa4096",
    };

    let tmp_dir = std::env::temp_dir().join(format!(
        "art_avb_sign_{}_{}",
        std::process::id(),
        req.partition_name
    ));
    let _ = art_fs_win::clear_readonly_and_remove(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir)?;

    let toml_path = tmp_dir.join("avb.toml");
    let raw_path = tmp_dir.join("raw.img");
    let signed_out = tmp_dir.join("signed.img");
    let effective_key_path = ensure_pkcs8_pem(&key_path, &tmp_dir)?;

    let existing_footer = inspect_avb_footer(img)?;
    let input_raw_for_pack = if existing_footer.has_footer {
        ctx.progress(15, "检测到已有 AVB Footer，正在解包元数据以保留原始描述符");
        let unpack_args = vec![
            "avb".to_string(),
            "unpack".to_string(),
            "--input".to_string(),
            req.image_path.clone(),
            "--output-info".to_string(),
            toml_path.to_string_lossy().to_string(),
            "--output-raw".to_string(),
            raw_path.to_string_lossy().to_string(),
            "-q".to_string(),
        ];
        run_command_streaming(&avbroot, &unpack_args, None, ctx).await?;
        // 更新 algorithm_type 以便 avbroot 使用目标密钥签名
        if let Ok(text) = std::fs::read_to_string(&toml_path) {
            let updated: String = text
                .lines()
                .map(|line| {
                    if line.trim_start().starts_with("algorithm_type") {
                        format!("algorithm_type = \"{algorithm_type}\"")
                    } else {
                        line.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
                + "\n";
            let _ = std::fs::write(&toml_path, updated);
        }
        raw_path.clone()
    } else {
        let raw_size = img.metadata()?.len();
        let toml = build_default_avb_toml(&req.partition_name, raw_size, algorithm_type, req.generate_fec);
        std::fs::write(&toml_path, toml)?;
        img.to_path_buf()
    };

    let mut args = vec![
        "avb".to_string(),
        "pack".to_string(),
        "--input-info".to_string(),
        toml_path.to_string_lossy().to_string(),
        "--input-raw".to_string(),
        input_raw_for_pack.to_string_lossy().to_string(),
        "--output".to_string(),
        signed_out.to_string_lossy().to_string(),
        "--key".to_string(),
        effective_key_path.to_string_lossy().to_string(),
        "--force".to_string(),
        "-q".to_string(),
    ];
    if req.auto_size {
        args.push("--recompute-size".to_string());
    }

    ctx.progress(35, "调用 avbroot 执行 AVB 签名");
    let run_res = run_command_streaming(&avbroot, &args, None, ctx).await;
    if let Err(e) = run_res {
        let _ = art_fs_win::clear_readonly_and_remove(&tmp_dir);
        return Err(e);
    }

    ctx.progress(90, "替换目标镜像并校验 AVB Footer");
    std::fs::copy(&signed_out, img)?;
    let _ = art_fs_win::clear_readonly_and_remove(&tmp_dir);

    let verified = inspect_avb_footer(img)?;
    if !verified.has_footer {
        return Err(ArtError::Toolchain("AVB 签名后未检测到有效 AVB Footer".into()));
    }
    let final_size = img.metadata()?.len();
    ctx.progress(100, "AVB 签名完成");
    Ok(format!(
        "已完成 {} 的 AVB 签名（原始大小 {} bytes，签名后 {} bytes，vbmeta {} bytes）",
        req.partition_name, verified.original_image_size, final_size, verified.vbmeta_size
    ))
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

/// 若输入的 PEM 为传统 PKCS#1 (`BEGIN RSA PRIVATE KEY`)，则在临时目录无损封装为 PKCS#8 (`BEGIN PRIVATE KEY`)，
/// 以兼容 `avbroot` 对 PKCS#8 私钥的要求；若已是 PKCS#8 则直接原路径返回。
fn ensure_pkcs8_pem(key_path: &Path, tmp_dir: &Path) -> ArtResult<std::path::PathBuf> {
    let pem = std::fs::read_to_string(key_path)?;
    if !pem.contains("-----BEGIN RSA PRIVATE KEY-----") {
        return Ok(key_path.to_path_buf());
    }
    let pkcs8_pem = convert_pkcs1_pem_to_pkcs8(&pem)?;
    let out = tmp_dir.join("signing_key_pkcs8.pem");
    std::fs::write(&out, pkcs8_pem)?;
    Ok(out)
}

fn convert_pkcs1_pem_to_pkcs8(pem: &str) -> ArtResult<String> {
    let mut b64 = String::new();
    let mut in_block = false;
    for line in pem.lines() {
        let t = line.trim();
        if t == "-----BEGIN RSA PRIVATE KEY-----" {
            in_block = true;
            continue;
        }
        if t == "-----END RSA PRIVATE KEY-----" {
            break;
        }
        if in_block {
            b64.push_str(t);
        }
    }
    let pkcs1_der = b64_decode(&b64)
        .ok_or_else(|| ArtError::InvalidProject("无效的 PKCS#1 PEM Base64 数据".into()))?;
    if pkcs1_der.is_empty() {
        return Err(ArtError::InvalidProject("PKCS#1 PEM 内容为空".into()));
    }

    // PKCS#8 PrivateKeyInfo ::= SEQUENCE { version(0), rsaEncryption AlgorithmIdentifier, OCTET STRING(pkcs1_der) }
    let mut inner = Vec::with_capacity(pkcs1_der.len() + 32);
    // INTEGER 0 (version)
    inner.extend_from_slice(&[0x02, 0x01, 0x00]);
    // AlgorithmIdentifier: SEQUENCE { OID 1.2.840.113549.1.1.1 (rsaEncryption), NULL }
    inner.extend_from_slice(&[
        0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00,
    ]);
    // OCTET STRING wrapping pkcs1_der
    inner.push(0x04);
    push_der_len(&mut inner, pkcs1_der.len());
    inner.extend_from_slice(&pkcs1_der);

    let mut pkcs8_der = Vec::with_capacity(inner.len() + 8);
    pkcs8_der.push(0x30);
    push_der_len(&mut pkcs8_der, inner.len());
    pkcs8_der.extend_from_slice(&inner);

    let encoded = b64_encode(&pkcs8_der);
    let mut out = String::from("-----BEGIN PRIVATE KEY-----\n");
    for chunk in encoded.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push('\n');
    }
    out.push_str("-----END PRIVATE KEY-----\n");
    Ok(out)
}

fn push_der_len(buf: &mut Vec<u8>, len: usize) {
    if len < 0x80 {
        buf.push(len as u8);
    } else if len <= 0xff {
        buf.push(0x81);
        buf.push(len as u8);
    } else if len <= 0xffff {
        buf.push(0x82);
        buf.push((len >> 8) as u8);
        buf.push((len & 0xff) as u8);
    } else {
        buf.push(0x83);
        buf.push((len >> 16) as u8);
        buf.push(((len >> 8) & 0xff) as u8);
        buf.push((len & 0xff) as u8);
    }
}

fn b64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 0x3f) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 0x3f) as usize] as char } else { '=' });
    }
    out
}

fn b64_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = [0u8; 4];
    let mut idx = 0usize;
    let mut pad = 0usize;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                pad += 1;
                0
            }
            _ => return None,
        };
        buf[idx] = v;
        idx += 1;
        if idx == 4 {
            let n = ((buf[0] as u32) << 18)
                | ((buf[1] as u32) << 12)
                | ((buf[2] as u32) << 6)
                | (buf[3] as u32);
            out.push(((n >> 16) & 0xff) as u8);
            if pad < 2 {
                out.push(((n >> 8) & 0xff) as u8);
            }
            if pad == 0 {
                out.push((n & 0xff) as u8);
            }
            idx = 0;
            pad = 0;
        }
    }
    if idx != 0 {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkcs1_to_pkcs8_roundtrip_structure() {
        let fake_pkcs1 = vec![0x30u8, 0x06, 0x02, 0x01, 0x00, 0x02, 0x01, 0x01];
        let pem = format!(
            "-----BEGIN RSA PRIVATE KEY-----\n{}\n-----END RSA PRIVATE KEY-----\n",
            b64_encode(&fake_pkcs1)
        );
        let pkcs8 = convert_pkcs1_pem_to_pkcs8(&pem).expect("convert ok");
        assert!(pkcs8.starts_with("-----BEGIN PRIVATE KEY-----\n"));
        assert!(pkcs8.ends_with("-----END PRIVATE KEY-----\n"));
        let body: String = pkcs8
            .lines()
            .filter(|l| !l.starts_with("-----"))
            .collect();
        let der = b64_decode(&body).expect("valid b64");
        assert_eq!(der[0], 0x30); // SEQUENCE
        assert!(der.ends_with(&fake_pkcs1));
    }

    #[test]
    fn auto_partition_size_is_4k_aligned() {
        let sz = calculate_auto_partition_size(10_000_000, true);
        assert_eq!(sz % 4096, 0);
        assert!(sz > 10_000_000);
    }
}
