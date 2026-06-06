//! axum HTTP 服务 — 聊天 Web UI、Agent 循环、SSE 流式、用量查询。
//!
//! 路由：
//!   GET  /           → 聊天 HTML 界面
//!   POST /api/chat   → Agent 对话（SSE 流式 + 工具调用循环）
//!   GET  /api/usage  → Token 统计快照
//!   POST /api/config  → 设置 API 密钥
//!
//! Agent 循环（每条用户消息最多 15 轮）：
//!   1. 构建 system prompt + 对话历史
//!   2. 发送给 LLM（携带工具定义）
//!   3. 接收流式响应：文本直接推送给客户端，工具调用则执行后追加为消息
//!   4. 无工具调用 → 结束；有工具调用 → 继续循环

use axum::{extract::State, response::{sse, Json, Html, Sse}, routing::{get, post}, Router};
use serde::{Deserialize, Serialize};
use std::{convert::Infallible, env, path::PathBuf, pin::Pin, sync::{Arc, Mutex}, sync::atomic::{AtomicBool, Ordering}, task::{Context, Poll}};
use tokio::sync::mpsc;
use tower_http::cors::CorsLayer;
use crate::agent::{self, AgentConfig};
use crate::llm::ChatMessage;
use crate::state::{AppConfig, MonitorSnapshot, APP_PORT};

// ── HTTP 服务状态 ────────────────────────────────────────

/// axum 的共享状态，包含配置和监控快照
pub struct HttpState {
    pub config: Arc<Mutex<AppConfig>>,
    pub snapshot: Arc<Mutex<MonitorSnapshot>>,
    pub monitor_toggle: Arc<AtomicBool>,
}
impl HttpState {
    pub fn new(config: Arc<Mutex<AppConfig>>, snapshot: Arc<Mutex<MonitorSnapshot>>, monitor_toggle: Arc<AtomicBool>) -> Self {
        Self { config, snapshot, monitor_toggle }
    }
}

// ── 请求/响应类型 ─────────────────────────────────────────

/// 单条消息最大长度（字符数）
const MAX_MSG_LEN: usize = 32_000;
#[derive(Debug, Deserialize)] struct ChatReq { messages: Vec<ChatMsg>, workspace: Option<String> }
#[derive(Debug, Serialize, Deserialize, Clone)] struct ChatMsg { role: String, content: String }
#[derive(Debug, Deserialize)] struct ConfigReq {
    api_key: Option<String>,
    api_endpoint: Option<String>,
    model: Option<String>,
}

/// SSE 事件类型 — 与 agent 模块共用
type Ev = agent::sse_event::Ev;

// ── 路由构建 ──────────────────────────────────────────────

/// 构建 axum Router
pub fn router(st: Arc<HttpState>) -> Router {
    Router::new().route("/", get(page)).route("/api/chat", post(chat)).route("/api/usage", get(usage))
        .route("/api/config", get(get_config).post(config))
        .route("/api/monitor/toggle", post(toggle_monitor))
        .route("/api/models", get(get_models))
        .layer(CorsLayer::permissive()).with_state(st)
}

/// 在独立线程中启动 HTTP 服务器（拥有自己的 Tokio runtime）
pub fn spawn_server(state: Arc<HttpState>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().expect("tokio");
        rt.block_on(async {
            let a = format!("127.0.0.1:{APP_PORT}");
            if let Ok(l) = tokio::net::TcpListener::bind(&a).await {
                tracing::info!("Agent 就绪 — http://{a}");
                axum::serve(l, router(state)).await.ok();
            } else { tracing::error!("端口 {APP_PORT} 不可用"); }
        });
    })
}

// ── 请求处理器 ────────────────────────────────────────────

/// 返回聊天 HTML（编译时嵌入二进制）
async fn page() -> Html<&'static str> { Html(include_str!("../../web/index.html")) }
/// 返回当前 token 统计
async fn usage(State(st): State<Arc<HttpState>>) -> Json<MonitorSnapshot> { Json(st.snapshot.lock().unwrap().clone()) }

/// 获取完整配置（不含密钥明文）
async fn get_config(State(st): State<Arc<HttpState>>) -> Json<serde_json::Value> {
    let c = st.config.lock().unwrap();
    Json(serde_json::json!({
        "configured": !c.api_key.is_empty(),
        "api_endpoint": c.api_endpoint,
        "model": c.model,
        "has_key": !c.api_key.is_empty(),
    }))
}

/// 设置 API 密钥及配置
async fn config(State(st): State<Arc<HttpState>>, Json(cfg): Json<ConfigReq>) -> Json<serde_json::Value> {
    let mut c = st.config.lock().unwrap();
    if let Some(k) = cfg.api_key.filter(|k| !k.is_empty()) { c.api_key = k; }
    if let Some(ep) = cfg.api_endpoint.filter(|e| !e.is_empty()) { c.api_endpoint = ep; }
    if let Some(m) = cfg.model.filter(|m| !m.is_empty()) { c.model = m; }
    Json(serde_json::json!({
        "configured": !c.api_key.is_empty(),
        "api_endpoint": c.api_endpoint,
        "model": c.model,
    }))
}

/// Web 界面请求切换监控面板
async fn toggle_monitor(State(st): State<Arc<HttpState>>) -> Json<serde_json::Value> {
    st.monitor_toggle.store(true, Ordering::SeqCst);
    Json(serde_json::json!({"ok": true}))
}

/// 返回可用模型列表（优先从 DeepSeek API 获取，失败回退预定义列表）
async fn get_models(State(st): State<Arc<HttpState>>) -> Json<serde_json::Value> {
    // 默认预定义列表
    let default_models: Vec<serde_json::Value> = vec![
        serde_json::json!({"id":"deepseek-v4-pro","name":"DeepSeek V4 Pro","description":"旗舰模型"}),
        serde_json::json!({"id":"deepseek-v4-flash","name":"DeepSeek V4 Flash","description":"快速模型"}),
        serde_json::json!({"id":"deepseek-chat","name":"DeepSeek Chat","description":"通用对话 (V3)"}),
        serde_json::json!({"id":"deepseek-reasoner","name":"DeepSeek Reasoner","description":"推理增强 (R1)"}),
    ];

    let (api_key, _endpoint) = {
        let c = st.config.lock().unwrap();
        (c.api_key.clone(), c.api_endpoint.clone())
    };

    if api_key.is_empty() {
        return Json(serde_json::json!({ "models": default_models, "configured": false, "source": "builtin" }));
    }

    // 尝试从 DeepSeek API 获取真实模型列表
    let models_url = "https://api.deepseek.com/models";
    match reqwest::Client::new()
        .get(models_url)
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {api_key}"))
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            if let Ok(json) = resp.json::<serde_json::Value>().await {
                // 兼容 { "data": [...] } 和直接数组 [...] 两种格式
                let arr = json.get("data").and_then(|d| d.as_array())
                    .or_else(|| json.as_array());
                if let Some(data) = arr {
                    let models: Vec<serde_json::Value> = data.iter()
                        .filter_map(|m| {
                            let id = m.get("id")?.as_str()?;
                            let owned_by = m.get("owned_by").and_then(|o| o.as_str()).unwrap_or("");
                            Some(serde_json::json!({
                                "id": id,
                                "name": id,
                                "description": owned_by,
                            }))
                        })
                        .collect();
                    if !models.is_empty() {
                        return Json(serde_json::json!({
                            "models": models, "configured": true, "source": "api"
                        }));
                    }
                }
            }
        }
        Ok(resp) => {
            tracing::warn!("DeepSeek /models HTTP {}", resp.status());
        }
        Err(e) => {
            tracing::warn!("DeepSeek /models failed: {e}");
        }
    }

    Json(serde_json::json!({ "models": default_models, "configured": true, "source": "builtin" }))
}

// ── SSE 流包装器 ──────────────────────────────────────────

/// 将 mpsc::Receiver 包装为 axum 可用的 Stream
struct EvStream { rx: mpsc::Receiver<sse::Event> }
impl futures::Stream for EvStream {
    type Item = Result<sse::Event, Infallible>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> { self.rx.poll_recv(cx).map(|v| v.map(Ok)) }
}

// ── Agent 对话处理器（核心：工具调用循环）────────────────

async fn chat(State(st): State<Arc<HttpState>>, Json(req): Json<ChatReq>) -> Sse<EvStream> {
    let (tx, rx) = mpsc::channel::<sse::Event>(128);

    let (api_key, endpoint, model, pricing, snapshot) = {
        let c = st.config.lock().unwrap();
        (c.api_key.clone(), c.api_endpoint.clone(), c.model.clone(), c.pricing.clone(), st.snapshot.clone())
    };
    let workspace = req.workspace.filter(|w| !w.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| env::current_dir().unwrap_or_default());

    if api_key.is_empty() {
        return ev_err("未设置 API 密钥。", &rx);
    }

    // 构建用户消息列表（带输入验证 + 截断 + 数量限制）
    let user_messages: Vec<ChatMessage> = req.messages.into_iter()
        .filter(|m| (m.role == "user" || m.role == "assistant") && !m.content.is_empty())
        .take(50)
        .map(|m| {
            let content = if m.content.len() > MAX_MSG_LEN {
                format!("{}...(truncated)", &m.content[..MAX_MSG_LEN])
            } else {
                m.content
            };
            if m.role == "user" { ChatMessage::user(&content) }
            else { ChatMessage::assistant(&content) }
        })
        .collect();

    if user_messages.is_empty() {
        return ev_err("Message list empty — at least one user message required.", &rx);
    }

    let config = AgentConfig { api_key, endpoint, model, workspace, pricing, snapshot, user_messages };

    tokio::spawn(async move {
        agent::run_agent_loop(config, tx).await;
    });

    Sse::new(EvStream { rx })
}

// ── 辅助函数 ──────────────────────────────────────────────

fn ev_err(msg: &str, _rx: &mpsc::Receiver<sse::Event>) -> Sse<EvStream> {
    let (tx, rx) = mpsc::channel::<sse::Event>(1);
    let _ = tx.try_send(sse::Event::default().event("error").json_data(&Ev::Error { message: msg.into() }).unwrap());
    Sse::new(EvStream { rx })
}
