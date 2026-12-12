pub mod avb;
pub mod cpio;
pub mod dat;
pub mod detect;
pub mod metadata;
pub mod payload;
pub mod project;
pub mod runner;
pub mod settings;
pub mod sparse;
pub mod super_img;
pub mod task;
pub mod toolchain;
pub mod unpack_repack;

pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, thiserror::Error)]
pub enum ArtError {
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON 错误: {0}")]
    Json(#[from] serde_json::Error),
    #[error("ZIP 错误: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("工程目录无效: {0}")]
    InvalidProject(String),
    #[error("格式解析错误: {0}")]
    InvalidFormat(String),
    #[error("大小写冲突（目录不支持大小写敏感）: {0}")]
    CaseCollision(String),
    #[error("外部工具链缺失或执行失败: {0}")]
    Toolchain(String),
    #[error("网络请求或校验失败: {0}")]
    Network(String),
    #[error("任务已取消")]
    Cancelled,
}

pub type ArtResult<T> = Result<T, ArtError>;
