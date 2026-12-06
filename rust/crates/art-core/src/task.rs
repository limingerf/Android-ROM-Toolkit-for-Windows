use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TaskEvent {
    Started { task_id: u64, title: String },
    Progress { task_id: u64, percent: u8, stage: String },
    Log { task_id: u64, level: String, message: String },
    Completed { task_id: u64, summary: String },
    Failed { task_id: u64, error: String },
    Cancelled { task_id: u64 },
}

pub type EventSink = Arc<dyn Fn(TaskEvent) + Send + Sync>;

#[derive(Clone)]
pub struct TaskContext {
    pub task_id: u64,
    pub token: CancellationToken,
    sink: EventSink,
}

impl TaskContext {
    pub fn new(task_id: u64, token: CancellationToken, sink: EventSink) -> Self {
        Self { task_id, token, sink }
    }

    pub fn noop() -> Self {
        Self {
            task_id: 0,
            token: CancellationToken::new(),
            sink: Arc::new(|_| {}),
        }
    }

    pub fn emit(&self, event: TaskEvent) {
        (self.sink)(event);
    }

    pub fn progress(&self, percent: u8, stage: impl Into<String>) {
        self.emit(TaskEvent::Progress {
            task_id: self.task_id,
            percent: percent.min(100),
            stage: stage.into(),
        });
    }

    pub fn log(&self, level: &str, message: impl Into<String>) {
        self.emit(TaskEvent::Log {
            task_id: self.task_id,
            level: level.to_string(),
            message: message.into(),
        });
    }

    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }
}
