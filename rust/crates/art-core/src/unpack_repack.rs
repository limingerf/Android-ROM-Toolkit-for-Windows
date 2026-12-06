//! 完整的导入、解包与回包流水线：
//! 支持 ROM ZIP / payload.bin / super.img / .new.dat.br / .new.dat / SPARSE / EXT4 / EROFS / F2FS / BOOT。

use crate::avb::{sign_image_avb, AvbSignRequest};
use crate::dat::{compress_brotli, decompress_brotli, img_to_sdat, sdat_to_img};
use crate::detect::{detect_format, ImageFormat};
use crate::metadata::autofill_partition_metadata;
use crate::payload::extract_payload;
use crate::project::{PartitionMetaInfo, ProjectLayout};
use crate::runner::run_command_streaming;
use crate::sparse::{raw_to_sparse, sparse_to_raw};
use crate::task::TaskContext;
use crate::toolchain::ToolchainPaths;
use crate::{ArtError, ArtResult};
use art_fs_win::{clear_readonly_and_remove, try_enable_case_sensitive, CaseSensitiveOutcome};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use zip::ZipArchive;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepackOptions {
    pub project_root: String,
    pub partition: String,
    pub fs_type: String,         // "EXT4" | "EROFS" | "F2FS" | "BOOT"
    pub output_format: String,   // "raw" | "sparse" | "dat" | "dat.br"
    pub erofs_compression: String, // "lz4hc" | "zstd" | "none"
    pub brotli_level: u32,
    pub avb_key_mode: String,    // "none" | "rsa2048" | "rsa4096" | "custom"
    pub custom_pem_path: String,
    pub generate_fec: bool,
}

/// 将外部文件安全复制到 `INPUT/`（保留源文件，不破坏已有输入）。
pub fn import_to_input(project_root: &Path, src_file: &Path, ctx: &TaskContext) -> ArtResult<PathBuf> {
    let layout = ProjectLayout::from_root(project_root);
    layout.ensure_dirs()?;
    let file_name = src_file
        .file_name()
        .ok_or_else(|| ArtError::InvalidProject("无效的源文件路径".into()))?;
    let dst = layout.input_dir.join(file_name);
    if dst.exists() {
        clear_readonly_and_remove(&dst)?;
    }
    ctx.progress(10, format!("正在导入 {}", file_name.to_string_lossy()));
    fs::copy(src_file, &dst)?;
    ctx.progress(100, "导入完成");
    Ok(dst)
}

/// 自动识别 `INPUT/` 内目标文件格式并解包至 `WORKSPACE/`。
pub async fn unpack_input_file(
    project_root: &Path,
    input_file: &Path,
    toolchain: &ToolchainPaths,
    ctx: &TaskContext,
) -> ArtResult<String> {
    let layout = ProjectLayout::from_root(project_root);
    layout.ensure_dirs()?;

    let fmt = detect_format(input_file);
    let stem = input_file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("partition")
        .trim_end_matches(".new.dat")
        .trim_end_matches(".new")
        .to_string();

    ctx.log("INFO", format!("识别输入格式: {} ({})", input_file.display(), fmt.label()));

    match fmt {
        ImageFormat::ZipRom => {
            let tmp_dir = layout.workspace_dir.join(".tmp_zip");
            let _ = clear_readonly_and_remove(&tmp_dir);
            fs::create_dir_all(&tmp_dir)?;
            let mut archive = ZipArchive::new(File::open(input_file)?)?;
            let total = archive.len().max(1);
            let mut found_payload = None;
            for i in 0..archive.len() {
                if ctx.is_cancelled() {
                    return Err(ArtError::Cancelled);
                }
                let mut entry = archive.by_index(i)?;
                let Some(enclosed) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
                    continue;
                };
                let out_path = tmp_dir.join(&enclosed);
                if entry.is_dir() {
                    fs::create_dir_all(&out_path)?;
                } else {
                    if let Some(parent) = out_path.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    let mut out_f = File::create(&out_path)?;
                    io::copy(&mut entry, &mut out_f)?;
                    if enclosed.file_name().and_then(|n| n.to_str()) == Some("payload.bin") {
                        found_payload = Some(out_path);
                    }
                }
                let pct = (((i + 1) * 60) / total) as u8;
                ctx.progress(pct, format!("解压 ROM ZIP ({}/{})", i + 1, total));
            }
            if let Some(payload) = found_payload {
                ctx.log("INFO", "在 ZIP 中发现 payload.bin，开始提取分区镜像");
                let extracted = extract_payload(&payload, &layout.workspace_dir.join(".extracted_imgs"), None, ctx)?;
                return Ok(format!("已从 ROM ZIP 提取 payload.bin，共 {} 个分区", extracted.len()));
            }
            Ok(format!("ROM ZIP 已解压至 {}", tmp_dir.display()))
        }
        ImageFormat::PayloadBin => {
            let out_imgs = layout.workspace_dir.join(".extracted_imgs");
            let extracted = extract_payload(input_file, &out_imgs, None, ctx)?;
            Ok(format!("已提取 payload.bin，共 {} 个分区至 {}", extracted.len(), out_imgs.display()))
        }
        ImageFormat::BrotliDat => {
            let dat_out = layout.workspace_dir.join(format!(".{stem}.new.dat"));
            decompress_brotli(input_file, &dat_out, ctx)?;
            let transfer_list = input_file
                .parent()
                .unwrap_or(&layout.input_dir)
                .join(format!("{stem}.transfer.list"));
            if transfer_list.is_file() {
                let raw_img = layout.workspace_dir.join(format!(".{stem}.raw.img"));
                sdat_to_img(&transfer_list, &dat_out, &raw_img, ctx)?;
                return unpack_raw_image(&layout, &raw_img, &stem, toolchain, ctx).await;
            }
            Ok(format!("已解压 Brotli 至 {}（未找到对应 transfer.list）", dat_out.display()))
        }
        ImageFormat::DatTransfer => {
            let transfer_list = input_file
                .parent()
                .unwrap_or(&layout.input_dir)
                .join(format!("{stem}.transfer.list"));
            if !transfer_list.is_file() {
                return Err(ArtError::InvalidProject(format!(
                    "缺少对应的 {}",
                    transfer_list.display()
                )));
            }
            let raw_img = layout.workspace_dir.join(format!(".{stem}.raw.img"));
            sdat_to_img(&transfer_list, input_file, &raw_img, ctx)?;
            unpack_raw_image(&layout, &raw_img, &stem, toolchain, ctx).await
        }
        ImageFormat::AndroidSparse => {
            let raw_img = layout.workspace_dir.join(format!(".{stem}.raw.img"));
            sparse_to_raw(input_file, &raw_img, ctx)?;
            unpack_raw_image(&layout, &raw_img, &stem, toolchain, ctx).await
        }
        ImageFormat::SuperImg => {
            let lpunpack = toolchain
                .find_tool("lpunpack")
                .ok_or_else(|| ArtError::Toolchain("未找到 lpunpack.exe".into()))?;
            let out_dir = layout.workspace_dir.join(".super_parts");
            fs::create_dir_all(&out_dir)?;
            let args = vec![
                input_file.to_string_lossy().to_string(),
                out_dir.to_string_lossy().to_string(),
            ];
            run_command_streaming(&lpunpack, &args, None, ctx).await?;
            Ok(format!("Super 镜像已解包至 {}", out_dir.display()))
        }
        _ => unpack_raw_image(&layout, input_file, &stem, toolchain, ctx).await,
    }
}

async fn unpack_raw_image(
    layout: &ProjectLayout,
    raw_img: &Path,
    partition: &str,
    toolchain: &ToolchainPaths,
    ctx: &TaskContext,
) -> ArtResult<String> {
    let fmt = detect_format(raw_img);
    let target_dir = layout.workspace_dir.join(partition);
    let _ = clear_readonly_and_remove(&target_dir);
    fs::create_dir_all(&target_dir)?;

    if let CaseSensitiveOutcome::WarnSkipped(msg) = try_enable_case_sensitive(&target_dir) {
        ctx.log("WARN", msg);
    }

    let meta = PartitionMetaInfo {
        partition: partition.to_string(),
        fs_type: fmt.label().to_string(),
        original_size_bytes: raw_img.metadata()?.len(),
        mount_point: format!("/{partition}"),
    };
    fs::write(
        layout.config_dir.join(format!("{partition}_info.json")),
        serde_json::to_string_pretty(&meta)?,
    )?;

    match fmt {
        ImageFormat::Erofs => {
            let tool = toolchain
                .find_tool("extract.erofs")
                .ok_or_else(|| ArtError::Toolchain("未找到 extract.erofs.exe".into()))?;
            let args = vec![
                "-i".to_string(),
                raw_img.to_string_lossy().to_string(),
                "-x".to_string(),
                "-o".to_string(),
                layout.workspace_dir.to_string_lossy().to_string(),
            ];
            run_command_streaming(&tool, &args, None, ctx).await?;
        }
        ImageFormat::BootImg => {
            let tool = toolchain
                .find_tool("magiskboot")
                .ok_or_else(|| ArtError::Toolchain("未找到 magiskboot.exe".into()))?;
            let args = vec!["unpack".to_string(), raw_img.to_string_lossy().to_string()];
            run_command_streaming(&tool, &args, Some(&target_dir), ctx).await?;
        }
        ImageFormat::Ext4 => {
            if let Some(tool) = toolchain.find_tool("imgextractor").or_else(|| toolchain.find_tool("7z")) {
                let args = vec![
                    raw_img.to_string_lossy().to_string(),
                    target_dir.to_string_lossy().to_string(),
                ];
                run_command_streaming(&tool, &args, None, ctx).await?;
            } else {
                return Err(ArtError::Toolchain(
                    "未找到 EXT4 解包工具（imgextractor.exe / 7z.exe），请在工具链页配置目录".into(),
                ));
            }
        }
        _ => {
            return Err(ArtError::InvalidFormat(format!(
                "暂不支持直接解包此镜像格式: {}",
                fmt.label()
            )));
        }
    }

    let rep = autofill_partition_metadata(&layout.workspace_dir, &layout.config_dir, partition)?;
    Ok(format!(
        "分区 {partition} ({}) 解包完成（自动补齐 fsconfig {} 条，contexts {} 条）",
        fmt.label(),
        rep.added_fsconfig,
        rep.added_contexts
    ))
}

/// 分区回包完整流水线：自动补齐 Metadata -> 构建文件系统 -> EXT4 严格校验 -> 可选 Sparse/DAT/DAT.BR 转换 -> 可选 AVB 签名。
pub async fn repack_partition(
    opts: &RepackOptions,
    toolchain: &ToolchainPaths,
    ctx: &TaskContext,
) -> ArtResult<PathBuf> {
    let layout = ProjectLayout::from_root(&opts.project_root);
    layout.ensure_dirs()?;

    ctx.progress(10, "自动补齐 fsconfig 与 SELinux contexts");
    let rep = autofill_partition_metadata(&layout.workspace_dir, &layout.config_dir, &opts.partition)?;
    ctx.log(
        "INFO",
        format!(
            "Metadata 补齐：fsconfig +{}，contexts +{}",
            rep.added_fsconfig, rep.added_contexts
        ),
    );

    let part_dir = layout.workspace_dir.join(&opts.partition);
    let fsconfig = layout.config_dir.join(format!("{}_fsconfig.txt", opts.partition));
    let contexts = layout.config_dir.join(format!("{}_contexts.txt", opts.partition));
    let raw_out = layout.out_dir.join(format!("{}.img", opts.partition));
    if raw_out.exists() {
        clear_readonly_and_remove(&raw_out)?;
    }

    ctx.progress(30, format!("正在打包 {} ({})", opts.partition, opts.fs_type));
    match opts.fs_type.to_ascii_uppercase().as_str() {
        "EROFS" => {
            let tool = toolchain
                .find_tool("mkfs.erofs")
                .ok_or_else(|| ArtError::Toolchain("未找到 mkfs.erofs.exe".into()))?;
            let mut args = Vec::new();
            if !opts.erofs_compression.is_empty() && opts.erofs_compression != "none" {
                args.push(format!("-z{}", opts.erofs_compression));
            }
            args.extend([
                "--mount-point".to_string(),
                format!("/{}", opts.partition),
                "--fs-config-file".to_string(),
                fsconfig.to_string_lossy().to_string(),
                "--file-contexts".to_string(),
                contexts.to_string_lossy().to_string(),
                raw_out.to_string_lossy().to_string(),
                part_dir.to_string_lossy().to_string(),
            ]);
            run_command_streaming(&tool, &args, None, ctx).await?;
        }
        "EXT4" => {
            let tool = toolchain
                .find_tool("make_ext4fs")
                .ok_or_else(|| ArtError::Toolchain("未找到 make_ext4fs.exe".into()))?;
            let info_path = layout.config_dir.join(format!("{}_info.json", opts.partition));
            let target_size = fs::read_to_string(&info_path)
                .ok()
                .and_then(|s| serde_json::from_str::<PartitionMetaInfo>(&s).ok())
                .map(|m| m.original_size_bytes)
                .filter(|&sz| sz > 0)
                .unwrap_or(512 * 1024 * 1024);

            let args = vec![
                "-l".to_string(),
                target_size.to_string(),
                "-a".to_string(),
                opts.partition.clone(),
                "-C".to_string(),
                fsconfig.to_string_lossy().to_string(),
                "-S".to_string(),
                contexts.to_string_lossy().to_string(),
                raw_out.to_string_lossy().to_string(),
                part_dir.to_string_lossy().to_string(),
            ];
            run_command_streaming(&tool, &args, None, ctx).await?;

            // 严格使用独立 e2fsprogs 子目录的 e2fsck 校验，不静默回退 WSL
            if let Some(e2fsck) = toolchain.find_tool("e2fsck") {
                ctx.progress(65, "执行 e2fsck 镜像校验");
                let check_args = vec!["-yf".to_string(), raw_out.to_string_lossy().to_string()];
                run_command_streaming(&e2fsck, &check_args, None, ctx).await?;
            }
        }
        "BOOT" => {
            let tool = toolchain
                .find_tool("magiskboot")
                .ok_or_else(|| ArtError::Toolchain("未找到 magiskboot.exe".into()))?;
            let args = vec!["repack".to_string(), raw_out.to_string_lossy().to_string()];
            run_command_streaming(&tool, &args, Some(&part_dir), ctx).await?;
        }
        other => {
            return Err(ArtError::InvalidFormat(format!("不支持的回包文件系统类型: {other}")));
        }
    }

    // 可选 AVB 签名
    if !opts.avb_key_mode.eq_ignore_ascii_case("none") && !opts.avb_key_mode.is_empty() {
        ctx.progress(78, "执行 AVB 签名");
        let sign_req = AvbSignRequest {
            image_path: raw_out.to_string_lossy().to_string(),
            partition_name: opts.partition.clone(),
            key_mode: opts.avb_key_mode.clone(),
            custom_pem_path: opts.custom_pem_path.clone(),
            generate_fec: opts.generate_fec,
            auto_size: true,
        };
        let _ = sign_image_avb(&sign_req, toolchain, ctx).await?;
    }

    // 输出格式后处理
    let final_path = match opts.output_format.to_ascii_lowercase().as_str() {
        "sparse" => {
            ctx.progress(88, "转换为 Android Sparse 格式");
            let sparse_out = layout.out_dir.join(format!("{}_sparse.img", opts.partition));
            raw_to_sparse(&raw_out, &sparse_out, 4096, ctx)?;
            sparse_out
        }
        "dat" => {
            ctx.progress(88, "转换为 NEW.DAT 格式");
            let (_, dat_path) = img_to_sdat(&raw_out, &layout.out_dir, &opts.partition, ctx)?;
            dat_path
        }
        "dat.br" => {
            ctx.progress(85, "转换为 NEW.DAT 并 Brotli 压缩");
            let (_, dat_path) = img_to_sdat(&raw_out, &layout.out_dir, &opts.partition, ctx)?;
            let br_path = layout.out_dir.join(format!("{}.new.dat.br", opts.partition));
            compress_brotli(&dat_path, &br_path, opts.brotli_level.clamp(1, 11), ctx)?;
            br_path
        }
        _ => raw_out,
    };

    ctx.progress(100, format!("回包完成: {}", final_path.display()));
    Ok(final_path)
}
