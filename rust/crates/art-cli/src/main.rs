use art_core::avb::{erase_avb_footer, inspect_avb_footer, sign_image_avb, AvbSignRequest};
use art_core::dat::{img_to_sdat, sdat_to_img};
use art_core::detect::detect_format;
use art_core::metadata::autofill_partition_metadata;
use art_core::payload::{extract_payload, list_payload_partitions};
use art_core::project::ProjectLayout;
use art_core::sparse::{raw_to_sparse, sparse_to_raw};
use art_core::super_img::{build_super_staged, SuperBuildSpec};
use art_core::task::{TaskContext, TaskEvent};
use art_core::toolchain::ToolchainPaths;
use art_core::unpack_repack::{repack_partition, unpack_input_file, RepackOptions};
use std::env;
use std::path::PathBuf;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

fn cli_context() -> TaskContext {
    let sink = Arc::new(|evt: TaskEvent| match evt {
        TaskEvent::Log { level, message, .. } => eprintln!("[{level}] {message}"),
        TaskEvent::Progress { percent, stage, .. } => eprintln!("[{percent}%] {stage}"),
        _ => {}
    });
    TaskContext::new(1, CancellationToken::new(), sink)
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = env::args().collect();
    let ctx = cli_context();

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
        Some("img2sdat") => {
            let inp = args.get(2).expect("用法: art-cli img2sdat <输入raw> <输出目录> <分区名>");
            let out_dir = args.get(3).expect("用法: art-cli img2sdat <输入raw> <输出目录> <分区名>");
            let part = args.get(4).expect("用法: art-cli img2sdat <输入raw> <输出目录> <分区名>");
            let (tf, dat) = img_to_sdat(&PathBuf::from(inp), &PathBuf::from(out_dir), part, &ctx).expect("转换失败");
            println!("img2sdat 完成: {} / {}", tf.display(), dat.display());
        }
        Some("sdat2img") => {
            let tf = args.get(2).expect("用法: art-cli sdat2img <transfer.list> <new.dat> <输出raw>");
            let dat = args.get(3).expect("用法: art-cli sdat2img <transfer.list> <new.dat> <输出raw>");
            let out = args.get(4).expect("用法: art-cli sdat2img <transfer.list> <new.dat> <输出raw>");
            let sz = sdat_to_img(&PathBuf::from(tf), &PathBuf::from(dat), &PathBuf::from(out), &ctx).expect("转换失败");
            println!("sdat2img 完成: {sz} bytes");
        }
        Some("payload-list") => {
            let payload = args.get(2).expect("用法: art-cli payload-list <payload.bin>");
            let parts = list_payload_partitions(&PathBuf::from(payload)).expect("解析 payload 失败");
            println!("{}", serde_json::to_string_pretty(&parts).unwrap());
        }
        Some("payload-extract") => {
            let payload = args.get(2).expect("用法: art-cli payload-extract <payload.bin> <输出目录> [分区1,分区2]");
            let out_dir = args.get(3).expect("用法: art-cli payload-extract <payload.bin> <输出目录> [分区1,分区2]");
            let filter: Option<Vec<String>> = args
                .get(4)
                .map(|s| s.split(',').filter(|x| !x.is_empty()).map(|x| x.to_string()).collect());
            let extracted = extract_payload(
                &PathBuf::from(payload),
                &PathBuf::from(out_dir),
                filter.as_deref(),
                &ctx,
            )
            .expect("提取 payload 失败");
            println!("已提取 {} 个分区: {}", extracted.len(), extracted.join(", "));
        }
        Some("unpack") => {
            let root = args.get(2).expect("用法: art-cli unpack <工程目录> <输入文件> [工具目录]");
            let inp = args.get(3).expect("用法: art-cli unpack <工程目录> <输入文件> [工具目录]");
            let tools = args.get(4).map(|s| s.as_str());
            let tc = ToolchainPaths::resolve(&PathBuf::from("art-res"), tools, None);
            let msg = unpack_input_file(&PathBuf::from(root), &PathBuf::from(inp), &tc, &ctx)
                .await
                .expect("解包失败");
            println!("{msg}");
        }
        Some("repack") => {
            let root = args.get(2).expect("用法: art-cli repack <工程目录> <分区> <文件系统> [raw|sparse|dat|dat.br] [none|rsa2048|rsa4096] [工具目录]");
            let part = args.get(3).expect("缺少分区名");
            let fs_type = args.get(4).expect("缺少文件系统类型");
            let out_fmt = args.get(5).map(|s| s.as_str()).unwrap_or("raw");
            let avb_mode = args.get(6).map(|s| s.as_str()).unwrap_or("none");
            let tools = args.get(7).map(|s| s.as_str());
            let tc = ToolchainPaths::resolve(&PathBuf::from("art-res"), tools, None);
            let opts = RepackOptions {
                project_root: root.clone(),
                partition: part.clone(),
                fs_type: fs_type.clone(),
                output_format: out_fmt.to_string(),
                erofs_compression: "lz4hc".to_string(),
                brotli_level: 6,
                avb_key_mode: avb_mode.to_string(),
                custom_pem_path: String::new(),
                generate_fec: true,
            };
            let out = repack_partition(&opts, &tc, &ctx).await.expect("回包失败");
            println!("回包完成: {}", out.display());
        }
        Some("super-build") => {
            let out_dir = args.get(2).expect("用法: art-cli super-build <输出目录> <总字节数> <sparse:true|false> <ab:true|false> <img1> [img2...]");
            let dev_size: u64 = args.get(3).expect("缺少总字节数").parse().expect("无效字节数");
            let sparse: bool = args.get(4).expect("缺少 sparse 标志").parse().expect("无效布尔值");
            let ab_slots: bool = args.get(5).expect("缺少 ab 标志").parse().expect("无效布尔值");
            let images = args[6..].to_vec();
            let tc = ToolchainPaths::resolve(&PathBuf::from("art-res"), None, None);
            let spec = SuperBuildSpec {
                out_dir: out_dir.clone(),
                group_name: "qti_dynamic_partitions".to_string(),
                device_size_bytes: dev_size,
                metadata_size_bytes: 65536,
                sparse,
                ab_slots,
                image_paths: images,
            };
            let out = build_super_staged(&spec, &tc, &ctx).await.expect("Super 合成失败");
            println!("Super 合成完成: {}", out.display());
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
        Some("avb-sign") => {
            let img = args.get(2).expect("用法: art-cli avb-sign <镜像路径> <分区名> [rsa2048|rsa4096|none]");
            let part = args.get(3).expect("缺少分区名");
            let mode = args.get(4).map(|s| s.as_str()).unwrap_or("rsa4096");
            let tc = ToolchainPaths::resolve(&PathBuf::from("art-res"), None, None);
            let req = AvbSignRequest {
                image_path: img.clone(),
                partition_name: part.clone(),
                key_mode: mode.to_string(),
                custom_pem_path: String::new(),
                generate_fec: true,
                auto_size: true,
            };
            let msg = sign_image_avb(&req, &tc, &ctx).await.expect("AVB 签名失败");
            println!("{msg}");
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
            println!("命令: init | scan | detect | unpack | repack | payload-list | payload-extract | super-build | simg2img | img2simg | img2sdat | sdat2img | autofill-meta | avb-info | avb-sign | avb-erase-footer | diagnose");
        }
    }
}
