//! 回包 Metadata 自动补齐（遵循原 A.R.T 规则）：
//! - `fsconfig`：目录 0755，普通文件 0644，可执行目录下二进制 0755，`*.sh` 0750
//! - SELinux contexts：配置文件继承同目录同类配置文件 -> 其他文件继承同目录常规文件 -> 目录逐级向上继承父目录，追加到末尾。

use crate::ArtResult;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use walkdir::WalkDir;

const CONFIG_EXTS: &[&str] = &["prop", "rc", "xml", "conf", "cfg", "ini", "json"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutofillReport {
    pub partition: String,
    pub added_fsconfig: usize,
    pub added_contexts: usize,
}

fn is_config_file(rel_path: &str) -> bool {
    Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|ext| CONFIG_EXTS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn default_mode(rel_path: &str, is_dir: bool) -> &'static str {
    if is_dir {
        return "0755";
    }
    if rel_path.ends_with(".sh") {
        return "0750";
    }
    if rel_path.contains("/bin/") || rel_path.contains("/xbin/") {
        return "0755";
    }
    "0644"
}

fn parent_rel(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    let idx = trimmed.rfind('/')?;
    if idx == 0 {
        None
    } else {
        Some(trimmed[..idx].to_string())
    }
}

fn escape_selinux_regex(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 8);
    for ch in path.chars() {
        if matches!(
            ch,
            '.' | '+' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '?' | '*' | '|'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub fn autofill_partition_metadata(
    workspace_dir: &Path,
    config_dir: &Path,
    partition: &str,
) -> ArtResult<AutofillReport> {
    let part_root = workspace_dir.join(partition);
    let fsconfig_path = config_dir.join(format!("{partition}_fsconfig.txt"));
    let contexts_path = config_dir.join(format!("{partition}_contexts.txt"));
    fs::create_dir_all(config_dir)?;

    // 兼容 extract.erofs 等工具生成的 `_fs_config` / `_file_contexts`，避免丢失原生权限与 SELinux 标签
    let legacy_fs = config_dir.join(format!("{partition}_fs_config"));
    if (!fsconfig_path.exists() || fs::metadata(&fsconfig_path).map(|m| m.len() == 0).unwrap_or(false))
        && legacy_fs.is_file()
    {
        let _ = fs::copy(&legacy_fs, &fsconfig_path);
    }
    let legacy_ctx = config_dir.join(format!("{partition}_file_contexts"));
    if (!contexts_path.exists() || fs::metadata(&contexts_path).map(|m| m.len() == 0).unwrap_or(false))
        && legacy_ctx.is_file()
    {
        let _ = fs::copy(&legacy_ctx, &contexts_path);
    }

    let existing_fs_text = fs::read_to_string(&fsconfig_path).unwrap_or_default();
    let mut existing_fs_paths: HashSet<String> = existing_fs_text
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .map(|s| s.trim_start_matches('/').to_string())
        .collect();

    let existing_ctx_text = fs::read_to_string(&contexts_path).unwrap_or_default();
    let mut exact_ctx: HashMap<String, String> = HashMap::new();
    let mut dir_config_ctx: HashMap<String, String> = HashMap::new();
    let mut dir_file_ctx: HashMap<String, String> = HashMap::new();
    let mut dir_sub_ctx: HashMap<String, String> = HashMap::new();
    let mut fallback_label = format!("u:object_r:{partition}_file:s0");

    for line in existing_ctx_text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(raw_path), Some(label)) = (parts.next(), parts.next()) else {
            continue;
        };
        let norm = raw_path.trim_start_matches('/').replace(r"\.", ".");
        exact_ctx.insert(norm.clone(), label.to_string());
        if norm == partition {
            fallback_label = label.to_string();
        }
        if let Some(parent) = parent_rel(&norm) {
            if is_config_file(&norm) {
                dir_config_ctx.insert(parent.clone(), label.to_string());
            } else {
                dir_file_ctx.insert(parent.clone(), label.to_string());
            }
            dir_sub_ctx.entry(parent).or_insert_with(|| label.to_string());
        }
    }

    let mut new_fs_lines = Vec::new();
    let mut new_ctx_lines = Vec::new();

    if existing_fs_paths.insert(partition.to_string()) {
        new_fs_lines.push(format!("{partition} 0 0 0755"));
    }
    if !exact_ctx.contains_key(partition) {
        let escaped_root = escape_selinux_regex(partition);
        new_ctx_lines.push(format!("/{escaped_root} {fallback_label}"));
        exact_ctx.insert(partition.to_string(), fallback_label.clone());
    }

    if part_root.is_dir() {
        for entry in WalkDir::new(&part_root).into_iter().flatten() {
            let Ok(rel) = entry.path().strip_prefix(&part_root) else {
                continue;
            };
            if rel.as_os_str().is_empty() {
                continue;
            }
            let rel_posix = rel.to_string_lossy().replace('\\', "/");
            let full_rel = format!("{partition}/{rel_posix}");
            let is_dir = entry.file_type().is_dir();

            if existing_fs_paths.insert(full_rel.clone()) {
                let mode = default_mode(&full_rel, is_dir);
                new_fs_lines.push(format!("{full_rel} 0 0 {mode}"));
            }

            if !exact_ctx.contains_key(&full_rel) {
                let inherited = resolve_context(
                    &full_rel,
                    is_dir,
                    &exact_ctx,
                    &dir_config_ctx,
                    &dir_file_ctx,
                    &dir_sub_ctx,
                    &fallback_label,
                );
                let escaped = escape_selinux_regex(&full_rel);
                new_ctx_lines.push(format!("/{escaped} {inherited}"));
                exact_ctx.insert(full_rel, inherited);
            }
        }
    }

    if !new_fs_lines.is_empty() {
        let mut f = OpenOptions::new().create(true).append(true).open(&fsconfig_path)?;
        for line in &new_fs_lines {
            writeln!(f, "{line}")?;
        }
    }

    if !new_ctx_lines.is_empty() {
        let mut f = OpenOptions::new().create(true).append(true).open(&contexts_path)?;
        for line in &new_ctx_lines {
            writeln!(f, "{line}")?;
        }
    }

    Ok(AutofillReport {
        partition: partition.to_string(),
        added_fsconfig: new_fs_lines.len(),
        added_contexts: new_ctx_lines.len(),
    })
}

fn resolve_context(
    full_rel: &str,
    is_dir: bool,
    exact_ctx: &HashMap<String, String>,
    dir_config_ctx: &HashMap<String, String>,
    dir_file_ctx: &HashMap<String, String>,
    dir_sub_ctx: &HashMap<String, String>,
    fallback: &str,
) -> String {
    if let Some(parent) = parent_rel(full_rel) {
        if !is_dir {
            if is_config_file(full_rel) {
                if let Some(lbl) = dir_config_ctx.get(&parent) {
                    return lbl.clone();
                }
            }
            if let Some(lbl) = dir_file_ctx.get(&parent) {
                return lbl.clone();
            }
        } else if let Some(lbl) = dir_sub_ctx.get(&parent) {
            return lbl.clone();
        }

        let mut cursor = Some(parent);
        while let Some(dir) = cursor {
            if let Some(lbl) = exact_ctx.get(&dir) {
                return lbl.clone();
            }
            cursor = parent_rel(&dir);
        }
    }
    fallback.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selinux_regex_escapes_special_chars() {
        assert_eq!(
            escape_selinux_regex("system/lib64/libstdc++.so.6"),
            r"system/lib64/libstdc\+\+\.so\.6"
        );
        assert_eq!(
            escape_selinux_regex("vendor/etc/foo(1)[a].xml"),
            r"vendor/etc/foo\(1\)\[a\]\.xml"
        );
    }

    #[test]
    fn default_mode_for_bins_and_dirs() {
        assert_eq!(default_mode("system/bin/sh", false), "0755");
        assert_eq!(default_mode("system/etc/hosts", false), "0644");
        assert_eq!(default_mode("system/etc", true), "0755");
    }
}
