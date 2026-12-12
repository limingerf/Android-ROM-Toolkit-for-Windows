//! 原生 MCP stdio JSON-RPC 2.0 服务（覆盖工程、检测、导入、Sparse 转换、Metadata 补齐、AVB 与工具链诊断）。

use art_core::avb::{erase_avb_footer, inspect_avb_footer};
use art_core::detect::detect_format;
use art_core::metadata::autofill_partition_metadata;
use art_core::project::ProjectLayout;
use art_core::sparse::{raw_to_sparse, sparse_to_raw};
use art_core::task::TaskContext;
use art_core::toolchain::ToolchainPaths;
use art_core::unpack_repack::import_to_input;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

fn main() {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines().map_while(Result::ok) {
        let clean = line.trim().trim_start_matches('\u{feff}');
        if clean.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(clean) else {
            continue;
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or_default();

        let resp = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "art-mcp-rust", "version": art_core::CORE_VERSION }
                }
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": tool_schemas() }
            }),
            "tools/call" => handle_tool_call(&id, req.get("params").unwrap_or(&Value::Null)),
            _ => continue,
        };

        let _ = writeln!(stdout, "{resp}");
        let _ = stdout.flush();
    }
}

fn tool_schemas() -> Value {
    json!([
        {
            "name": "create_project",
            "description": "初始化标准 A.R.T 工程目录（INPUT/WORKSPACE/config/OUT）",
            "inputSchema": { "type": "object", "properties": { "root_path": { "type": "string" } }, "required": ["root_path"] }
        },
        {
            "name": "scan_project",
            "description": "扫描 A.R.T 工程目录的 INPUT、WORKSPACE 分区与 OUT 产物",
            "inputSchema": { "type": "object", "properties": { "root_path": { "type": "string" } }, "required": ["root_path"] }
        },
        {
            "name": "detect_image_format",
            "description": "检测 Android 镜像或 ROM 归档格式",
            "inputSchema": { "type": "object", "properties": { "file_path": { "type": "string" } }, "required": ["file_path"] }
        },
        {
            "name": "import_file",
            "description": "导入外部 ROM 或镜像到工程 INPUT 目录",
            "inputSchema": { "type": "object", "properties": { "root_path": { "type": "string" }, "source_file": { "type": "string" } }, "required": ["root_path", "source_file"] }
        },
        {
            "name": "convert_sparse",
            "description": "Android Sparse 与 RAW 镜像双向转换",
            "inputSchema": { "type": "object", "properties": { "input_path": { "type": "string" }, "output_path": { "type": "string" }, "to_sparse": { "type": "boolean" } }, "required": ["input_path", "output_path", "to_sparse"] }
        },
        {
            "name": "autofill_metadata",
            "description": "自动补齐指定分区的 fsconfig 与 SELinux contexts",
            "inputSchema": { "type": "object", "properties": { "root_path": { "type": "string" }, "partition": { "type": "string" } }, "required": ["root_path", "partition"] }
        },
        {
            "name": "inspect_avb_footer",
            "description": "读取镜像末尾的 AVB Footer 元数据",
            "inputSchema": { "type": "object", "properties": { "image_path": { "type": "string" } }, "required": ["image_path"] }
        },
        {
            "name": "erase_avb_footer",
            "description": "去除镜像末尾的 AVB Footer",
            "inputSchema": { "type": "object", "properties": { "image_path": { "type": "string" } }, "required": ["image_path"] }
        },
        {
            "name": "diagnose_toolchain",
            "description": "诊断 Windows 原生工具链、e2fsprogs 与 WSL 状态",
            "inputSchema": { "type": "object", "properties": { "art_res_dir": { "type": "string" } } }
        }
    ])
}

fn handle_tool_call(id: &Value, params: &Value) -> Value {
    let name = params.get("name").and_then(|v| v.as_str()).unwrap_or_default();
    let args = params.get("arguments").unwrap_or(&Value::Null);
    let ctx = TaskContext::noop();
    let get_str = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();

    let outcome: Result<String, String> = match name {
        "create_project" => {
            let layout = ProjectLayout::from_root(get_str("root_path"));
            layout.ensure_dirs().and_then(|_| layout.scan())
                .map(|s| serde_json::to_string_pretty(&s).unwrap())
                .map_err(|e| e.to_string())
        }
        "scan_project" => ProjectLayout::from_root(get_str("root_path"))
            .scan()
            .map(|s| serde_json::to_string_pretty(&s).unwrap())
            .map_err(|e| e.to_string()),
        "detect_image_format" => Ok(detect_format(&PathBuf::from(get_str("file_path"))).label().to_string()),
        "import_file" => import_to_input(&PathBuf::from(get_str("root_path")), &PathBuf::from(get_str("source_file")), &ctx)
            .map(|p| p.to_string_lossy().to_string())
            .map_err(|e| e.to_string()),
        "convert_sparse" => {
            let inp = PathBuf::from(get_str("input_path"));
            let out = PathBuf::from(get_str("output_path"));
            let to_sparse = args.get("to_sparse").and_then(|v| v.as_bool()).unwrap_or(false);
            let res = if to_sparse {
                raw_to_sparse(&inp, &out, 4096, &ctx)
            } else {
                sparse_to_raw(&inp, &out, &ctx)
            };
            res.map(|sz| format!("OK ({sz} bytes)")).map_err(|e| e.to_string())
        }
        "autofill_metadata" => {
            let layout = ProjectLayout::from_root(get_str("root_path"));
            autofill_partition_metadata(&layout.workspace_dir, &layout.config_dir, &get_str("partition"))
                .map(|r| serde_json::to_string_pretty(&r).unwrap())
                .map_err(|e| e.to_string())
        }
        "inspect_avb_footer" => inspect_avb_footer(&PathBuf::from(get_str("image_path")))
            .map(|i| serde_json::to_string_pretty(&i).unwrap())
            .map_err(|e| e.to_string()),
        "erase_avb_footer" => erase_avb_footer(&PathBuf::from(get_str("image_path")))
            .map(|sz| format!("Erased AVB footer, size={sz}"))
            .map_err(|e| e.to_string()),
        "diagnose_toolchain" => {
            let dir = args.get("art_res_dir").and_then(|v| v.as_str()).unwrap_or("art-res");
            let diag = ToolchainPaths::resolve(&PathBuf::from(dir), None, None).diagnose();
            Ok(serde_json::to_string_pretty(&diag).unwrap())
        }
        _ => Err(format!("未知工具: {name}")),
    };

    match outcome {
        Ok(text) => json!({ "jsonrpc": "2.0", "id": id, "result": { "content": [{ "type": "text", "text": text }] } }),
        Err(err) => json!({ "jsonrpc": "2.0", "id": id, "result": { "isError": true, "content": [{ "type": "text", "text": err }] } }),
    }
}
