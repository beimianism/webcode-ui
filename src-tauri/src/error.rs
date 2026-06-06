//! 结构化错误类型 — 使用 thiserror 替代裸 String。
//!
//! 所有模块应返回 AppError 而非 String，以便调用方可以匹配和恢复。

use thiserror::Error;

/// 应用级错误枚举
#[derive(Error, Debug)]
pub enum AppError {
    /// LLM API 调用失败
    #[error("LLM 调用失败: {0}")]
    Llm(String),

    /// 工具执行失败
    #[error("工具 [{tool}] 执行失败: {message}")]
    Tool { tool: String, message: String },

    /// 路径超出工作区范围
    #[error("路径超出工作区: {path} (工作区: {workspace})")]
    PathEscape { path: String, workspace: String },

    /// 未配置 API 密钥
    #[error("未配置 API Key — 请在设置中配置")]
    NoApiKey,

    /// I/O 错误
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),

    /// JSON 序列化/反序列化错误
    #[error("JSON 错误: {0}")]
    Json(#[from] serde_json::Error),

    /// HTTP 请求错误
    #[error("HTTP 错误: {0}")]
    Http(String),

    /// 命令被安全策略拒绝
    #[error("安全策略拒绝: {0}")]
    SecurityDenied(String),
}

/// 便捷类型别名
pub type AppResult<T> = Result<T, AppError>;
