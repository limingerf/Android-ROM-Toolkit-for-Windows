use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// The headless Python backend is embedded into the Tauri executable by the
/// release workflow.  Keeping it inside the app is what makes a single
/// `android-rom-toolkit-tauri.exe` portable: there is no `art.exe` to find and
/// no Python installation to configure.
const EMBEDDED_BRIDGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/art-bridge.exe"));
const MIN_BRIDGE_BYTES: usize = 1_000_000;

struct JobState {
    child: Mutex<Option<Child>>,
}

fn looks_like_data_root(path: &Path) -> bool {
    path.join("art-res").is_dir()
        || fs::read_dir(path)
            .map(|entries| {
                entries.flatten().any(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("DNA_")
                })
            })
            .unwrap_or(false)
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
    let executable_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    // A portable drop-in has `art-res` and DNA projects beside the UI.  Check
    // that before the process working directory, otherwise launching from a
    // terminal that happens to sit in a source checkout silently uses the repo
    // instead of the folder the user actually double-clicked.
    if let Some(path) = &executable_dir {
        if looks_like_data_root(path) {
            return path.clone();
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
    executable_dir.unwrap_or_else(|| PathBuf::from("."))
}

fn python_exe() -> String {
    std::env::var("ART_PYTHON").unwrap_or_else(|_| "python".to_string())
}

/// Return true when `path` is the running Tauri executable.  This prevents the
/// old portable layout from launching itself when a user renames the UI exe to
/// `art.exe`: the process would recurse until Windows runs out of handles and
/// the window appears frozen.
fn is_current_executable(path: &Path) -> bool {
    let Ok(current) = std::env::current_exe() else {
        return false;
    };
    match (path.canonicalize(), current.canonicalize()) {
        (Ok(candidate), Ok(running)) => candidate == running,
        _ => path == current,
    }
}

/// Extract the embedded bridge once per app version and return its path.
fn embedded_bridge_path() -> Option<PathBuf> {
    if EMBEDDED_BRIDGE.len() < MIN_BRIDGE_BYTES {
        return None;
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let directory = base.join("AndroidRomToolkit").join("bridge");
    fs::create_dir_all(&directory).ok()?;
    let path = directory.join(format!(
        "art-bridge-{}-{}-{}.exe",
        env!("CARGO_PKG_VERSION"),
        env!("ART_BRIDGE_HASH"),
        EMBEDDED_BRIDGE.len()
    ));
    if let Ok(metadata) = fs::metadata(&path) {
        if metadata.len() == EMBEDDED_BRIDGE.len() as u64 {
            return Some(path);
        }
    }
    let temporary = directory.join(format!("art-bridge-{}.tmp", std::process::id()));
    fs::write(&temporary, EMBEDDED_BRIDGE).ok()?;
    let _ = fs::remove_file(&path);
    if fs::rename(&temporary, &path).is_err() {
        let _ = fs::remove_file(&temporary);
        return None;
    }
    Some(path)
}

/// Build the bridge process.  Four layouts are supported:
/// 1. ART_BRIDGE_EXE explicitly points at art.exe or a compatible bridge host.
/// 2. A source checkout has Scripts/tauri_bridge.py and runs it with Python.
/// 3. The release build embeds the headless bridge inside this executable.
/// 4. A legacy portable folder has a separate art.exe beside the UI; call its
///    --bridge entry point so no Python installation is required.
fn bridge_command(root: &Path) -> Result<Command, String> {
    let mut command;
    if let Ok(exe) = std::env::var("ART_BRIDGE_EXE") {
        let exe = PathBuf::from(exe);
        if is_current_executable(&exe) {
            return Err("ART_BRIDGE_EXE 指向了 Tauri 主程序本身，而不是 Python 桥接。请指向 art.exe 或取消该变量。".to_string());
        }
        if !exe.is_file() {
            return Err(format!("ART_BRIDGE_EXE 指定的文件不存在：{}", exe.display()));
        }
        command = Command::new(exe);
        command.arg("--bridge").arg("--root").arg(root);
    } else {
        let bridge = root.join("Scripts").join("tauri_bridge.py");
        if bridge.is_file() {
            command = Command::new(python_exe());
            command.arg(bridge);
            command.arg("--root").arg(root);
        } else if let Some(embedded) = embedded_bridge_path() {
            command = Command::new(embedded);
            command.arg("--bridge").arg("--root").arg(root);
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
                    "此安装缺少内置 Python 后端，也找不到 art.exe。请使用完整发行包，或把 art.exe 放在 {}",
                    art_exe.display()
                ));
            }
            if is_current_executable(&art_exe) {
                return Err(
                    "当前 art.exe 就是 Tauri 界面程序本身，不能作为 Python 后端启动。请恢复原版 art.exe，或使用内置后端的完整发行包。"
                        .to_string(),
                );
            }
            command = Command::new(art_exe);
            command.arg("--bridge").arg("--root").arg(root);
        }
    }
    command
        .env("ART_ROOT", root)
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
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
            let corner_preference: i32 = 2; // DWMWCP_ROUND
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
fn window_metrics(window: tauri::WebviewWindow) -> Result<Value, String> {
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let inner = window.inner_size().map_err(|e| e.to_string())?;
    let outer = window.outer_position().map_err(|e| e.to_string())?;
    Ok(json!({
        "scale_factor": scale,
        "width": inner.width as f64 / scale,
        "height": inner.height as f64 / scale,
        "x": outer.x as f64 / scale,
        "y": outer.y as f64 / scale
    }))
}

#[cfg(target_os = "windows")]
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, FindWindowExW, SetWindowPos, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOZORDER,
};

/// Resize the window from the DOM resize handles.  Calling this directly is
/// deliberately kept out of Tauri's native undecorated-resize loop: that loop
/// waits for WebView2's synchronous `put_Bounds`, which is what makes the
/// window edge fall behind the cursor.
#[tauri::command]
fn resize_window(
    window: tauri::WebviewWindow,
    width: f64,
    height: f64,
    x: Option<f64>,
    y: Option<f64>,
) -> Result<(), String> {
    let width = width.max(320.0);
    let height = height.max(240.0);
    #[cfg(target_os = "windows")]
    {
        let scale = window.scale_factor().map_err(|e| e.to_string())?;
        let hwnd = window.hwnd().map_err(|e| e.to_string())?;
        let mut flags = SWP_ASYNCWINDOWPOS | SWP_NOZORDER | SWP_NOACTIVATE;
        let (px, py) = match (x, y) {
            (Some(x), Some(y)) => (((x * scale).round()) as i32, ((y * scale).round()) as i32),
            _ => {
                flags |= SWP_NOMOVE;
                (0, 0)
            }
        };
        let w = ((width * scale).round()) as i32;
        let h = ((height * scale).round()) as i32;
        unsafe {
            SetWindowPos(
                hwnd.0 as windows_sys::Win32::Foundation::HWND,
                std::ptr::null_mut(),
                px,
                py,
                w,
                h,
                flags,
            );
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let (Some(x), Some(y)) = (x, y) {
            window
                .set_position(tauri::LogicalPosition::new(x, y))
                .map_err(|e| e.to_string())?;
        }
        window
            .set_size(tauri::LogicalSize::new(width, height))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn set_window_theme(_window: tauri::WebviewWindow, _theme: String) -> Result<(), String> {
    // The app paints an opaque full-bleed gradient, so DWM acrylic was never
    // visible.  Keeping it enabled made every window resize recomposite a
    // blurred backdrop across the whole WebView2 surface, which is extremely
    // slow on Windows.  Rounded corners are handled natively by DWM below.
    #[cfg(target_os = "windows")]
    {
        set_rounded_window_frame(&_window);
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

/// Tauri creates a `TAURI_DRAG_RESIZE_BORDERS` child for undecorated windows.
/// That child starts the native modal sizing loop, which blocks on WebView2's
/// `put_Bounds` and makes the frame lag behind the cursor.  The DOM resize
/// handles in the frontend replace it, so remove the native helper.
#[cfg(target_os = "windows")]
fn remove_native_resize_helper(window: &tauri::WebviewWindow) {
    let Ok(hwnd) = window.hwnd() else { return };
    let class: Vec<u16> = "TAURI_DRAG_RESIZE_BORDERS\0".encode_utf16().collect();
    let name: Vec<u16> = "TAURI_DRAG_RESIZE_WINDOW\0".encode_utf16().collect();
    unsafe {
        let child = FindWindowExW(
            hwnd.0 as windows_sys::Win32::Foundation::HWND,
            std::ptr::null_mut(),
            class.as_ptr(),
            name.as_ptr(),
        );
        if !child.is_null() {
            DestroyWindow(child);
        }
    }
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
                disable_webview_browser_ui(&window);
                set_rounded_window_frame(&window);
                remove_native_resize_helper(&window);
                center_main_window(&window);

                let center_window = window.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    center_main_window(&center_window);
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            art_call,
            start_job,
            cancel_job,
            open_local_path,
            window_metrics,
            resize_window,
            set_window_theme
        ])
        .run(tauri::generate_context!())
        .expect("error while running A.R.T Tauri application");
}
