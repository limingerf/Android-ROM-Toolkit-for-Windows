use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

struct JobState {
    child: Mutex<Option<Child>>,
}

/// The directory that owns DNA_* projects and art-res.  ART_ROOT wins so the
/// portable build can keep its data next to the executable while the source
/// checkout still works from `tauri-ui` during development.
fn find_repo_root() -> PathBuf {
    if let Ok(env_root) = std::env::var("ART_ROOT") {
        let path = PathBuf::from(env_root);
        if path.is_dir() {
            return path;
        }
    }
    let mut current = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    for _ in 0..6 {
        if current.join("Scripts").join("tauri_bridge.py").exists() {
            return current;
        }
        if !current.pop() {
            break;
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn python_exe() -> String {
    std::env::var("ART_PYTHON").unwrap_or_else(|_| "python".to_string())
}

/// Build the bridge process.  Three layouts are supported:
/// 1. ART_BRIDGE_EXE explicitly points at art.exe or a compatible bridge host.
/// 2. A source checkout has Scripts/tauri_bridge.py and runs it with Python.
/// 3. A portable folder has art.exe beside the Tauri executable; call its
///    --bridge entry point so no Python installation is required.
fn bridge_command(root: &Path) -> Result<Command, String> {
    let mut command;
    if let Ok(exe) = std::env::var("ART_BRIDGE_EXE") {
        command = Command::new(exe);
        command.arg("--bridge").arg("--root").arg(root);
    } else {
        let bridge = root.join("Scripts").join("tauri_bridge.py");
        if bridge.is_file() {
            command = Command::new(python_exe());
            command.arg(bridge);
        } else {
            let art_exe = std::env::var("ART_EXE")
                .map(PathBuf::from)
                .unwrap_or_else(|_| {
                    std::env::current_exe()
                        .ok()
                        .and_then(|path| path.parent().map(|parent| parent.join("art.exe")))
                        .unwrap_or_else(|| PathBuf::from("art.exe"))
                });
            if !art_exe.is_file() {
                return Err(format!(
                    "找不到 Python 桥接或 art.exe。请设置 ART_PYTHON/ART_BRIDGE_EXE，或把 art.exe 放在 {}",
                    art_exe.display()
                ));
            }
            command = Command::new(art_exe);
            command.arg("--bridge").arg("--root").arg(root);
        }
    }
    command
        .env("ART_ROOT", root)
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(target_os = "windows")]
    command.creation_flags(CREATE_NO_WINDOW);

    Ok(command)
}

#[tauri::command]
fn art_call(action: String, params: Value) -> Result<Value, String> {
    let root = find_repo_root();
    let mut cmd = bridge_command(&root)?;
    let mut child = cmd.spawn().map_err(|e| format!("无法启动 Python 桥接: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let req = json!({ "action": action, "params": params }).to_string();
        stdin.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let parsed: Value = serde_json::from_str(&stdout)
        .map_err(|e| format!("解析 Python 返回失败: {e} | {stdout}"))?;
    if parsed.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        Ok(parsed.get("data").cloned().unwrap_or(Value::Null))
    } else {
        Err(parsed
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("未知错误")
            .to_string())
    }
}

#[tauri::command]
fn start_job(
    app: AppHandle,
    state: State<'_, JobState>,
    operation: String,
    job_params: Value,
) -> Result<(), String> {
    {
        let guard = state.child.lock().map_err(|e| e.to_string())?;
        if guard.is_some() {
            return Err("已有后台任务正在运行，请等待完成或先取消".to_string());
        }
    }

    let root = find_repo_root();
    let mut cmd = bridge_command(&root)?;
    let mut child = cmd.spawn().map_err(|e| format!("启动后台任务失败: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let req = json!({
            "action": "run_job_stream",
            "params": { "operation": operation, "job_params": job_params }
        })
        .to_string();
        stdin.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    }

    let stdout = child.stdout.take().ok_or("无法读取任务输出流")?;
    {
        let mut guard = state.child.lock().map_err(|e| e.to_string())?;
        *guard = Some(child);
    }

    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let ev: Value = serde_json::from_str(trimmed)
                .unwrap_or_else(|_| json!({ "event": "log", "message": trimmed }));
            let _ = app.emit("art-event", ev);
        }
        if let Some(st) = app.try_state::<JobState>() {
            if let Ok(mut guard) = st.child.lock() {
                if let Some(mut c) = guard.take() {
                    let _ = c.wait();
                }
            }
        }
    });

    Ok(())
}

#[tauri::command]
fn cancel_job(state: State<'_, JobState>) -> Result<(), String> {
    let mut guard = state.child.lock().map_err(|e| e.to_string())?;
    if let Some(mut child) = guard.take() {
        let _ = child.kill();
    }
    Ok(())
}

#[tauri::command]
fn open_local_path(path: String) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer")
            .arg(&path)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new("xdg-open")
            .arg(&path)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn set_rounded_window_frame(window: &tauri::WebviewWindow) {
    use std::ffi::c_void;

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut c_void,
            attribute: u32,
            value: *const c_void,
            size: u32,
        ) -> i32;
    }

        if let Ok(hwnd) = window.hwnd() {
            let hwnd = hwnd.0 as *mut c_void;
            let corner_preference: i32 = 1; // DWMWCP_DONOTROUND: clip with SetWindowRgn instead
            let border_color: u32 = 0xFFFF_FFFE; // DWMWA_COLOR_NONE
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                33, // DWMWA_WINDOW_CORNER_PREFERENCE
                &corner_preference as *const _ as *const c_void,
                std::mem::size_of::<i32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                34, // DWMWA_BORDER_COLOR
                &border_color as *const _ as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

#[cfg(target_os = "windows")]
fn apply_rounded_window_region(window: &tauri::WebviewWindow) {
    use std::ffi::c_void;

    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
        fn SetWindowRgn(hwnd: *mut c_void, region: *mut c_void, redraw: i32) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateRoundRectRgn(
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
            width: i32,
            height: i32,
        ) -> *mut c_void;
        fn DeleteObject(object: *mut c_void) -> i32;
    }

    if let Ok(hwnd) = window.hwnd() {
        let hwnd = hwnd.0 as *mut c_void;
        unsafe {
            let mut rect = Rect { left: 0, top: 0, right: 0, bottom: 0 };
            if GetWindowRect(hwnd, &mut rect) == 0 {
                return;
            }
            let width = rect.right - rect.left;
            let height = rect.bottom - rect.top;
            if width <= 0 || height <= 0 {
                return;
            }
            // CSS uses 16 logical pixels; convert to physical pixels for the
            // window region so the transparent notch and the window shape match.
            let scale = window.scale_factor().unwrap_or(1.0);
            let radius = ((16.0 * scale).round() as i32).max(8);
            let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, radius * 2, radius * 2);
            if !region.is_null() && SetWindowRgn(hwnd, region, 1) == 0 {
                let _ = DeleteObject(region);
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn center_main_window(window: &tauri::WebviewWindow) {
    use std::ffi::c_void;

    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
        fn GetSystemMetrics(index: i32) -> i32;
        fn SetWindowPos(
            hwnd: *mut c_void,
            insert_after: *mut c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
    }

    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;

    if let Ok(hwnd) = window.hwnd() {
        let hwnd = hwnd.0 as *mut c_void;
        unsafe {
            let mut rect = Rect { left: 0, top: 0, right: 0, bottom: 0 };
            if GetWindowRect(hwnd, &mut rect) != 0 {
                let width = rect.right - rect.left;
                let height = rect.bottom - rect.top;
                let screen_width = GetSystemMetrics(SM_CXSCREEN);
                let screen_height = GetSystemMetrics(SM_CYSCREEN);
                let x = (screen_width - width) / 2;
                let y = (screen_height - height) / 2;
                let _ = SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }
}

#[tauri::command]
fn set_window_theme(window: tauri::WebviewWindow, theme: String) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let tint = if theme == "dark" {
            (12, 18, 30, 96)
        } else {
            (255, 255, 255, 42)
        };
        window_vibrancy::apply_acrylic(&window, Some(tint)).map_err(|e| e.to_string())?;
        set_rounded_window_frame(&window);
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn disable_webview_browser_ui(window: &tauri::WebviewWindow) {
    let _ = window.with_webview(|webview| unsafe {
        if let Ok(core) = webview.controller().CoreWebView2() {
            if let Ok(settings) = core.Settings() {
                let _ = settings.SetAreDefaultContextMenusEnabled(false);
                let _ = settings.SetAreDevToolsEnabled(false);
            }
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(JobState {
            child: Mutex::new(None),
        })
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            #[cfg(target_os = "windows")]
            if let Some(window) = app.get_webview_window("main") {
                let _ = window_vibrancy::apply_acrylic(&window, Some((255, 255, 255, 42)));
                disable_webview_browser_ui(&window);
                set_rounded_window_frame(&window);
                apply_rounded_window_region(&window);
                center_main_window(&window);

                let center_window = window.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    center_main_window(&center_window);
                });

                let region_window = window.clone();
                window.on_window_event(move |event| {
                    if matches!(
                        event,
                        tauri::WindowEvent::Resized(_) | tauri::WindowEvent::ScaleFactorChanged { .. }
                    ) {
                        apply_rounded_window_region(&region_window);
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            art_call,
            start_job,
            cancel_job,
            open_local_path,
            set_window_theme
        ])
        .run(tauri::generate_context!())
        .expect("error while running A.R.T Tauri application");
}
