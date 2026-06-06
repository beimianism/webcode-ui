//! LLM 客户端抽象层 — 支持工具调用的流式对话接口。
//!
//! 核心设计：
//! - LlmClient trait: 统一的流式对话接口，调用方可注入工具定义
//! - DeepSeekClient:  通过 reqwest + SSE 实现，含工具调用解析
//! - StreamEvent:     流事件枚举（文本、工具调用、用量、完成、错误）
//!
//! 工具调用在 SSE delta 中逐步到达，客户端用 HashMap 累积后统一发送。

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;
use std::collections::HashMap;
use crate::tools::{ToolCall, ToolCallFunction, ToolDef};

// ── 消息与事件类型 ────────────────────────────────────────

/// OpenAI 兼容的对话消息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    /// LLM 请求的工具调用（assistant 角色）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    /// 工具执行结果的关联 ID（tool 角色）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl ChatMessage {
    pub fn user(c: &str) -> Self { Self { role: "user".into(), content: Some(c.into()), tool_calls: None, tool_call_id: None } }
    pub fn assistant(c: &str) -> Self { Self { role: "assistant".into(), content: Some(c.into()), tool_calls: None, tool_call_id: None } }
    pub fn system(c: &str) -> Self { Self { role: "system".into(), content: Some(c.into()), tool_calls: None, tool_call_id: None } }
    /// 工具执行结果消息
    pub fn tool_result(id: &str, result: &str) -> Self { Self { role: "tool".into(), content: Some(result.into()), tool_calls: None, tool_call_id: Some(id.into()) } }
    /// 含工具调用的 assistant 消息（无文本内容）
    pub fn tool_calls_msg(calls: Vec<ToolCall>) -> Self { Self { role: "assistant".into(), content: None, tool_calls: Some(calls), tool_call_id: None } }
}

/// 流式事件 — 从 LLM 客户端推送给调用方
#[derive(Debug, Clone)]
pub enum StreamEvent {
    /// 文本增量
    Delta { content: String },
    /// 完整的工具调用列表（流结束后合并发送）
    ToolCalls { calls: Vec<ToolCall> },
    /// Token 用量统计
    Usage { input_tokens: u32, output_tokens: u32, cache_hit_tokens: u32 },
    /// 流结束
    Done,
    /// 错误
    Error { message: String },
}

// ── LLM 客户端 trait ──────────────────────────────────────

/// 统一的流式对话接口
#[async_trait]
pub trait LlmClient: Send + Sync + 'static {
    /// 发送消息并流式接收响应。可传入工具定义以启用 function calling。
    async fn stream_chat(&self, messages: Vec<ChatMessage>, tools: Option<Vec<ToolDef>>) -> Result<mpsc::Receiver<StreamEvent>, String>;
}

// ── DeepSeek 实现 ─────────────────────────────────────────

/// 通过 DeepSeek API 实现 LlmClient
pub struct DeepSeekClient {
    pub endpoint: String,
    pub api_key: String,
    pub model: String,
}

#[async_trait]
impl LlmClient for DeepSeekClient {
    async fn stream_chat(&self, messages: Vec<ChatMessage>, tools: Option<Vec<ToolDef>>) -> Result<mpsc::Receiver<StreamEvent>, String> {
        let (tx, rx) = mpsc::channel::<StreamEvent>(128);
        let (api_key, endpoint, model) = (self.api_key.clone(), self.endpoint.clone(), self.model.clone());

        // 在 tokio 任务中执行 HTTP 请求和 SSE 解析
        tokio::spawn(async move {
            // 构建请求体
            let mut body = serde_json::json!({
                "model": model, "messages": messages, "max_tokens": 4096, "temperature": 0.7,
                "stream": true, "stream_options": { "include_usage": true }
            });
            if let Some(ref t) = tools { body["tools"] = serde_json::to_value(t).unwrap(); }

            let client = reqwest::Client::new();
            let resp = match client.post(&endpoint).header("Authorization", format!("Bearer {api_key}"))
                .header("Content-Type", "application/json").json(&body).send().await
            {
                Ok(r) => r,
                Err(e) => { let _ = tx.send(StreamEvent::Error { message: e.to_string() }).await; return; }
            };
            if !resp.status().is_success() {
                let s = resp.status().as_u16();
                let b = resp.text().await.unwrap_or_else(|_| "(无法读取响应体)".into());
                let b = if b.len() > 500 { format!("{}...", &b[..500]) } else { b };
                let _ = tx.send(StreamEvent::Error { message: format!("HTTP {s}: {b}") }).await; return;
            }

            // 解析 SSE 流（跳过注释行和空行）
            let mut stm = resp.bytes_stream();
            let mut tc_acc: HashMap<usize, ToolCallAccum> = HashMap::new();
            use futures::StreamExt;
            while let Some(c) = stm.next().await {
                let c = match c { Ok(x) => x, Err(_) => continue };
                let text = String::from_utf8_lossy(&c);
                for line in text.lines() {
                    let line = line.trim();
                    if line.is_empty() || line.starts_with(':') || line == "data: [DONE]" { continue }
                    if let Some(d) = line.strip_prefix("data: ") {
                        let Ok(v) = serde_json::from_str::<Value>(d) else { continue };
                        // 解析 usage 数据
                        if let Some(u) = v.get("usage") {
                            let it = u.get("prompt_tokens").and_then(|x|x.as_u64()).unwrap_or(0) as u32;
                            let ot = u.get("completion_tokens").and_then(|x|x.as_u64()).unwrap_or(0) as u32;
                            let ch = u.get("prompt_cache_hit_tokens").and_then(|x|x.as_u64()).unwrap_or(0) as u32;
                            let _ = tx.send(StreamEvent::Usage { input_tokens: it, output_tokens: ot, cache_hit_tokens: ch }).await;
                        }
                        // 解析文本增量和工具调用
                        if let Some(chs) = v.get("choices").and_then(|x|x.as_array()) {
                            for c in chs {
                                if let Some(ct) = c.get("delta").and_then(|x|x.get("content")).and_then(|x|x.as_str()) {
                                    if !ct.is_empty() { let _ = tx.send(StreamEvent::Delta { content: ct.into() }).await; }
                                }
                                // 累积流式工具调用（以 index 为键）
                                if let Some(tcs) = c.get("delta").and_then(|x|x.get("tool_calls")).and_then(|x|x.as_array()) {
                                    for tc in tcs {
                                        let idx = tc.get("index").and_then(|x|x.as_u64()).unwrap_or(0) as usize;
                                        let id = tc.get("id").and_then(|x|x.as_str()).unwrap_or("").into();
                                        let func = tc.get("function");
                                        let name = func.and_then(|x|x.get("name")).and_then(|x|x.as_str()).unwrap_or("");
                                        let args = func.and_then(|x|x.get("arguments")).and_then(|x|x.as_str()).unwrap_or("");
                                        let e = tc_acc.entry(idx).or_insert_with(|| ToolCallAccum { id, name: String::new(), arguments: String::new() });
                                        // 跳过空更新（防止覆盖已有数据）
                                        if !e.name.is_empty() && name.is_empty() { continue; }
                                        if !name.is_empty() { e.name = name.into(); }
                                        if !args.is_empty() { e.arguments.push_str(args); }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // 流结束后发送合并的工具调用
            if !tc_acc.is_empty() {
                let calls: Vec<_> = tc_acc.into_values().map(|a| ToolCall {
                    id: a.id, call_type: "function".into(),
                    function: ToolCallFunction { name: a.name, arguments: a.arguments },
                }).collect();
                let _ = tx.send(StreamEvent::ToolCalls { calls }).await;
            }
            let _ = tx.send(StreamEvent::Done).await;
        });
        Ok(rx)
    }
}

/// 流式工具调用的累积器（以 index 为键）
struct ToolCallAccum { id: String, name: String, arguments: String }