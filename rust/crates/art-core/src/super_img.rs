//! 暂存式 Super 镜像合成：
//! - 先在 `OUT/.staging_super/` 构建，成功后原子替换 `OUT/super.img`，失败自动保留上一份可用镜像
//! - 支持 A/B 槽位自动去重与 sparse/raw B 槽命名

use crate::runner::run_command_streaming;
use crate::sparse::SparseHeader;
use crate::task::TaskContext;
use crate::toolchain::ToolchainPaths;
use crate::{ArtError, ArtResult};
use art_fs_win::clear_readonly_and_remove;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

fn logical_image_size(path: &Path) -> ArtResult<u64> {
    let mut f = File::open(path)?;
    if let Ok(hdr) = SparseHeader::read_from(&mut f) {
        return Ok(hdr.total_blks as u64 * hdr.blk_sz as u64);
    }
    Ok(path.metadata()?.len())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuperBuildSpec {
    pub out_dir: String,
    pub group_name: String,
    pub device_size_bytes: u64,
    pub metadata_size_bytes: u64,
    pub sparse: bool,
    pub ab_slots: bool,
    pub image_paths: Vec<String>,
}

pub fn deduplicate_ab_partitions(names: &[String]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for name in names {
        let base = name
            .strip_suffix("_a")
            .or_else(|| name.strip_suffix("_b"))
            .unwrap_or(name);
        if !base.is_empty() {
            set.insert(base.to_string());
        }
    }
    set.into_iter().collect()
}

pub async fn build_super_staged(
    spec: &SuperBuildSpec,
    toolchain: &ToolchainPaths,
    ctx: &TaskContext,
) -> ArtResult<PathBuf> {
    let lpmake = toolchain
        .find_tool("lpmake")
        .ok_or_else(|| ArtError::Toolchain("未找到 lpmake.exe，请检查工具链配置".into()))?;

    let out_dir = PathBuf::from(&spec.out_dir);
    fs::create_dir_all(&out_dir)?;

    let staging_dir = out_dir.join(".staging_super");
    let _ = clear_readonly_and_remove(&staging_dir);
    fs::create_dir_all(&staging_dir)?;

    let out_filename = if spec.sparse { "super.img" } else { "super_raw.img" };
    let staged_out = staging_dir.join(out_filename);
    let final_out = out_dir.join(out_filename);

    let group_name = if spec.group_name.trim().is_empty() {
        "qti_dynamic_partitions".to_string()
    } else {
        spec.group_name.clone()
    };
    let meta_size = if spec.metadata_size_bytes == 0 {
        65536
    } else {
        spec.metadata_size_bytes
    };
    let slots = if spec.ab_slots { 2 } else { 1 };
    let group_max = spec.device_size_bytes.saturating_sub(meta_size * slots as u64 + 1_048_576);

    let mut args = vec![
        "--metadata-size".to_string(),
        meta_size.to_string(),
        "--super-name".to_string(),
        "super".to_string(),
        "--metadata-slots".to_string(),
        slots.to_string(),
        "--device".to_string(),
        format!("super:{}", spec.device_size_bytes),
    ];

    if spec.ab_slots {
        args.extend([
            "--group".to_string(),
            format!("{group_name}_a:{group_max}"),
            "--group".to_string(),
            format!("{group_name}_b:{group_max}"),
        ]);
    } else {
        args.extend([
            "--group".to_string(),
            format!("{group_name}:{group_max}"),
        ]);
    }

    let mut seen_bases = BTreeSet::new();
    let mut total_part_bytes: u64 = 0;
    for img_str in &spec.image_paths {
        let p = Path::new(img_str);
        if !p.is_file() {
            continue;
        }
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let base = stem
            .strip_suffix("_a")
            .or_else(|| stem.strip_suffix("_b"))
            .unwrap_or(stem)
            .to_string();
        if !seen_bases.insert(base.clone()) {
            ctx.log("WARN", format!("A/B 槽位自动去重，跳过重复项: {stem}"));
            continue;
        }
        let img_len = logical_image_size(p)?;
        total_part_bytes = total_part_bytes.saturating_add(img_len);
        if spec.ab_slots {
            args.extend([
                "--partition".to_string(),
                format!("{base}_a:readonly:{img_len}:{group_name}_a"),
                "--image".to_string(),
                format!("{base}_a={img_str}"),
                "--partition".to_string(),
                format!("{base}_b:readonly:0:{group_name}_b"),
            ]);
        } else {
            args.extend([
                "--partition".to_string(),
                format!("{base}:readonly:{img_len}:{group_name}"),
                "--image".to_string(),
                format!("{base}={img_str}"),
            ]);
        }
    }

    if seen_bases.is_empty() {
        let _ = clear_readonly_and_remove(&staging_dir);
        return Err(ArtError::InvalidProject("未提供任何有效的分区镜像文件".into()));
    }
    if total_part_bytes > group_max {
        let _ = clear_readonly_and_remove(&staging_dir);
        return Err(ArtError::InvalidProject(format!(
            "分区总大小 ({total_part_bytes} bytes) 超出 Super 分区组容量上限 ({group_max} bytes)，请增大 Super 大小"
        )));
    }

    if spec.sparse {
        args.push("--sparse".to_string());
    }
    args.push("--output".to_string());
    args.push(staged_out.to_string_lossy().to_string());

    ctx.progress(20, "在暂存目录执行 lpmake 合成");
    let run_res = run_command_streaming(&lpmake, &args, None, ctx).await;
    if let Err(e) = run_res {
        ctx.log("WARN", "Super 合成失败，正在清理暂存目录并保留上一份可用镜像");
        let _ = clear_readonly_and_remove(&staging_dir);
        return Err(e);
    }

    ctx.progress(92, "原子提交 Super 镜像到 OUT/");
    if final_out.exists() {
        clear_readonly_and_remove(&final_out)?;
    }
    fs::rename(&staged_out, &final_out)?;
    let _ = clear_readonly_and_remove(&staging_dir);
    ctx.progress(100, "Super 合成完成");
    Ok(final_out)
}
