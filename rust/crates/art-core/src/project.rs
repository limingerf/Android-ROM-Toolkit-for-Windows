use crate::detect::{detect_format, ImageFormat};
use crate::{ArtError, ArtResult};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectLayout {
    pub root: PathBuf,
    pub input_dir: PathBuf,
    pub workspace_dir: PathBuf,
    pub config_dir: PathBuf,
    pub out_dir: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputFileItem {
    pub name: String,
    pub display_name: String,
    pub format: ImageFormat,
    pub size_bytes: u64,
    pub full_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartitionItem {
    pub name: String,
    pub detected_fs: String,
    pub has_fsconfig: bool,
    pub has_contexts: bool,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutputFileItem {
    pub name: String,
    pub display_name: String,
    pub size_bytes: u64,
    pub full_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSummary {
    pub project_name: String,
    pub root_path: String,
    pub input_files: Vec<InputFileItem>,
    pub partitions: Vec<PartitionItem>,
    pub output_files: Vec<OutputFileItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartitionMetaInfo {
    pub partition: String,
    pub fs_type: String,
    pub original_size_bytes: u64,
    pub mount_point: String,
    #[serde(default)]
    pub source_image_path: Option<String>,
}

impl ProjectLayout {
    pub fn from_root(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref().to_path_buf();
        let workspace_dir = root.join("WORKSPACE");
        Self {
            input_dir: root.join("INPUT"),
            config_dir: workspace_dir.join("config"),
            out_dir: root.join("OUT"),
            workspace_dir,
            root,
        }
    }

    pub fn ensure_dirs(&self) -> ArtResult<()> {
        fs::create_dir_all(&self.input_dir)?;
        fs::create_dir_all(&self.config_dir)?;
        fs::create_dir_all(&self.out_dir)?;
        Ok(())
    }

    pub fn scan(&self) -> ArtResult<ProjectSummary> {
        if !self.root.exists() {
            return Err(ArtError::InvalidProject(format!(
                "目录不存在: {}",
                self.root.display()
            )));
        }

        let project_name = self
            .root
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Unnamed")
            .to_string();

        let mut input_files = Vec::new();
        if self.input_dir.is_dir() {
            for entry in fs::read_dir(&self.input_dir)?.flatten() {
                let p = entry.path();
                if p.is_file() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    let fmt = detect_format(&p);
                    let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    input_files.push(InputFileItem {
                        display_name: format!("{name}（{}）", fmt.label()),
                        name,
                        format: fmt,
                        size_bytes,
                        full_path: p.to_string_lossy().to_string(),
                    });
                }
            }
        }
        input_files.sort_by(|a, b| a.name.cmp(&b.name));

        let mut partitions = Vec::new();
        if self.workspace_dir.is_dir() {
            for entry in fs::read_dir(&self.workspace_dir)?.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.eq_ignore_ascii_case("config") || name.starts_with('.') {
                        continue;
                    }
                    let has_fsconfig = self.config_dir.join(format!("{name}_fsconfig.txt")).exists()
                        || self.config_dir.join(format!("{name}_fs_config")).exists();
                    let has_contexts = self.config_dir.join(format!("{name}_contexts.txt")).exists()
                        || self.config_dir.join(format!("{name}_file_contexts")).exists();
                    let info_path = self.config_dir.join(format!("{name}_info.json"));
                    let detected_fs = fs::read_to_string(&info_path)
                        .ok()
                        .and_then(|s| serde_json::from_str::<PartitionMetaInfo>(&s).ok())
                        .map(|m| m.fs_type)
                        .unwrap_or_else(|| "EXT4".to_string());
                    partitions.push(PartitionItem {
                        name,
                        detected_fs,
                        has_fsconfig,
                        has_contexts,
                        path: p.to_string_lossy().to_string(),
                    });
                }
            }
        }
        partitions.sort_by(|a, b| a.name.cmp(&b.name));

        let mut output_files = Vec::new();
        if self.out_dir.is_dir() {
            for entry in fs::read_dir(&self.out_dir)?.flatten() {
                let p = entry.path();
                if p.is_file() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    let fmt = detect_format(&p);
                    let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    output_files.push(OutputFileItem {
                        display_name: format!("{name}（{}）", fmt.label()),
                        name,
                        size_bytes,
                        full_path: p.to_string_lossy().to_string(),
                    });
                }
            }
        }
        output_files.sort_by(|a, b| a.name.cmp(&b.name));

        Ok(ProjectSummary {
            project_name,
            root_path: self.root.to_string_lossy().to_string(),
            input_files,
            partitions,
            output_files,
        })
    }
}
