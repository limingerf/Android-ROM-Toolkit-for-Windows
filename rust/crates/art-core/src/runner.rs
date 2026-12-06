//! 统一外部工具链子进程调度器：
//! - Windows 下设置 CREATE_NO_WINDOW，避免弹出黑框
//! - 实时按行流式转发 stdout/stderr 到 TaskEvent::Log
//! - 响应 CancellationToken 立即终止子进程

use crate::task::TaskContext;
use crate::{ArtError, ArtResult};
use std::path::Path;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub async fn run_command_streaming(
    program: &Path,
    args: &[String],
    cwd: Option<&Path>,
    ctx: &TaskContext,
) -> ArtResult<i32> {
    ctx.log(
        "INFO",
        format!("执行: {} {}", program.display(), args.join(" ")),
    );

    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn().map_err(|e| {
        ArtError::Toolchain(format!("启动 {} 失败: {e}", program.display()))
    })?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let ctx_out = ctx.clone();
    let out_task = tokio::spawn(async move {
        if let Some(s) = stdout {
            let mut lines = BufReader::new(s).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    ctx_out.log("INFO", line);
                }
            }
        }
    });

    let ctx_err = ctx.clone();
    let err_task = tokio::spawn(async move {
        if let Some(s) = stderr {
            let mut lines = BufReader::new(s).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    ctx_err.log("WARN", line);
                }
            }
        }
    });

    let status = tokio::select! {
        _ = ctx.token.cancelled() => {
            let _ = child.kill().await;
            return Err(ArtError::Cancelled);
        }
        res = child.wait() => res?,
    };

    let _ = out_task.await;
    let _ = err_task.await;

    let code = status.code().unwrap_or(-1);
    if code != 0 {
        return Err(ArtError::Toolchain(format!(
            "{} 退出码异常: {code}",
            program.display()
        )));
    }
    Ok(code)
}
