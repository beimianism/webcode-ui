//! Agent 循环编排 — 独立的 deep module。
//!
//! 接口：run_agent_loop(config, tx)
//!   - config: 包含 API 配置、工作区、对话历史
//!   - tx:     SSE 事件发送通道
//!
//! 实现：
//!   - 最多 15 轮 LLM ↔ 工具调用
//!   - 最多 5 次错误上限
//!   - 连续相同工具调用检测（防死循环）
//!   - 实时推送 delta / tool_start / tool_end / usage 事件

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use crate::llm::{ChatMessage, DeepSeekClient, LlmClient, StreamEvent as LlmEvent};
use crate::state::{MonitorSnapshot, Pricing};
use crate::tools::{self, ToolCall};

/// Agent 运行配置
pub struct AgentConfig {
    pub api_key: String,
    pub endpoint: String,
    pub model: String,
    pub workspace: PathBuf,
    pub pricing: Pricing,
    pub snapshot: Arc<Mutex<MonitorSnapshot>>,
    pub user_messages: Vec<ChatMessage>,
}

/// 错误上限
const MAX_ERRORS: u32 = 5;

/// Agent 系统提示词 — 统一管理，避免前后端重复硬编码
pub const AGENT_SYSTEM_PROMPT: &str = "\
你是编程助手。工作区: '{workspace}'。\
工具: read_file, write_file, list_dir, exec_shell, grep_files。\
用工具完成任务。收到工具结果后分析并继续。回答简洁。";

/// 根据工作区路径构造系统消息
pub fn system_message(workspace: &str) -> ChatMessage {
    ChatMessage::system(&AGENT_SYSTEM_PROMPT.replace("{workspace}", workspace))
}

/// Agent 循环入口
pub async fn run_agent_loop(config: AgentConfig, tx: mpsc::Sender<axum::response::sse::Event>) {
    let client = DeepSeekClient {
        endpoint: config.endpoint,
        api_key: config.api_key,
        model: config.model,
    };
    let tools = tools::agent_tools();

    let mut messages = vec![system_message(&config.workspace.display().to_string())];
    for m in &config.user_messages {
        if m.role == "user" {
            messages.push(ChatMessage::user(m.content.as_deref().unwrap_or("")));
        } else if m.role == "assistant" {
            messages.push(ChatMessage::assistant(m.content.as_deref().unwrap_or("")));
        }
    }

    let mut error_count: u32 = 0;
    let mut last_call_sig: Option<String> = None;
    let mut repeat_count: u32 = 0;

    for _turn in 0..15 {
        if error_count >= MAX_ERRORS {
            let _ = tx.send(ev_err_event(format!("已达到最大错误次数 ({MAX_ERRORS})，停止。"))).await;
            let _ = tx.send(ev_done()).await;
            return;
        }

        let mut stream = match client.stream_chat(messages.clone(), Some(tools.clone())).await {
            Ok(s) => s,
            Err(e) => {
                error_count += 1;
                let _ = tx.send(ev_err_event(format!("LLM 调用失败 ({error_count}/{MAX_ERRORS}): {e}"))).await;
                if error_count >= MAX_ERRORS {
                    let _ = tx.send(ev_done()).await;
                    return;
                }
                continue;
            }
        };

        let mut tc: Vec<ToolCall> = Vec::new();
        while let Some(e) = stream.recv().await {
            match e {
                LlmEvent::Delta { content } => {
                    let _ = tx.send(ev("delta", &sse_event::Ev::Delta { content })).await;
                }
                LlmEvent::ToolCalls { calls } => tc = calls,
                LlmEvent::Usage { input_tokens, output_tokens, cache_hit_tokens } => {
                    let (ti, to, tca, cost, t) = {
                        if let Ok(mut s) = config.snapshot.lock() {
                            s.add_usage(input_tokens, output_tokens, cache_hit_tokens, &config.pricing);
                            (s.input_tokens, s.output_tokens, s.cached_tokens, s.cost_usd, s.turns)
                        } else {
                            (input_tokens as u64, output_tokens as u64, cache_hit_tokens as u64, 0.0, 0)
                        }
                    };
                    let _ = tx.send(ev("usage", &sse_event::Ev::Usage {
                        input_tokens, output_tokens, cache_hit_tokens,
                        total_input_tokens: ti, total_output_tokens: to,
                        total_cached_tokens: tca, total_cost_usd: cost, turns: t,
                    })).await;
                }
                LlmEvent::Done => {}
                LlmEvent::Error { message } => {
                    error_count += 1;
                    let _ = tx.send(ev_err_event(format!("{message} ({error_count}/{MAX_ERRORS})"))).await;
                    if error_count >= MAX_ERRORS {
                        let _ = tx.send(ev_done()).await;
                        return;
                    }
                }
            }
        }

        if tc.is_empty() {
            let _ = tx.send(ev_done()).await;
            break;
        }

        // 重复尝试检测
        let curr_sig = tool_call_signature(&tc);
        if Some(&curr_sig) == last_call_sig.as_ref() {
            repeat_count += 1;
            if repeat_count >= MAX_ERRORS {
                let _ = tx.send(ev_err_event(format!(
                    "相同工具调用已重复 {repeat_count} 次（上限 {MAX_ERRORS}），停止。"
                ))).await;
                let _ = tx.send(ev_done()).await;
                return;
            }
        } else {
            repeat_count = 0;
        }
        last_call_sig = Some(curr_sig);

        messages.push(ChatMessage::tool_calls_msg(tc.clone()));
        for t in &tc {
            let _ = tx.send(ev("tool_start", &sse_event::Ev::ToolStart {
                name: t.function.name.clone(),
            })).await;
            let r = tools::execute(&t.function.name, &t.function.arguments, &config.workspace);
            let _ = tx.send(ev("tool_end", &sse_event::Ev::ToolEnd {
                name: t.function.name.clone(),
                result: truncate(&r, 2000),
            })).await;
            messages.push(ChatMessage::tool_result(&t.id, &r));
        }
    }
}

// ── 辅助函数 ──────────────────────────────────────────────

fn tool_call_signature(tc: &[ToolCall]) -> String {
    let mut parts: Vec<String> = tc.iter()
        .map(|t| format!("{}:{}", t.function.name, t.function.arguments))
        .collect();
    parts.sort();
    parts.join("||")
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.into();
    }
    // 在 UTF-8 字符边界处截断，避免截断多字节字符
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

use axum::response::sse;

fn ev(name: &str, d: &sse_event::Ev) -> sse::Event {
    sse::Event::default().event(name).json_data(d).unwrap()
}

fn ev_done() -> sse::Event {
    ev("done", &sse_event::Ev::Done)
}

fn ev_err_event(message: String) -> sse::Event {
    ev("error", &sse_event::Ev::Error { message })
}

/// SSE 事件枚举（与 server.rs 共用）
pub mod sse_event {
    use serde::Serialize;

    #[derive(Debug, Serialize, Clone)]
    #[serde(tag = "type")]
    pub enum Ev {
        #[serde(rename = "delta")] Delta { content: String },
        #[serde(rename = "tool_start")] ToolStart { name: String },
        #[serde(rename = "tool_end")] ToolEnd { name: String, result: String },
        #[serde(rename = "usage")] Usage {
            input_tokens: u32, output_tokens: u32, cache_hit_tokens: u32,
            total_input_tokens: u64, total_output_tokens: u64, total_cached_tokens: u64,
            total_cost_usd: f64, turns: u64,
        },
        #[serde(rename = "done")] Done,
        #[serde(rename = "error")] Error { message: String },
    }
}

// ═══════════════════════════════════════════════════════════
// 单元测试
// ═══════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{ToolCall, ToolCallFunction};

    #[test]
    fn test_tool_call_signature_order_independent() {
        let calls = vec![
            ToolCall { id: "1".into(), call_type: "function".into(),
                function: ToolCallFunction { name: "read".into(), arguments: r#"{"path":"b"}"#.into() }},
            ToolCall { id: "2".into(), call_type: "function".into(),
                function: ToolCallFunction { name: "grep".into(), arguments: r#"{"pattern":"x"}"#.into() }},
        ];
        let sig1 = tool_call_signature(&calls);

        // 反转顺序
        let calls2 = vec![calls[1].clone(), calls[0].clone()];
        let sig2 = tool_call_signature(&calls2);

        assert_eq!(sig1, sig2, "签名应与顺序无关");
    }

    #[test]
    fn test_tool_call_signature_different() {
        let a = vec![ToolCall { id: "1".into(), call_type: "function".into(),
            function: ToolCallFunction { name: "read".into(), arguments: r#"{"path":"a"}"#.into() }}];
        let b = vec![ToolCall { id: "2".into(), call_type: "function".into(),
            function: ToolCallFunction { name: "read".into(), arguments: r#"{"path":"b"}"#.into() }}];
        assert_ne!(tool_call_signature(&a), tool_call_signature(&b));
    }

    #[test]
    fn test_truncate_short() {
        assert_eq!(truncate("hello", 100), "hello");
    }

    #[test]
    fn test_truncate_long() {
        let s = truncate("hello world this is a long string", 10);
        assert!(s.starts_with("hello worl"), "应截断并追加 ...");
        assert!(s.ends_with("..."), "应以 ... 结尾");
    }

    #[test]
    fn test_sse_event_serialization() {
        let ev = sse_event::Ev::Delta { content: "hi".into() };
        let json = serde_json::to_string(&ev).unwrap();
        assert!(json.contains(r#""type":"delta""#));
        assert!(json.contains("hi"));
    }
}