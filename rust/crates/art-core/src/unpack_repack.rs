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
                let extracted = extract_payload(&payload, &layout.out_dir, None, ctx)?;
                return Ok(format!(
                    "已从 ROM ZIP 提取 payload.bin，共 {} 个分区至 {}",
                    extracted.len(),
                    layout.out_dir.display()
                ));
            }
            Ok(format!("ROM ZIP 已解压至 {}", tmp_dir.display()))
        }
        ImageFormat::PayloadBin => {
            let extracted = extract_payload(input_file, &layout.out_dir, None, ctx)?;
            Ok(format!(
                "已提取 payload.bin，共 {} 个分区至 {}",
                extracted.len(),
                layout.out_dir.display()
            ))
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
                let _ = clear_readonly_and_remove(&dat_out);
                let res = unpack_raw_image(&layout, &raw_img, &stem, toolchain, ctx).await;
                let _ = clear_readonly_and_remove(&raw_img);
                return res;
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
            let res = unpack_raw_image(&layout, &raw_img, &stem, toolchain, ctx).await;
            let _ = clear_readonly_and_remove(&raw_img);
            res
        }
        ImageFormat::AndroidSparse => {
            let raw_img = layout.workspace_dir.join(format!(".{stem}.raw.img"));
            sparse_to_raw(input_file, &raw_img, ctx)?;
            let res = unpack_raw_image(&layout, &raw_img, &stem, toolchain, ctx).await;
            let _ = clear_readonly_and_remove(&raw_img);
            res
        }
        ImageFormat::SuperImg => unpack_super_image(&layout, input_file, toolchain, ctx).await,
        _ => unpack_raw_image(&layout, input_file, &stem, toolchain, ctx).await,
    }
}

async fn unpack_super_image(
    layout: &ProjectLayout,
    super_img: &Path,
    toolchain: &ToolchainPaths,
    ctx: &TaskContext,
) -> ArtResult<String> {
    let out_dir = layout.out_dir.join("super_unpacked");
    let _ = clear_readonly_and_remove(&out_dir);
    fs::create_dir_all(&out_dir)?;
    if let Some(lpunpack) = toolchain.find_tool("lpunpack") {
        let args = vec![
            super_img.to_string_lossy().to_string(),
            out_dir.to_string_lossy().to_string(),
        ];
        run_command_streaming(&lpunpack, &args, None, ctx).await?;
    } else if let Some(imgkit) = toolchain.find_tool("imgkit") {
        let args = vec![
            "unpack".to_string(),
            "-i".to_string(),
            super_img.to_string_lossy().to_string(),
            "-o".to_string(),
            out_dir.to_string_lossy().to_string(),
            "-c".to_string(),
        ];
        run_command_streaming(&imgkit, &args, None, ctx).await?;
    } else {
        return Err(ArtError::Toolchain("未找到 lpunpack.exe 或 imgkit.exe".into()));
    }
    let count = fs::read_dir(&out_dir)?.flatten().filter(|e| e.path().is_file()).count();
    Ok(format!("Super 镜像已解包，共 {count} 个子分区至 {}", out_dir.display()))
}

fn dir_size_bytes(dir: &Path) -> u64 {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

/// 通过 `imgkit unpack` 解包到独立暂存目录，再规范化移入 `WORKSPACE/<partition>`，避免嵌套子目录与误清其它分区。
#[allow(clippy::too_many_arguments)]
async fn unpack_via_imgkit(
    imgkit: &Path,
    raw_img: &Path,
    layout: &ProjectLayout,
    partition: &str,
    target_dir: &Path,
    fsconfig_dst: &Path,
    contexts_dst: &Path,
    ctx: &TaskContext,
) -> ArtResult<()> {
    let stage = layout.workspace_dir.join(format!(".imgkit_stage_{partition}"));
    let _ = clear_readonly_and_remove(&stage);
    fs::create_dir_all(&stage)?;

    let args = vec![
        "unpack".to_string(),
        "-i".to_string(),
        raw_img.to_string_lossy().to_string(),
        "-o".to_string(),
        stage.to_string_lossy().to_string(),
        "--fs-config-path".to_string(),
        fsconfig_dst.to_string_lossy().to_string(),
        "--file-contexts-path".to_string(),
        contexts_dst.to_string_lossy().to_string(),
        "-c".to_string(),
    ];
    let run_res = run_command_streaming(imgkit, &args, None, ctx).await;
    if let Err(e) = run_res {
        let _ = clear_readonly_and_remove(&stage);
        return Err(e);
    }

    let img_stem = raw_img
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(partition);
    let nested = stage.join(img_stem);
    if nested.is_dir() {
        let _ = clear_readonly_and_remove(target_dir);
        fs::rename(&nested, target_dir)?;
    } else {
        let _ = clear_readonly_and_remove(target_dir);
        fs::rename(&stage, target_dir)?;
        return Ok(());
    }
    let _ = clear_readonly_and_remove(&stage);
    Ok(())
}

async fn unpack_raw_image(
    layout: &ProjectLayout,
    raw_img: &Path,
    partition: &str,
    toolchain: &ToolchainPaths,
    ctx: &TaskContext,
) -> ArtResult<String> {
    let fmt = detect_format(raw_img);
    if fmt == ImageFormat::SuperImg {
        return unpack_super_image(layout, raw_img, toolchain, ctx).await;
    }

    let target_dir = layout.workspace_dir.join(partition);
    let _ = clear_readonly_and_remove(&target_dir);
    fs::create_dir_all(&target_dir)?;

    if let CaseSensitiveOutcome::WarnSkipped(msg) = try_enable_case_sensitive(&target_dir) {
        ctx.log("WARN", msg);
    }

    let orig_boot_backup = if matches!(fmt, ImageFormat::BootImg | ImageFormat::VendorBoot) {
        let bak = layout.config_dir.join(format!("{partition}_orig.img"));
        fs::copy(raw_img, &bak)?;
        Some(bak.to_string_lossy().to_string())
    } else {
        Some(raw_img.to_string_lossy().to_string())
    };

    let meta = PartitionMetaInfo {
        partition: partition.to_string(),
        fs_type: fmt.label().to_string(),
        original_size_bytes: raw_img.metadata()?.len(),
        mount_point: format!("/{partition}"),
        source_image_path: orig_boot_backup,
    };
    fs::write(
        layout.config_dir.join(format!("{partition}_info.json")),
        serde_json::to_string_pretty(&meta)?,
    )?;

    let fsconfig_dst = layout.config_dir.join(format!("{partition}_fsconfig.txt"));
    let contexts_dst = layout.config_dir.join(format!("{partition}_contexts.txt"));

    match fmt {
        ImageFormat::Erofs => {
            if let Some(tool) = toolchain.find_tool("extract.erofs") {
                let img_stem = raw_img
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(partition);
                let args = vec![
                    "-i".to_string(),
                    raw_img.to_string_lossy().to_string(),
                    "-x".to_string(),
                    "-f".to_string(),
                    "-s".to_string(),
                    "-o".to_string(),
                    layout.workspace_dir.to_string_lossy().to_string(),
                ];
                run_command_streaming(&tool, &args, None, ctx).await?;

                // 若输入为临时文件（如 .vendor.raw.img），将解压出的目录与配置规范化到目标分区名
                if img_stem != partition {
                    let extracted_dir = layout.workspace_dir.join(img_stem);
                    if extracted_dir.is_dir() {
                        let _ = clear_readonly_and_remove(&target_dir);
                        fs::rename(&extracted_dir, &target_dir)?;
                    }
                }
                let erofs_fs = layout.config_dir.join(format!("{img_stem}_fs_config"));
                let erofs_ctx = layout.config_dir.join(format!("{img_stem}_file_contexts"));
                if erofs_fs.is_file() {
                    let _ = fs::copy(&erofs_fs, &fsconfig_dst);
                }
                if erofs_ctx.is_file() {
                    let _ = fs::copy(&erofs_ctx, &contexts_dst);
                }
            } else if let Some(imgkit) = toolchain.find_tool("imgkit") {
                unpack_via_imgkit(&imgkit, raw_img, layout, partition, &target_dir, &fsconfig_dst, &contexts_dst, ctx).await?;
            } else {
                return Err(ArtError::Toolchain("未找到 extract.erofs.exe 或 imgkit.exe".into()));
            }
        }
        ImageFormat::BootImg | ImageFormat::VendorBoot => {
            let tool = toolchain
                .find_tool("magiskboot")
                .ok_or_else(|| ArtError::Toolchain("未找到 magiskboot.exe".into()))?;
            let args = vec![
                "unpack".to_string(),
                "-h".to_string(),
                raw_img.to_string_lossy().to_string(),
            ];
            run_command_streaming(&tool, &args, Some(&target_dir), ctx).await?;
            let ramdisk_note = extract_boot_ramdisks(&tool, &target_dir, ctx).await?;
            return Ok(format!(
                "分区 {partition} ({}) 解包完成{}",
                fmt.label(),
                ramdisk_note
            ));
        }
        ImageFormat::Ext4 | ImageFormat::F2fs => {
            if let Some(imgkit) = toolchain.find_tool("imgkit") {
                unpack_via_imgkit(&imgkit, raw_img, layout, partition, &target_dir, &fsconfig_dst, &contexts_dst, ctx).await?;
            } else if let Some(tool) = toolchain.find_tool("imgextractor") {
                let args = vec![
                    raw_img.to_string_lossy().to_string(),
                    target_dir.to_string_lossy().to_string(),
                ];
                run_command_streaming(&tool, &args, None, ctx).await?;
            } else if let Some(sevenz) = toolchain.find_tool("7z") {
                let args = vec![
                    "x".to_string(),
                    "-y".to_string(),
                    format!("-o{}", target_dir.to_string_lossy()),
                    raw_img.to_string_lossy().to_string(),
                ];
                run_command_streaming(&sevenz, &args, None, ctx).await?;
            } else {
                return Err(ArtError::Toolchain(
                    "未找到 EXT4/F2FS 解包工具（imgkit.exe / imgextractor.exe / 7z.exe），请在工具链页配置目录".into(),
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

    let fs_upper = opts.fs_type.to_ascii_uppercase();
    let is_boot = matches!(fs_upper.as_str(), "BOOT" | "VENDOR_BOOT");

    if !is_boot {
        ctx.progress(10, "自动补齐 fsconfig 与 SELinux contexts");
        let rep = autofill_partition_metadata(&layout.workspace_dir, &layout.config_dir, &opts.partition)?;
        ctx.log(
            "INFO",
            format!(
                "Metadata 补齐：fsconfig +{}，contexts +{}",
                rep.added_fsconfig, rep.added_contexts
            ),
        );
    }

    let part_dir = layout.workspace_dir.join(&opts.partition);
    let fsconfig = layout.config_dir.join(format!("{}_fsconfig.txt", opts.partition));
    let contexts = layout.config_dir.join(format!("{}_contexts.txt", opts.partition));
    let raw_out = layout.out_dir.join(format!("{}.img", opts.partition));
    if raw_out.exists() {
        clear_readonly_and_remove(&raw_out)?;
    }

    ctx.progress(30, format!("正在打包 {} ({})", opts.partition, opts.fs_type));
    match fs_upper.as_str() {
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
            let orig_size = fs::read_to_string(&info_path)
                .ok()
                .and_then(|s| serde_json::from_str::<PartitionMetaInfo>(&s).ok())
                .map(|m| m.original_size_bytes)
                .filter(|&sz| sz > 0)
                .unwrap_or(0);
            let min_needed = (dir_size_bytes(&part_dir) * 115 / 100) + 16 * 1024 * 1024;
            let target_size = orig_size.max(min_needed).div_ceil(4096) * 4096;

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
        "F2FS" => {
            let imgkit = toolchain
                .find_tool("imgkit")
                .ok_or_else(|| ArtError::Toolchain("未找到 imgkit.exe（F2FS 回包依赖 imgkit）".into()))?;
            let info_path = layout.config_dir.join(format!("{}_info.json", opts.partition));
            let orig_size = fs::read_to_string(&info_path)
                .ok()
                .and_then(|s| serde_json::from_str::<PartitionMetaInfo>(&s).ok())
                .map(|m| m.original_size_bytes)
                .filter(|&sz| sz > 0)
                .unwrap_or(0);
            let min_needed = (dir_size_bytes(&part_dir) * 120 / 100) + 64 * 1024 * 1024;
            let target_size = orig_size.max(min_needed).div_ceil(4096) * 4096;
            let args = vec![
                "pack".to_string(),
                "--type".to_string(),
                "f2fs".to_string(),
                "-s".to_string(),
                part_dir.to_string_lossy().to_string(),
                "-o".to_string(),
                raw_out.to_string_lossy().to_string(),
                "-z".to_string(),
                target_size.to_string(),
                "-m".to_string(),
                format!("/{}", opts.partition),
                "--fs-config".to_string(),
                fsconfig.to_string_lossy().to_string(),
                "--file-contexts".to_string(),
                contexts.to_string_lossy().to_string(),
            ];
            run_command_streaming(&imgkit, &args, None, ctx).await?;
        }
        "BOOT" | "VENDOR_BOOT" => {
            let tool = toolchain
                .find_tool("magiskboot")
                .ok_or_else(|| ArtError::Toolchain("未找到 magiskboot.exe".into()))?;
            repack_boot_ramdisks(&tool, &part_dir, ctx).await?;
            let info_path = layout.config_dir.join(format!("{}_info.json", opts.partition));
            let orig_boot = fs::read_to_string(&info_path)
                .ok()
                .and_then(|s| serde_json::from_str::<PartitionMetaInfo>(&s).ok())
                .and_then(|m| m.source_image_path)
                .map(PathBuf::from)
                .filter(|p| p.is_file())
                .or_else(|| {
                    let bak = layout.config_dir.join(format!("{}_orig.img", opts.partition));
                    bak.is_file().then_some(bak)
                })
                .or_else(|| {
                    let inp = layout.input_dir.join(format!("{}.img", opts.partition));
                    inp.is_file().then_some(inp)
                })
                .ok_or_else(|| {
                    ArtError::InvalidProject(format!(
                        "缺少 {} 原始镜像备份（请先通过解包导入，或在 INPUT/ 保留 {}.img）",
                        opts.partition, opts.partition
                    ))
                })?;
            let args = vec![
                "repack".to_string(),
                orig_boot.to_string_lossy().to_string(),
                raw_out.to_string_lossy().to_string(),
            ];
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

async fn extract_boot_ramdisks(
    magiskboot: &Path,
    part_dir: &Path,
    ctx: &TaskContext,
) -> ArtResult<String> {
    let mut targets: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::new();

    let root_cpio = part_dir.join("ramdisk.cpio");
    if root_cpio.is_file() {
        targets.push((
            root_cpio,
            part_dir.join("ramdisk"),
            part_dir.join(".ramdisk_meta.json"),
        ));
    }

    let vendor_rd_dir = part_dir.join("vendor_ramdisk");
    if vendor_rd_dir.is_dir() {
        for entry in fs::read_dir(&vendor_rd_dir)?.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("cpio"))
            {
                let stem = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("ramdisk")
                    .to_string();
                targets.push((
                    p,
                    vendor_rd_dir.join(&stem),
                    vendor_rd_dir.join(format!(".{stem}_meta.json")),
                ));
            }
        }
    }

    if targets.is_empty() {
        return Ok(String::new());
    }

    let mut total_files = 0usize;
    let mut total_dirs = 0usize;
    let mut total_symlinks = 0usize;

    for (cpio_path, out_dir, meta_path) in targets {
        if out_dir.exists() {
            clear_readonly_and_remove(&out_dir)?;
        }
        let detected_comp = crate::cpio::detect_ramdisk_compression(&cpio_path)?;
        let (raw_cpio, comp_label, cleanup_tmp) = if let Some(fmt) = detected_comp {
            let tmp_raw = cpio_path.with_extension("cpio.raw");
            let _ = fs::remove_file(&tmp_raw);
            ctx.log(
                "INFO",
                format!(
                    "检测到压缩 Ramdisk ({fmt})，正在解压: {}",
                    cpio_path.file_name().unwrap_or_default().to_string_lossy()
                ),
            );
            let args = vec![
                "decompress".to_string(),
                cpio_path.to_string_lossy().to_string(),
                tmp_raw.to_string_lossy().to_string(),
            ];
            run_command_streaming(magiskboot, &args, Some(part_dir), ctx).await?;
            (tmp_raw, fmt, true)
        } else {
            (cpio_path.clone(), "none", false)
        };

        let extract_res =
            crate::cpio::extract_cpio_archive(&raw_cpio, &out_dir, &meta_path, comp_label);
        if cleanup_tmp {
            let _ = fs::remove_file(&raw_cpio);
        }
        let sum = extract_res?;
        total_files += sum.files;
        total_dirs += sum.dirs;
        total_symlinks += sum.symlinks;
        ctx.log(
            "INFO",
            format!(
                "已展开 Ramdisk -> {}（{} 文件，{} 目录，{} 符号链接）",
                out_dir.display(),
                sum.files,
                sum.dirs,
                sum.symlinks
            ),
        );
    }

    Ok(format!(
        "（已自动展开 ramdisk：{} 文件 / {} 目录 / {} 符号链接）",
        total_files, total_dirs, total_symlinks
    ))
}

async fn repack_boot_ramdisks(
    magiskboot: &Path,
    part_dir: &Path,
    ctx: &TaskContext,
) -> ArtResult<()> {
    let mut targets: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::new();

    let root_dir = part_dir.join("ramdisk");
    if root_dir.is_dir() {
        targets.push((
            root_dir,
            part_dir.join(".ramdisk_meta.json"),
            part_dir.join("ramdisk.cpio"),
        ));
    }

    let vendor_rd_dir = part_dir.join("vendor_ramdisk");
    if vendor_rd_dir.is_dir() {
        for entry in fs::read_dir(&vendor_rd_dir)?.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let stem = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("ramdisk")
                    .to_string();
                let meta = vendor_rd_dir.join(format!(".{stem}_meta.json"));
                let cpio = vendor_rd_dir.join(format!("{stem}.cpio"));
                if meta.is_file() || cpio.is_file() {
                    targets.push((p, meta, cpio));
                }
            }
        }
    }

    for (in_dir, meta_path, cpio_path) in targets {
        let tmp_raw = cpio_path.with_extension("cpio.new");
        let _ = fs::remove_file(&tmp_raw);
        let compression = crate::cpio::repack_cpio_archive(&in_dir, &meta_path, &tmp_raw)?;
        if compression != "none" && !compression.is_empty() {
            ctx.log(
                "INFO",
                format!(
                    "重新打包并压缩 Ramdisk ({compression}) -> {}",
                    cpio_path.file_name().unwrap_or_default().to_string_lossy()
                ),
            );
            let _ = fs::remove_file(&cpio_path);
            let args = vec![
                format!("compress={compression}"),
                tmp_raw.to_string_lossy().to_string(),
                cpio_path.to_string_lossy().to_string(),
            ];
            let res = run_command_streaming(magiskboot, &args, Some(part_dir), ctx).await;
            let _ = fs::remove_file(&tmp_raw);
            res?;
        } else {
            ctx.log(
                "INFO",
                format!(
                    "重新打包 Ramdisk -> {}",
                    cpio_path.file_name().unwrap_or_default().to_string_lossy()
                ),
            );
            let _ = fs::remove_file(&cpio_path);
            fs::rename(&tmp_raw, &cpio_path)?;
        }
    }

    Ok(())
}
