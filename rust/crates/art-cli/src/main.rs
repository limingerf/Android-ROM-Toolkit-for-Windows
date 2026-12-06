use art_core::avb::{erase_avb_footer, inspect_avb_footer};
use art_core::detect::detect_format;
use art_core::metadata::autofill_partition_metadata;
use art_core::project::ProjectLayout;
use art_core::sparse::{raw_to_sparse, sparse_to_raw};
use art_core::task::TaskContext;
use art_core::toolchain::ToolchainPaths;
use std::env;
use std::path::PathBuf;

#[tokio::main]
async fn main() {
    let args: Vec<String> = env::args().collect();
    let ctx = TaskContext::noop();

    match args.get(1).map(|s| s.as_str()) {
        Some("version") | Some("--version") => {
            println!("art-cli {}", art_core::CORE_VERSION);
        }
        Some("--avbtool") if args.get(2).map(|s| s.as_str()) == Some("version") => {
            println!("art-avb-native {}", art_core::CORE_VERSION);
        }
        Some("init") => {
            let root = args.get(2).expect("用法: art-cli init <工程目录>");
            let layout = ProjectLayout::from_root(root);
            layout.ensure_dirs().expect("创建工程目录失败");
            println!("已初始化工程: {}", layout.root.display());
        }
        Some("scan") => {
            let root = args.get(2).expect("用法: art-cli scan <工程目录>");
            let summary = ProjectLayout::from_root(root).scan().expect("扫描失败");
            println!("{}", serde_json::to_string_pretty(&summary).unwrap());
        }
        Some("detect") => {
            let file = args.get(2).expect("用法: art-cli detect <镜像路径>");
            println!("{}", detect_format(&PathBuf::from(file)).label());
        }
        Some("simg2img") => {
            let inp = args.get(2).expect("用法: art-cli simg2img <输入> <输出>");
            let out = args.get(3).expect("用法: art-cli simg2img <输入> <输出>");
            let sz = sparse_to_raw(&PathBuf::from(inp), &PathBuf::from(out), &ctx).expect("转换失败");
            println!("Sparse -> RAW 完成: {sz} bytes");
        }
        Some("img2simg") => {
            let inp = args.get(2).expect("用法: art-cli img2simg <输入> <输出>");
            let out = args.get(3).expect("用法: art-cli img2simg <输入> <输出>");
            let sz = raw_to_sparse(&PathBuf::from(inp), &PathBuf::from(out), 4096, &ctx).expect("转换失败");
            println!("RAW -> Sparse 完成: {sz} bytes");
        }
        Some("autofill-meta") => {
            let root = args.get(2).expect("用法: art-cli autofill-meta <工程目录> <分区>");
            let part = args.get(3).expect("用法: art-cli autofill-meta <工程目录> <分区>");
            let layout = ProjectLayout::from_root(root);
            let rep = autofill_partition_metadata(&layout.workspace_dir, &layout.config_dir, part)
                .expect("补齐失败");
            println!("{}", serde_json::to_string_pretty(&rep).unwrap());
        }
        Some("avb-info") => {
            let img = args.get(2).expect("用法: art-cli avb-info <镜像路径>");
            let info = inspect_avb_footer(&PathBuf::from(img)).expect("读取失败");
            println!("{}", serde_json::to_string_pretty(&info).unwrap());
        }
        Some("avb-erase-footer") => {
            let img = args.get(2).expect("用法: art-cli avb-erase-footer <镜像路径>");
            let len = erase_avb_footer(&PathBuf::from(img)).expect("擦除失败");
            println!("已擦除 AVB Footer，当前大小: {len} bytes");
        }
        Some("diagnose") => {
            let art_res = args.get(2).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("art-res"));
            let diag = ToolchainPaths::resolve(&art_res, None, None).diagnose();
            println!("{}", serde_json::to_string_pretty(&diag).unwrap());
        }
        _ => {
            println!("A.R.T Native CLI ({})", art_core::CORE_VERSION);
            println!("命令: init | scan | detect | simg2img | img2simg | autofill-meta | avb-info | avb-erase-footer | diagnose");
        }
    }
}
