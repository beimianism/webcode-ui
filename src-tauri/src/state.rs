//! 共享应用状态 — 整个项目唯一的数据源。
//! 通过 Arc<Mutex<T>> 同时被 Tauri IPC 和 axum HTTP 服务访问。
//!
//! 核心类型：
//! - AppConfig:      API 端点、密钥、模型名、定价
//! - Pricing:        按 token 类型计价（输入/输出/缓存命中，每百万 token）
//! - TokenPoint:     单次 LLM 调用的 token 数据点（用于时序图）
//! - MonitorSnapshot: 实时 token 统计快照（含历史数据）
//! - SharedState:     组合以上三者的顶层状态

use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::sync::atomic::AtomicBool;

// ── 常量 ──────────────────────────────────────────────────

/// HTTP 服务监听端口
pub const APP_PORT: u16 = 8088;
/// 默认 DeepSeek API 端点
pub const DEFAULT_API_ENDPOINT: &str = "https://api.deepseek.com/v1/chat/completions";
/// 默认模型名
pub const DEFAULT_MODEL: &str = "deepseek-chat";

// ── 定价模型 ──────────────────────────────────────────────

/// 按 token 类型计价（美元 / 百万 token）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pricing {
    /// 输入 token 单价（每百万）
    pub input_per_m: f64,
    /// 输出 token 单价（每百万）
    pub output_per_m: f64,
    /// 缓存命中 token 单价（每百万，约为输入的 1/10）
    pub cache_hit_per_m: f64,
}

impl Default for Pricing {
    fn default() -> Self {
        Self { input_per_m: 0.14, output_per_m: 1.10, cache_hit_per_m: 0.014 }
    }
}

// ── Token 数据点 ──────────────────────────────────────────

/// 单次 LLM 调用的 token 快照 — 用于时序面积图
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenPoint {
    /// 节点编号（从 1 开始）
    pub node: u64,
    /// 本轮输入 token
    pub input: u32,
    /// 本轮输出 token
    pub output: u32,
    /// 本轮缓存命中 token
    pub cache_hit: u32,
    /// 累计总 token（input + output）
    pub cumulative: u64,
    /// 采集时间（ISO 8601）
    pub timestamp: String,
}

// ── 监控快照 ──────────────────────────────────────────────

/// 实时 token 统计，供监控面板轮询
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MonitorSnapshot {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub reasoning_tokens: u64,
    pub cost_usd: f64,
    pub turns: u64,
    /// 缓存命中率 = cached_tokens / input_tokens
    pub cache_hit_rate: f64,
    pub connected: bool,
    pub status_text: String,
    pub last_updated: String,
    /// 时序历史 — 每次 LLM 调用追加一个数据点，最多保留 500 条
    pub token_history: Vec<TokenPoint>,
}

impl MonitorSnapshot {
    /// 累加一次 LLM 调用的用量数据并记录历史
    pub fn add_usage(&mut self, input: u32, output: u32, cache_hit: u32, pricing: &Pricing) {
        self.input_tokens = self.input_tokens.wrapping_add(input as u64);
        self.output_tokens = self.output_tokens.wrapping_add(output as u64);
        self.cached_tokens = self.cached_tokens.wrapping_add(cache_hit as u64);
        self.turns += 1;
        let ti = self.input_tokens as f64;
        self.cache_hit_rate = if ti > 0.0 { self.cached_tokens as f64 / ti } else { 0.0 };
        self.cost_usd = (ti * pricing.input_per_m
            + self.output_tokens as f64 * pricing.output_per_m
            + self.cached_tokens as f64 * pricing.cache_hit_per_m) / 1_000_000.0;
        self.status_text = "agent".into();
        self.last_updated = chrono::Utc::now().format("%H:%M:%S").to_string();

        // 追加历史数据点
        self.token_history.push(TokenPoint {
            node: self.turns,
            input,
            output,
            cache_hit,
            cumulative: self.input_tokens + self.output_tokens,
            timestamp: self.last_updated.clone(),
        });
        // 限制历史数据量
        if self.token_history.len() > 500 {
            // 保留最新的 400 条：每 400 条做一次瘦身
            let keep = 400;
            let drain_end = self.token_history.len() - keep;
            self.token_history.drain(..drain_end);
        }
    }
}

// ── 应用配置 ──────────────────────────────────────────────

/// 可运行时修改的配置（通过 /api/config）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub api_endpoint: String,
    pub api_key: String,
    pub model: String,
    pub pricing: Pricing,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            api_endpoint: DEFAULT_API_ENDPOINT.into(),
            api_key: String::new(),
            model: DEFAULT_MODEL.into(),
            pricing: Pricing::default(),
        }
    }
}

// ── 共享状态 ──────────────────────────────────────────────

/// 全局唯一状态，同时被 Tauri 主线程和 HTTP 服务线程访问
pub struct SharedState {
    /// 运行时配置（API 密钥等）
    pub config: Arc<Mutex<AppConfig>>,
    /// 累计 token 统计
    pub snapshot: Arc<Mutex<MonitorSnapshot>>,
    /// HTTP 服务线程句柄（用于优雅关闭）
    pub server_handle: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// Web 界面请求切换监控面板的标志
    pub monitor_toggle_requested: Arc<AtomicBool>,
}

impl SharedState {
    pub fn new() -> Self {
        Self {
            config: Arc::new(Mutex::new(AppConfig::default())),
            snapshot: Arc::new(Mutex::new(MonitorSnapshot {
                status_text: "ready".into(), ..Default::default()
            })),
            server_handle: Mutex::new(None),
            monitor_toggle_requested: Arc::new(AtomicBool::new(false)),
        }
    }
}
