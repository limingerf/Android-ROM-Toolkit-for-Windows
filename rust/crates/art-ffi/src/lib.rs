//! 完整 C ABI 导出层（由 csbindgen 自动同步至 `dotnet/Art.Interop/NativeMethods.g.cs`）。

use art_core::avb::{erase_avb_footer, inspect_avb_footer, patch_ota, sign_image_avb, AvbSignRequest, OtaPatchRequest};
use art_core::metadata::autofill_partition_metadata;
use art_core::project::ProjectLayout;
use art_core::settings::{load_settings_resilient, save_settings, UiSettings};
use art_core::sparse::{raw_to_sparse, sparse_to_raw};
use art_core::super_img::{build_super_staged, SuperBuildSpec};
use art_core::task::{TaskContext, TaskEvent};
use art_core::toolchain::ToolchainPaths;
use art_core::unpack_repack::{import_to_input, repack_partition, unpack_input_file, RepackOptions};
use dashmap::DashMap;
use serde::Serialize;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;

pub type EventCallback = extern "C" fn(task_id: u64, json_ptr: *const u8, json_len: usize);

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
static NEXT_TASK_ID: AtomicU64 = AtomicU64::new(1);
static TASKS: OnceLock<DashMap<u64, CancellationToken>> = OnceLock::new();
static CALLBACK: OnceLock<RwLock<Option<EventCallback>>> = OnceLock::new();

fn runtime() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("art-core-worker")
            .build()
            .expect("Failed to initialize tokio runtime")
    })
}

fn tasks() -> &'static DashMap<u64, CancellationToken> {
    TASKS.get_or_init(DashMap::new)
}

fn callback_slot() -> &'static RwLock<Option<EventCallback>> {
    CALLBACK.get_or_init(|| RwLock::new(None))
}

fn make_task_context(title: String) -> (u64, TaskContext) {
    let task_id = NEXT_TASK_ID.fetch_add(1, Ordering::Relaxed);
    let token = CancellationToken::new();
    tasks().insert(task_id, token.clone());
    let sink = Arc::new(move |evt: TaskEvent| {
        if let Ok(guard) = callback_slot().read() {
            if let Some(cb) = *guard {
                if let Ok(json) = serde_json::to_string(&evt) {
                    cb(task_id, json.as_ptr(), json.len());
                }
            }
        }
    });
    let ctx = TaskContext::new(task_id, token, sink);
    ctx.emit(TaskEvent::Started { task_id, title });
    (task_id, ctx)
}

fn finish_task(task_id: u64, ctx: &TaskContext, result: Result<String, String>) {
    match result {
        Ok(summary) => ctx.emit(TaskEvent::Completed { task_id, summary }),
        Err(error) if error.contains("任务已取消") => ctx.emit(TaskEvent::Cancelled { task_id }),
        Err(error) => ctx.emit(TaskEvent::Failed { task_id, error }),
    }
    tasks().remove(&task_id);
}

#[derive(Serialize)]
struct FfiEnvelope<T: Serialize> {
    ok: bool,
    data: Option<T>,
    error: Option<String>,
}

fn to_c_json<T: Serialize>(result: Result<T, String>) -> *mut c_char {
    let env = match result {
        Ok(data) => FfiEnvelope { ok: true, data: Some(data), error: None },
        Err(err) => FfiEnvelope { ok: false, data: None, error: Some(err) },
    };
    let text = serde_json::to_string(&env)
        .unwrap_or_else(|_| r#"{"ok":false,"data":null,"error":"JSON serialization failed"}"#.to_string());
    CString::new(text).unwrap_or_else(|_| CString::new("{}").unwrap()).into_raw()
}

unsafe fn read_c_str(ptr: *const c_char) -> Result<String, String> {
    if ptr.is_null() {
        return Err("Null string pointer".to_string());
    }
    CStr::from_ptr(ptr).to_str().map(|s| s.to_string()).map_err(|e| e.to_string())
}

fn resolve_toolchain_from_settings(settings_path: &str) -> ToolchainPaths {
    let sp = PathBuf::from(settings_path);
    let parent = sp.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
    let art_res = if parent
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("art-res"))
    {
        parent
    } else if parent.join("art-res").is_dir() {
        parent.join("art-res")
    } else {
        parent
    };
    let (cfg, _) = load_settings_resilient(&sp);
    ToolchainPaths::resolve(&art_res, Some(&cfg.windows_tools_dir), Some(&cfg.backend))
}

#[no_mangle]
pub extern "C" fn art_core_version() -> *mut c_char {
    to_c_json(Ok(art_core::CORE_VERSION))
}

#[no_mangle]
pub extern "C" fn art_register_event_callback(cb: Option<EventCallback>) {
    if let Ok(mut guard) = callback_slot().write() {
        *guard = cb;
    }
}

#[no_mangle]
pub unsafe extern "C" fn art_create_project(root_path: *const c_char) -> *mut c_char {
    let res = read_c_str(root_path).and_then(|p| {
        let layout = ProjectLayout::from_root(p);
        layout.ensure_dirs().map_err(|e| e.to_string())?;
        layout.scan().map_err(|e| e.to_string())
    });
    to_c_json(res)
}

#[no_mangle]
pub unsafe extern "C" fn art_scan_project(root_path: *const c_char) -> *mut c_char {
    let res = read_c_str(root_path).and_then(|p| {
        ProjectLayout::from_root(p).scan().map_err(|e| e.to_string())
    });
    to_c_json(res)
}

#[no_mangle]
pub unsafe extern "C" fn art_load_settings(settings_path: *const c_char) -> *mut c_char {
    let res = read_c_str(settings_path).map(|p| {
        let (cfg, warning) = load_settings_resilient(&PathBuf::from(p));
        serde_json::json!({ "settings": cfg, "warning": warning })
    });
    to_c_json(res)
}

#[no_mangle]
pub unsafe extern "C" fn art_save_settings(
    settings_path: *const c_char,
    settings_json: *const c_char,
) -> *mut c_char {
    let res = read_c_str(settings_path).and_then(|p| {
        let raw = read_c_str(settings_json)?;
        let cfg: UiSettings = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        save_settings(&PathBuf::from(p), &cfg).map_err(|e| e.to_string())?;
        Ok(true)
    });
    to_c_json(res)
}

#[no_mangle]
pub unsafe extern "C" fn art_diagnose_toolchain(settings_path: *const c_char) -> *mut c_char {
    let res = read_c_str(settings_path).map(|p| resolve_toolchain_from_settings(&p).diagnose());
    to_c_json(res)
}

#[no_mangle]
pub unsafe extern "C" fn art_inspect_avb_footer(image_path: *const c_char) -> *mut c_char {
    let res = read_c_str(image_path).and_then(|p| {
        inspect_avb_footer(&PathBuf::from(p)).map_err(|e| e.to_string())
    });
    to_c_json(res)
}

#[no_mangle]
pub unsafe extern "C" fn art_start_import_file(
    project_root: *const c_char,
    source_file: *const c_char,
) -> u64 {
    let (Ok(root), Ok(src)) = (read_c_str(project_root), read_c_str(source_file)) else { return 0; };
    let (task_id, ctx) = make_task_context(format!("导入文件到 INPUT"));
    runtime().spawn(async move {
        let res = import_to_input(&PathBuf::from(root), &PathBuf::from(src), &ctx)
            .map(|p| format!("已导入至 {}", p.display()))
            .map_err(|e| e.to_string());
        finish_task(task_id, &ctx, res);
    });
    task_id
}

#[no_mangle]
pub unsafe extern "C" fn art_start_unpack(
    project_root: *const c_char,
    input_file: *const c_char,
    settings_path: *const c_char,
) -> u64 {
    let (Ok(root), Ok(inp), Ok(sp)) = (
        read_c_str(project_root),
        read_c_str(input_file),
        read_c_str(settings_path),
    ) else { return 0; };
    let (task_id, ctx) = make_task_context("解包镜像 / ROM".to_string());
    runtime().spawn(async move {
        let tc = resolve_toolchain_from_settings(&sp);
        let res = unpack_input_file(&PathBuf::from(root), &PathBuf::from(inp), &tc, &ctx)
            .await
            .map_err(|e| e.to_string());
        finish_task(task_id, &ctx, res);
    });
    task_id
}

#[no_mangle]
pub unsafe extern "C" fn art_start_repack(
    options_json: *const c_char,
    settings_path: *const c_char,
) -> u64 {
    let (Ok(raw), Ok(sp)) = (read_c_str(options_json), read_c_str(settings_path)) else { return 0; };
    let Ok(opts) = serde_json::from_str::<RepackOptions>(&raw) else { return 0; };
    let (task_id, ctx) = make_task_context(format!("回包分区 {}", opts.partition));
    runtime().spawn(async move {
        let tc = resolve_toolchain_from_settings(&sp);
        let res = repack_partition(&opts, &tc, &ctx)
            .await
            .map(|p| format!("回包输出: {}", p.display()))
            .map_err(|e| e.to_string());
        finish_task(task_id, &ctx, res);
    });
    task_id
}

#[no_mangle]
pub unsafe extern "C" fn art_start_autofill_metadata(
    project_root: *const c_char,
    partition_name: *const c_char,
) -> u64 {
    let (Ok(root), Ok(part)) = (read_c_str(project_root), read_c_str(partition_name)) else { return 0; };
    let (task_id, ctx) = make_task_context(format!("补齐分区 {part} Metadata"));
    runtime().spawn(async move {
        let layout = ProjectLayout::from_root(&root);
        let res = autofill_partition_metadata(&layout.workspace_dir, &layout.config_dir, &part)
            .map(|r| format!("分区 {} 补齐完成：fsconfig +{}，contexts +{}", r.partition, r.added_fsconfig, r.added_contexts))
            .map_err(|e| e.to_string());
        finish_task(task_id, &ctx, res);
    });
    task_id
}

#[no_mangle]
pub unsafe extern "C" fn art_start_sparse_convert(
    input_path: *const c_char,
    output_path: *const c_char,
    to_sparse: bool,
) -> u64 {
    let (Ok(inp), Ok(out)) = (read_c_str(input_path), read_c_str(output_path)) else { return 0; };
    let title = if to_sparse { "RAW -> Sparse 转换" } else { "Sparse -> RAW 转换" };
    let (task_id, ctx) = make_task_context(title.to_string());
    runtime().spawn(async move {
        let res = if to_sparse {
            raw_to_sparse(&PathBuf::from(inp), &PathBuf::from(&out), 4096, &ctx)
        } else {
            sparse_to_raw(&PathBuf::from(inp), &PathBuf::from(&out), &ctx)
        }
        .map(|sz| format!("转换完成: {out} ({sz} bytes)"))
        .map_err(|e| e.to_string());
        finish_task(task_id, &ctx, res);
    });
    task_id
}

#[no_mangle]
pub unsafe extern "C" fn art_start_super_build(
    spec_json: *const c_char,
    settings_path: *const c_char,
) -> u64 {
    let (Ok(raw), Ok(sp)) = (read_c_str(spec_json), read_c_str(settings_path)) else { return 0; };
    let Ok(spec) = serde_json::from_str::<SuperBuildSpec>(&raw) else { return 0; };
    let (task_id, ctx) = make_task_context("暂存式 Super 镜像合成".to_string());
    runtime().spawn(async move {
        let tc = resolve_toolchain_from_settings(&sp);
        let res = build_super_staged(&spec, &tc, &ctx)
            .await
            .map(|p| format!("Super 合成成功: {}", p.display()))
            .map_err(|e| e.to_string());
        finish_task(task_id, &ctx, res);
    });
    task_id
}

#[no_mangle]
pub unsafe extern "C" fn art_start_avb_sign(
    req_json: *const c_char,
    settings_path: *const c_char,
) -> u64 {
    let (Ok(raw), Ok(sp)) = (read_c_str(req_json), read_c_str(settings_path)) else { return 0; };
    let Ok(req) = serde_json::from_str::<AvbSignRequest>(&raw) else { return 0; };
    let (task_id, ctx) = make_task_context(format!("AVB 签名 {}", req.partition_name));
    runtime().spawn(async move {
        let tc = resolve_toolchain_from_settings(&sp);
        let res = sign_image_avb(&req, &tc, &ctx).await.map_err(|e| e.to_string());
        finish_task(task_id, &ctx, res);
    });
    task_id
}

#[no_mangle]
pub unsafe extern "C" fn art_start_avb_erase_footer(image_path: *const c_char) -> u64 {
    let Ok(img) = read_c_str(image_path) else { return 0; };
    let (task_id, ctx) = make_task_context("擦除 AVB Footer".to_string());
    runtime().spawn(async move {
        let res = erase_avb_footer(&PathBuf::from(&img))
            .map(|len| format!("已去除 AVB Footer，镜像大小: {len} bytes"))
            .map_err(|e| e.to_string());
        finish_task(task_id, &ctx, res);
    });
    task_id
}

#[no_mangle]
pub unsafe extern "C" fn art_start_ota_patch(
    req_json: *const c_char,
    settings_path: *const c_char,
) -> u64 {
    let (Ok(raw), Ok(sp)) = (read_c_str(req_json), read_c_str(settings_path)) else { return 0; };
    let Ok(req) = serde_json::from_str::<OtaPatchRequest>(&raw) else { return 0; };
    let (task_id, ctx) = make_task_context("OTA 签名与修补".to_string());
    runtime().spawn(async move {
        let tc = resolve_toolchain_from_settings(&sp);
        let res = patch_ota(&req, &tc, &ctx).await.map_err(|e| e.to_string());
        finish_task(task_id, &ctx, res);
    });
    task_id
}

#[no_mangle]
pub extern "C" fn art_cancel_task(task_id: u64) -> bool {
    if let Some((_, token)) = tasks().remove(&task_id) {
        token.cancel();
        true
    } else {
        false
    }
}

#[no_mangle]
pub unsafe extern "C" fn art_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        let _ = CString::from_raw(ptr);
    }
}
