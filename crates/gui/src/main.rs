//! 简易 test GUI：本地 HTTP 服务 + 单页前端。
//!
//! 用途（M1b 之前的验收工具）：
//! 1. 检查角色提示词注入结果（S1~S7 分段、token、缓存前缀标记）；
//! 2. 做基础对话（流式），验证「同一角色 + 不同心情」的注入效果；
//! 3. 支持离线回放，没有 API Key 也能演示。
//!
//! 设计取舍：这里**不引入 axum/hyper**，手写最小 HTTP 路由，避免 test GUI
//! 把依赖树撑大；正式 UI（Tauri + React）仍按架构文档走。

use std::net::SocketAddr;
use std::sync::Arc;

use futures_util::StreamExt;
use llm::{
    ChatDelta, ChatProvider, ChatRequest, EnvSecret, Message, OpenAiCompatConfig,
    OpenAiCompatProvider, ProviderKind, Role, StaticSecret,
};
use persona::{assemble, builtins, load, Persona, PromptInput};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

const INDEX_HTML: &str = include_str!("index.html");
const MOCK_REPLY: &str = "噜噜！（离线回放·固定文案）我听到你说的话啦。把 DEEPSEEK_API_KEY 设上，我就能用自己的语气真心回答你。";
const MAX_BODY: usize = 2 * 1024 * 1024;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_target(false)
        .init();

    let port: u16 = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(7878);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));

    let listener = match TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("端口 {port} 绑定失败：{e}（换一个：cargo run -p persona-gui -- 8080）");
            std::process::exit(1);
        }
    };

    let key_ready = std::env::var("DEEPSEEK_API_KEY").is_ok();
    println!("噜妹 test GUI：http://{addr}");
    println!(
        "API Key：{}（未设置时请用「离线回放」模式）",
        if key_ready {
            "已检测到 DEEPSEEK_API_KEY"
        } else {
            "未设置"
        }
    );

    loop {
        match listener.accept().await {
            Ok((sock, _)) => {
                tokio::spawn(async move {
                    let _ = handle(sock).await;
                });
            }
            Err(e) => {
                eprintln!("accept 失败：{e}");
                break;
            }
        }
    }
}

struct Request {
    method: String,
    path: String,
    body: Vec<u8>,
}

async fn handle(mut sock: TcpStream) -> std::io::Result<()> {
    let req = match read_request(&mut sock).await {
        Ok(r) => r,
        Err(_) => return Ok(()),
    };

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            respond(
                &mut sock,
                200,
                "text/html; charset=utf-8",
                INDEX_HTML.as_bytes(),
            )
            .await
        }
        ("GET", "/api/personas") => {
            let body = serde_json::to_vec(&personas_json()).unwrap_or_default();
            respond(&mut sock, 200, "application/json", &body).await
        }
        ("POST", "/api/prompt") => match build_prompt_response(&req.body) {
            Ok(v) => {
                let body = serde_json::to_vec(&v).unwrap_or_default();
                respond(&mut sock, 200, "application/json", &body).await
            }
            Err(msg) => respond_json_error(&mut sock, 400, &msg).await,
        },
        ("POST", "/api/chat") => match stream_chat(&mut sock, &req.body).await {
            Ok(()) => Ok(()),
            Err(msg) => respond_json_error(&mut sock, 400, &msg).await,
        },
        _ => respond(&mut sock, 404, "text/plain; charset=utf-8", b"not found").await,
    }
}

// ---------------------------------------------------------------------------
// 请求解析
// ---------------------------------------------------------------------------

async fn read_request(sock: &mut TcpStream) -> std::io::Result<Request> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end;

    loop {
        let n = sock.read(&mut chunk).await?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "连接提前关闭",
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if buf.len() > MAX_BODY {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "请求头过大",
            ));
        }
    }

    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.lines();
    let first = lines.next().unwrap_or_default();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let raw_path = parts.next().unwrap_or("/").to_string();
    let path = raw_path.split('?').next().unwrap_or("/").to_string();

    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
    }
    if content_length > MAX_BODY {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "请求体过大",
        ));
    }

    let mut body = buf[header_end..].to_vec();
    while body.len() < content_length {
        let n = sock.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_length);

    Ok(Request { method, path, body })
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

// ---------------------------------------------------------------------------
// 响应
// ---------------------------------------------------------------------------

async fn respond(
    sock: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reason(status),
        body.len()
    );
    sock.write_all(head.as_bytes()).await?;
    sock.write_all(body).await?;
    sock.flush().await
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        _ => "OK",
    }
}

async fn respond_json_error(sock: &mut TcpStream, status: u16, msg: &str) -> std::io::Result<()> {
    let body = serde_json::to_vec(&json!({ "error": msg })).unwrap_or_default();
    respond(sock, status, "application/json", &body).await
}

async fn sse_open(sock: &mut TcpStream) -> std::io::Result<()> {
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache\r\nConnection: close\r\nX-Accel-Buffering: no\r\n\r\n";
    sock.write_all(head.as_bytes()).await?;
    sock.flush().await
}

async fn sse_send(sock: &mut TcpStream, value: &Value) -> std::io::Result<()> {
    let payload = format!("data: {value}\n\n");
    sock.write_all(payload.as_bytes()).await?;
    sock.flush().await
}

// ---------------------------------------------------------------------------
// 业务
// ---------------------------------------------------------------------------

fn personas_json() -> Value {
    let list: Vec<Value> = builtins()
        .iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "tagline": p.tagline,
                "greeting": p.greeting,
                "prefix_tokens": persona::estimate_tokens(&persona::static_prefix(p)),
                "temperature": p.model_overrides.temperature,
                "moods": p.mood_presets.iter().map(|m| json!({
                    "id": m.id, "label": m.label, "note": m.note
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({ "personas": list })
}

struct ChatInput {
    persona: Persona,
    note: Option<String>,
    model: String,
    mode: String,
    input: String,
    history: Vec<Message>,
}

fn parse_chat_input(raw: &[u8]) -> Result<ChatInput, String> {
    let v: Value = serde_json::from_slice(raw).map_err(|e| format!("请求体不是合法 JSON：{e}"))?;

    let persona_id = v.get("persona").and_then(|x| x.as_str()).unwrap_or("lumei");
    let persona = load(persona_id).map_err(|e| e.to_string())?;

    let mood = v
        .get("mood")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty());
    let note = mood.and_then(|id| {
        persona
            .mood_presets
            .iter()
            .find(|m| m.id == id)
            .map(|m| m.injection())
    });

    let model = v
        .get("model")
        .and_then(|x| x.as_str())
        .unwrap_or("deepseek-chat")
        .to_string();
    let mode = v
        .get("mode")
        .and_then(|x| x.as_str())
        .unwrap_or("mock")
        .to_string();
    let input = v
        .get("input")
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .trim()
        .to_string();
    if input.is_empty() {
        return Err("输入不能为空".into());
    }

    let mut history = Vec::new();
    if let Some(arr) = v.get("history").and_then(|x| x.as_array()) {
        for item in arr {
            let role = item.get("role").and_then(|r| r.as_str()).unwrap_or("user");
            let content = item
                .get("content")
                .and_then(|c| c.as_str())
                .unwrap_or_default();
            let role = match role {
                "assistant" => Role::Assistant,
                "system" => Role::System,
                _ => Role::User,
            };
            history.push(Message {
                role,
                content: Some(content.to_string()),
                ..Default::default()
            });
        }
    }

    Ok(ChatInput {
        persona,
        note,
        model,
        mode,
        input,
        history,
    })
}

fn build_prompt_response(raw: &[u8]) -> Result<Value, String> {
    let chat = parse_chat_input_lenient(raw)?;
    let assembled = assemble(
        &chat.persona,
        PromptInput {
            summary: None,
            history: &chat.history,
            user_input: &chat.input,
            runtime_note: chat.note.as_deref(),
        },
    );

    // 用假 Key 构造一个 provider，只为拿 build_body（不会发请求）
    let preview = OpenAiCompatProvider::new(OpenAiCompatConfig::new(
        "preview",
        ProviderKind::DeepSeek,
        "https://api.deepseek.com/v1",
        Arc::new(StaticSecret("preview".into())),
    ));
    let mut req = ChatRequest::new(&chat.model, assembled.messages.clone()).streaming();
    req.temperature = chat.persona.model_overrides.temperature;
    req.max_tokens = chat.persona.model_overrides.max_output_tokens;
    let body = preview.build_body(&req).map_err(|e| e.to_string())?;

    let segments: Vec<Value> = assembled
        .segments
        .iter()
        .map(|s| {
            json!({
                "id": s.id.label(),
                "title": s.title,
                "text": s.text,
                "tokens": s.tokens,
                "cacheable": s.cacheable,
            })
        })
        .collect();

    let messages: Vec<Value> = assembled
        .messages
        .iter()
        .map(|m| {
            let content = m.content.as_deref().unwrap_or("");
            json!({
                "role": format!("{:?}", m.role).to_lowercase(),
                "chars": content.chars().count(),
                "preview": content.chars().take(60).collect::<String>(),
            })
        })
        .collect();

    Ok(json!({
        "persona": { "id": chat.persona.id, "name": chat.persona.name },
        "prefix_hash": format!("{:016x}", assembled.prefix_hash),
        "prefix_tokens": assembled.prefix_tokens(),
        "total_tokens": assembled.total_tokens,
        "segments": segments,
        "messages": messages,
        "body": body,
    }))
}

/// `/api/prompt` 允许空输入（只是看提示词），因此单独放宽 input 校验。
fn parse_chat_input_lenient(raw: &[u8]) -> Result<ChatInput, String> {
    let mut v: Value =
        serde_json::from_slice(raw).map_err(|e| format!("请求体不是合法 JSON：{e}"))?;
    if v["input"]
        .as_str()
        .map(|s| s.trim().is_empty())
        .unwrap_or(true)
    {
        v["input"] = json!("（示例输入：今天好累）");
    }
    let bytes = serde_json::to_vec(&v).map_err(|e| e.to_string())?;
    parse_chat_input(&bytes)
}

async fn stream_chat(sock: &mut TcpStream, raw: &[u8]) -> Result<(), String> {
    let chat = parse_chat_input(raw)?;

    let mock = chat.mode == "mock";
    if !mock && std::env::var("DEEPSEEK_API_KEY").is_err() {
        return Err(
            "未检测到 DEEPSEEK_API_KEY：请设置环境变量后重启服务，或切到「离线回放」".into(),
        );
    }

    let provider: Arc<dyn ChatProvider> = if mock {
        Arc::new(llm::mock::MockProvider::new(MOCK_REPLY))
    } else {
        Arc::new(OpenAiCompatProvider::new(OpenAiCompatConfig::new(
            "deepseek",
            ProviderKind::DeepSeek,
            "https://api.deepseek.com/v1",
            Arc::new(EnvSecret::new("DEEPSEEK_API_KEY")),
        )))
    };

    let assembled = assemble(
        &chat.persona,
        PromptInput {
            summary: None,
            history: &chat.history,
            user_input: &chat.input,
            runtime_note: chat.note.as_deref(),
        },
    );

    let prefix_hash = assembled.prefix_hash;
    let prefix_tokens = assembled.prefix_tokens();
    let total_tokens = assembled.total_tokens;
    let mut req = ChatRequest::new(&chat.model, assembled.messages).streaming();
    req.temperature = chat.persona.model_overrides.temperature;
    req.max_tokens = chat.persona.model_overrides.max_output_tokens;

    sse_open(sock).await.map_err(|e| e.to_string())?;
    let meta = json!({
        "type": "meta",
        "prefix_hash": format!("{prefix_hash:016x}"),
        "prefix_tokens": prefix_tokens,
        "total_tokens": total_tokens,
        "model": chat.model,
        "mode": chat.mode,
    });
    if sse_send(sock, &meta).await.is_err() {
        return Ok(());
    }

    let mut stream = provider.stream(req, CancellationToken::new());
    while let Some(item) = stream.next().await {
        let value = match item {
            Ok(delta) => {
                let is_done = matches!(delta, ChatDelta::Done { .. });
                let v = serde_json::to_value(&delta).unwrap_or_else(|_| json!({"type": "decoded"}));
                if sse_send(sock, &v).await.is_err() {
                    return Ok(());
                }
                if is_done {
                    return Ok(());
                }
                continue;
            }
            Err(e) => json!({
                "type": "error",
                "message": e.message,
                "action": format!("{:?}", e.user_action()),
            }),
        };
        if sse_send(sock, &value).await.is_err() {
            return Ok(());
        }
        return Ok(());
    }
    Ok(())
}
