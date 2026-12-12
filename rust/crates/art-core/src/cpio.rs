use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::{ArtError, ArtResult};

const CPIO_NEWC_MAGIC: &[u8; 6] = b"070701";
const CPIO_CRC_MAGIC: &[u8; 6] = b"070702";
const CPIO_TRAILER: &str = "TRAILER!!!";

const S_IFMT: u32 = 0o170000;
const S_IFIFO: u32 = 0o010000;
const S_IFCHR: u32 = 0o020000;
const S_IFDIR: u32 = 0o040000;
const S_IFBLK: u32 = 0o060000;
const S_IFREG: u32 = 0o100000;
const S_IFLNK: u32 = 0o120000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RamdiskEntryMeta {
    pub path: String,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub rdev_major: u32,
    pub rdev_minor: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_target: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RamdiskMeta {
    pub compression: String,
    pub entries: Vec<RamdiskEntryMeta>,
}

#[derive(Debug, Clone, Default)]
pub struct RamdiskExtractSummary {
    pub files: usize,
    pub dirs: usize,
    pub symlinks: usize,
    pub specials: usize,
}

/// 根据文件魔数识别 ramdisk 压缩格式；若为未压缩的 SVR4 newc/crc CPIO 返回 None。
pub fn detect_ramdisk_compression(path: &Path) -> ArtResult<Option<&'static str>> {
    let mut f = File::open(path)?;
    let mut head = [0u8; 8];
    let n = f.read(&mut head)?;
    let slice = &head[..n];

    if slice.len() >= 6 && (&slice[..6] == CPIO_NEWC_MAGIC || &slice[..6] == CPIO_CRC_MAGIC) {
        return Ok(None);
    }
    if slice.len() >= 4 && slice[..4] == [0x02, 0x21, 0x4C, 0x18] {
        return Ok(Some("lz4_legacy"));
    }
    if slice.len() >= 4 && slice[..4] == [0x04, 0x22, 0x4D, 0x18] {
        return Ok(Some("lz4"));
    }
    if slice.len() >= 2 && slice[..2] == [0x1F, 0x8B] {
        return Ok(Some("gzip"));
    }
    if slice.len() >= 4 && slice[..4] == [0x28, 0xB5, 0x2F, 0xFD] {
        return Ok(Some("zstd"));
    }
    if slice.len() >= 6 && slice[..6] == [0xFD, 0x37, 0x7A, 0x58, 0x5A, 0x00] {
        return Ok(Some("xz"));
    }
    if slice.len() >= 3 && slice[..3] == [0x42, 0x5A, 0x68] {
        return Ok(Some("bzip2"));
    }
    Ok(None)
}

fn align4(n: usize) -> usize {
    (n + 3) & !3
}

fn parse_hex_u32(bytes: &[u8]) -> ArtResult<u32> {
    let s = std::str::from_utf8(bytes)
        .map_err(|_| ArtError::InvalidFormat("CPIO 头包含非 UTF-8 十六进制字段".into()))?;
    u32::from_str_radix(s, 16)
        .map_err(|e| ArtError::InvalidFormat(format!("CPIO 十六进制字段解析失败 ({s}): {e}")))
}

fn normalize_cpio_rel_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim_start_matches("./").trim_start_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return None;
    }
    let mut parts = Vec::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(os) => {
                let s = os.to_string_lossy();
                if !s.is_empty() {
                    parts.push(s.into_owned());
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// 解包 SVR4 newc / crc CPIO 归档（支持多个串联 CPIO 流，如 vendor_boot v4）。
/// 普通文件与目录写入 `out_dir`，符号链接与设备节点/权限信息完整保存在 `meta_path`。
pub fn extract_cpio_archive(
    cpio_path: &Path,
    out_dir: &Path,
    meta_path: &Path,
    compression: &str,
) -> ArtResult<RamdiskExtractSummary> {
    let data = fs::read(cpio_path)?;
    fs::create_dir_all(out_dir)?;

    let mut pos = 0usize;
    let mut summary = RamdiskExtractSummary::default();
    let mut entries_map: BTreeMap<String, RamdiskEntryMeta> = BTreeMap::new();
    let mut parsed_any = false;

    while pos + 110 <= data.len() {
        while pos < data.len() && data[pos] == 0 {
            pos += 1;
        }
        if pos + 110 > data.len() {
            break;
        }

        let magic = &data[pos..pos + 6];
        if magic != CPIO_NEWC_MAGIC && magic != CPIO_CRC_MAGIC {
            if parsed_any {
                break;
            }
            return Err(ArtError::InvalidFormat(format!(
                "无法识别的 CPIO 魔数（期望 070701/070702）: {:?}",
                &magic
            )));
        }
        parsed_any = true;

        let mode = parse_hex_u32(&data[pos + 14..pos + 22])?;
        let uid = parse_hex_u32(&data[pos + 22..pos + 30])?;
        let gid = parse_hex_u32(&data[pos + 30..pos + 38])?;
        let filesize = parse_hex_u32(&data[pos + 54..pos + 62])? as usize;
        let rdev_major = parse_hex_u32(&data[pos + 78..pos + 86])?;
        let rdev_minor = parse_hex_u32(&data[pos + 86..pos + 94])?;
        let namesize = parse_hex_u32(&data[pos + 94..pos + 102])? as usize;

        let name_start = pos + 110;
        let name_end = name_start + namesize;
        if name_end > data.len() {
            return Err(ArtError::InvalidFormat("CPIO 文件名区越界截断".into()));
        }
        let raw_name = String::from_utf8_lossy(&data[name_start..name_end])
            .trim_end_matches('\0')
            .to_string();

        let data_start = align4(name_end);
        let data_end = data_start + filesize;
        if data_end > data.len() {
            return Err(ArtError::InvalidFormat(format!(
                "CPIO 文件内容越界截断: {raw_name}"
            )));
        }
        let file_bytes = &data[data_start..data_end];
        pos = align4(data_end);

        if raw_name == CPIO_TRAILER {
            continue;
        }

        let Some(rel_path) = normalize_cpio_rel_path(&raw_name) else {
            continue;
        };

        let file_type = mode & S_IFMT;
        let fs_path = out_dir.join(rel_path.replace('/', std::path::MAIN_SEPARATOR_STR));

        match file_type {
            S_IFDIR => {
                fs::create_dir_all(&fs_path)?;
                summary.dirs += 1;
                entries_map.insert(
                    rel_path.clone(),
                    RamdiskEntryMeta {
                        path: rel_path,
                        mode,
                        uid,
                        gid,
                        rdev_major,
                        rdev_minor,
                        link_target: None,
                    },
                );
            }
            S_IFREG => {
                if let Some(parent) = fs_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&fs_path, file_bytes)?;
                summary.files += 1;
                entries_map.insert(
                    rel_path.clone(),
                    RamdiskEntryMeta {
                        path: rel_path,
                        mode,
                        uid,
                        gid,
                        rdev_major,
                        rdev_minor,
                        link_target: None,
                    },
                );
            }
            S_IFLNK => {
                let target = String::from_utf8_lossy(file_bytes).to_string();
                summary.symlinks += 1;
                entries_map.insert(
                    rel_path.clone(),
                    RamdiskEntryMeta {
                        path: rel_path,
                        mode,
                        uid,
                        gid,
                        rdev_major,
                        rdev_minor,
                        link_target: Some(target),
                    },
                );
            }
            S_IFCHR | S_IFBLK | S_IFIFO => {
                summary.specials += 1;
                entries_map.insert(
                    rel_path.clone(),
                    RamdiskEntryMeta {
                        path: rel_path,
                        mode,
                        uid,
                        gid,
                        rdev_major,
                        rdev_minor,
                        link_target: None,
                    },
                );
            }
            _ => {
                if let Some(parent) = fs_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&fs_path, file_bytes)?;
                summary.files += 1;
                entries_map.insert(
                    rel_path.clone(),
                    RamdiskEntryMeta {
                        path: rel_path,
                        mode: if mode == 0 { S_IFREG | 0o644 } else { mode },
                        uid,
                        gid,
                        rdev_major,
                        rdev_minor,
                        link_target: None,
                    },
                );
            }
        }
    }

    if !parsed_any {
        return Err(ArtError::InvalidFormat("CPIO 文件为空或格式无效".into()));
    }

    let meta = RamdiskMeta {
        compression: compression.to_string(),
        entries: entries_map.into_values().collect(),
    };
    fs::write(meta_path, serde_json::to_string_pretty(&meta)?)?;
    Ok(summary)
}

fn write_cpio_entry(
    out: &mut Vec<u8>,
    ino: u32,
    mode: u32,
    uid: u32,
    gid: u32,
    nlink: u32,
    rdev_major: u32,
    rdev_minor: u32,
    name: &str,
    content: &[u8],
) {
    let name_bytes = name.as_bytes();
    let namesize = name_bytes.len() + 1;
    let header = format!(
        "070701{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}",
        ino,
        mode,
        uid,
        gid,
        nlink,
        0u32,
        content.len() as u32,
        0u32,
        0u32,
        rdev_major,
        rdev_minor,
        namesize as u32,
        0u32,
    );
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(name_bytes);
    out.push(0);
    while out.len() % 4 != 0 {
        out.push(0);
    }
    out.extend_from_slice(content);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

/// 将已解包的 `in_dir`（配合 `meta_path` 中保留的权限、符号链接和设备节点）重新打包为 SVR4 newc CPIO。
/// 返回原本记录的压缩格式（如 `"lz4_legacy"` / `"gzip"` / `"none"`）。
pub fn repack_cpio_archive(
    in_dir: &Path,
    meta_path: &Path,
    out_cpio_path: &Path,
) -> ArtResult<String> {
    let saved_meta: Option<RamdiskMeta> = fs::read_to_string(meta_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    let compression = saved_meta
        .as_ref()
        .map(|m| m.compression.clone())
        .unwrap_or_else(|| "none".to_string());

    let mut meta_by_path: HashMap<String, RamdiskEntryMeta> = HashMap::new();
    let mut non_fs_entries: Vec<RamdiskEntryMeta> = Vec::new();
    if let Some(meta) = saved_meta {
        for entry in meta.entries {
            let ftype = entry.mode & S_IFMT;
            if matches!(ftype, S_IFLNK | S_IFCHR | S_IFBLK | S_IFIFO) {
                non_fs_entries.push(entry.clone());
            }
            meta_by_path.insert(entry.path.clone(), entry);
        }
    }

    enum PackItem {
        Dir { meta: RamdiskEntryMeta },
        File { meta: RamdiskEntryMeta, disk_path: PathBuf },
        Symlink { meta: RamdiskEntryMeta, target: String },
        Special { meta: RamdiskEntryMeta },
    }

    let mut items: BTreeMap<String, PackItem> = BTreeMap::new();

    for entry in WalkDir::new(in_dir).follow_links(false) {
        let entry = entry.map_err(|e| ArtError::Io(std::io::Error::other(e.to_string())))?;
        let abs = entry.path();
        if abs == in_dir {
            continue;
        }
        let rel = abs
            .strip_prefix(in_dir)
            .map_err(|e| ArtError::InvalidProject(e.to_string()))?;
        let rel_str = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        if rel_str.is_empty() {
            continue;
        }

        if entry.file_type().is_dir() {
            let meta = meta_by_path
                .get(&rel_str)
                .filter(|m| (m.mode & S_IFMT) == S_IFDIR)
                .cloned()
                .unwrap_or(RamdiskEntryMeta {
                    path: rel_str.clone(),
                    mode: S_IFDIR | 0o755,
                    uid: 0,
                    gid: 0,
                    rdev_major: 0,
                    rdev_minor: 0,
                    link_target: None,
                });
            items.insert(rel_str, PackItem::Dir { meta });
        } else if entry.file_type().is_file() {
            let default_perm = if rel_str.ends_with(".sh")
                || rel_str.starts_with("bin/")
                || rel_str.starts_with("sbin/")
                || rel_str.starts_with("system/bin/")
                || rel_str == "init"
            {
                0o755
            } else {
                0o644
            };
            let meta = meta_by_path
                .get(&rel_str)
                .filter(|m| (m.mode & S_IFMT) == S_IFREG)
                .cloned()
                .unwrap_or(RamdiskEntryMeta {
                    path: rel_str.clone(),
                    mode: S_IFREG | default_perm,
                    uid: 0,
                    gid: 0,
                    rdev_major: 0,
                    rdev_minor: 0,
                    link_target: None,
                });
            items.insert(
                rel_str,
                PackItem::File {
                    meta,
                    disk_path: abs.to_path_buf(),
                },
            );
        }
    }

    for entry in non_fs_entries {
        if items.contains_key(&entry.path) {
            continue;
        }
        let parent_ok = match entry.path.rsplit_once('/') {
            Some((parent, _)) => items.contains_key(parent) || in_dir.join(parent).is_dir(),
            None => true,
        };
        if !parent_ok {
            continue;
        }
        if (entry.mode & S_IFMT) == S_IFLNK {
            let target = entry.link_target.clone().unwrap_or_default();
            items.insert(entry.path.clone(), PackItem::Symlink { meta: entry, target });
        } else {
            items.insert(entry.path.clone(), PackItem::Special { meta: entry });
        }
    }

    let mut out = Vec::with_capacity(1024 * 1024);
    let mut ino: u32 = 1;
    for (rel_path, item) in items {
        match item {
            PackItem::Dir { meta } => {
                write_cpio_entry(
                    &mut out,
                    ino,
                    meta.mode,
                    meta.uid,
                    meta.gid,
                    2,
                    meta.rdev_major,
                    meta.rdev_minor,
                    &rel_path,
                    &[],
                );
            }
            PackItem::File { meta, disk_path } => {
                let bytes = fs::read(&disk_path)?;
                write_cpio_entry(
                    &mut out,
                    ino,
                    meta.mode,
                    meta.uid,
                    meta.gid,
                    1,
                    meta.rdev_major,
                    meta.rdev_minor,
                    &rel_path,
                    &bytes,
                );
            }
            PackItem::Symlink { meta, target } => {
                write_cpio_entry(
                    &mut out,
                    ino,
                    meta.mode,
                    meta.uid,
                    meta.gid,
                    1,
                    meta.rdev_major,
                    meta.rdev_minor,
                    &rel_path,
                    target.as_bytes(),
                );
            }
            PackItem::Special { meta } => {
                write_cpio_entry(
                    &mut out,
                    ino,
                    meta.mode,
                    meta.uid,
                    meta.gid,
                    1,
                    meta.rdev_major,
                    meta.rdev_minor,
                    &rel_path,
                    &[],
                );
            }
        }
        ino = ino.wrapping_add(1);
    }

    write_cpio_entry(&mut out, 0, 0, 0, 0, 1, 0, 0, CPIO_TRAILER, &[]);

    let mut f = File::create(out_cpio_path)?;
    f.write_all(&out)?;
    Ok(compression)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpio_roundtrip_preserves_files_dirs_symlinks_and_edits() {
        let tmp = std::env::temp_dir().join("art_cpio_roundtrip_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let mut raw = Vec::new();
        write_cpio_entry(&mut raw, 1, S_IFDIR | 0o755, 0, 0, 2, 0, 0, "lib", &[]);
        write_cpio_entry(&mut raw, 2, S_IFDIR | 0o755, 0, 0, 2, 0, 0, "lib/modules", &[]);
        write_cpio_entry(
            &mut raw,
            3,
            S_IFREG | 0o644,
            0,
            0,
            1,
            0,
            0,
            "lib/modules/sample.ko",
            b"ELF-SAMPLE-KO",
        );
        write_cpio_entry(
            &mut raw,
            4,
            S_IFLNK | 0o777,
            0,
            0,
            1,
            0,
            0,
            "bin",
            b"system/bin",
        );
        write_cpio_entry(&mut raw, 0, 0, 0, 0, 1, 0, 0, CPIO_TRAILER, &[]);

        let orig_cpio = tmp.join("ramdisk.cpio");
        fs::write(&orig_cpio, &raw).unwrap();
        assert_eq!(detect_ramdisk_compression(&orig_cpio).unwrap(), None);

        let unpacked = tmp.join("ramdisk");
        let meta = tmp.join(".ramdisk_meta.json");
        let sum = extract_cpio_archive(&orig_cpio, &unpacked, &meta, "lz4_legacy").unwrap();
        assert_eq!(sum.dirs, 2);
        assert_eq!(sum.files, 1);
        assert_eq!(sum.symlinks, 1);
        assert_eq!(
            fs::read(unpacked.join("lib").join("modules").join("sample.ko")).unwrap(),
            b"ELF-SAMPLE-KO"
        );

        fs::write(unpacked.join("lib").join("modules").join("sample.ko"), b"MODIFIED-KO").unwrap();
        fs::write(unpacked.join("lib").join("modules").join("extra.ko"), b"EXTRA-KO").unwrap();

        let repacked_cpio = tmp.join("ramdisk_repacked.cpio");
        let comp = repack_cpio_archive(&unpacked, &meta, &repacked_cpio).unwrap();
        assert_eq!(comp, "lz4_legacy");

        let unpacked2 = tmp.join("ramdisk2");
        let meta2 = tmp.join(".ramdisk_meta2.json");
        let sum2 = extract_cpio_archive(&repacked_cpio, &unpacked2, &meta2, "none").unwrap();
        assert_eq!(sum2.files, 2);
        assert_eq!(sum2.symlinks, 1);
        assert_eq!(
            fs::read(unpacked2.join("lib").join("modules").join("sample.ko")).unwrap(),
            b"MODIFIED-KO"
        );
        assert_eq!(
            fs::read(unpacked2.join("lib").join("modules").join("extra.ko")).unwrap(),
            b"EXTRA-KO"
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}
