//! Windows 文件系统增强：
//! - 尽力启用目录大小写敏感（失败降级为警告，不中断解包）
//! - 镜像条目仅大小写不同冲突检测
//! - `\\?\` 超长路径规范化
//! - 清理只读属性后的安全删除与覆盖

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaseSensitiveOutcome {
    Enabled,
    WarnSkipped(String),
}

pub fn to_extended_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if s.starts_with(r"\\?\") {
            return path.to_path_buf();
        }
        if let Ok(abs) = fs::canonicalize(path) {
            return abs;
        }
        if path.is_absolute() {
            if let Some(rest) = s.strip_prefix(r"\\") {
                return PathBuf::from(format!(r"\\?\UNC\{rest}"));
            }
            return PathBuf::from(format!(r"\\?\{s}"));
        }
        path.to_path_buf()
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

pub fn try_enable_case_sensitive(dir: &Path) -> CaseSensitiveOutcome {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::Storage::FileSystem::{
            CreateFileW, FileCaseSensitiveInfo, SetFileInformationByHandle,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_GENERIC_WRITE, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, OPEN_EXISTING,
        };
        use windows::Wdk::Storage::FileSystem::FILE_CASE_SENSITIVE_INFORMATION;

        const FILE_CS_FLAG_CASE_SENSITIVE_DIR: u32 = 0x0000_0001;
        let _ = fs::create_dir_all(dir);
        let ext_path = to_extended_path(dir);
        let wide: Vec<u16> = ext_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        unsafe {
            let handle = match CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    return CaseSensitiveOutcome::WarnSkipped(format!(
                        "无法打开目录设置大小写敏感（已降级继续）: {e}"
                    ));
                }
            };

            let info = FILE_CASE_SENSITIVE_INFORMATION {
                Flags: FILE_CS_FLAG_CASE_SENSITIVE_DIR,
            };
            let res = SetFileInformationByHandle(
                handle,
                FileCaseSensitiveInfo,
                (&info as *const FILE_CASE_SENSITIVE_INFORMATION).cast::<c_void>(),
                std::mem::size_of::<FILE_CASE_SENSITIVE_INFORMATION>() as u32,
            );
            let _ = CloseHandle(handle);

            match res {
                Ok(()) => CaseSensitiveOutcome::Enabled,
                Err(e) => CaseSensitiveOutcome::WarnSkipped(format!(
                    "未能启用目录大小写敏感（无开发者模式/管理员权限或非 NTFS，已降级继续）: {e}"
                )),
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = fs::create_dir_all(dir);
        CaseSensitiveOutcome::Enabled
    }
}

pub fn detect_case_collisions<'a>(
    entries: impl IntoIterator<Item = &'a str>,
) -> Vec<(String, String)> {
    let mut seen: HashMap<String, String> = HashMap::new();
    let mut collisions = Vec::new();
    for entry in entries {
        let normalized = entry.replace('\\', "/").to_ascii_lowercase();
        if let Some(prev) = seen.get(&normalized) {
            if prev != entry {
                collisions.push((prev.clone(), entry.to_string()));
            }
        } else {
            seen.insert(normalized, entry.to_string());
        }
    }
    collisions
}

pub fn clear_readonly_attr(path: &Path) -> io::Result<()> {
    let meta = fs::metadata(path)?;
    let mut perms = meta.permissions();
    if perms.readonly() {
        perms.set_readonly(false);
        fs::set_permissions(path, perms)?;
    }
    Ok(())
}

pub fn clear_readonly_and_remove(path: &Path) -> io::Result<()> {
    let target = to_extended_path(path);
    if !target.exists() {
        return Ok(());
    }
    if target.is_file() {
        let _ = clear_readonly_attr(&target);
        return fs::remove_file(&target);
    }
    for entry in WalkDir::new(&target).contents_first(true).into_iter().flatten() {
        let _ = clear_readonly_attr(entry.path());
    }
    fs::remove_dir_all(&target)
}

pub fn windows_path_to_wsl(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let stripped = raw.strip_prefix("//?/").unwrap_or(&raw);
    let bytes = stripped.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = stripped[2..].trim_start_matches('/');
        format!("/mnt/{drive}/{rest}")
    } else {
        stripped.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_case_collisions() {
        let hits = detect_case_collisions(["system/bin/Foo", "system/bin/foo", "system/lib/a.so"]);
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn converts_win_path_to_wsl() {
        assert_eq!(
            windows_path_to_wsl(Path::new(r"E:\Work\DNA_Test\OUT\ota.zip")),
            "/mnt/e/Work/DNA_Test/OUT/ota.zip"
        );
    }
}
