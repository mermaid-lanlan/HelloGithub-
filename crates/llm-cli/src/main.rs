//! M1a + M1c 验收用 CLI：流式对话 + 角色提示词注入。
//!
//! ```text
//! cargo run -p llm-cli -- --mock                      # 离线自测
//! cargo run -p llm-cli -- --list-personas             # 看内置角色
//! cargo run -p llm-cli -- --show-prompt --persona yanyan   # 看 S1~S7 注入结果
//! DEEPSEEK_API_KEY=sk-x cargo run -p llm-cli -- --persona yanyan
//! ```

use std::io::{self, Write};
use std::sync::Arc;

use futures_util::StreamExt;
use llm::{
    ChatDelta, ChatProvider, ChatRequest, EnvSecret, FinishReason, LlmError, Message,
    OpenAiCompatConfig, OpenAiCompatProvider, ProviderKind, SecretProvider, Usage, UserAction,
};
use persona::{assemble, builtins, load, AssembledPrompt, Persona, PromptInput};
use tokio_util::sync::CancellationToken;

const MOCK_REPLY: &str =
    "（离线回放）我听到你说的话啦。设好 DEEPSEEK_API_KEY，我就能用自己的语气回答你——现在这句是固定文案。";

struct Args {
    mock: bool,
    model: String,
    base_url: Option<String>,
    provider: Option<ProviderKind>,
    persona_spec: String,
    list_personas: bool,
    show_prompt: bool,
    inject: Option<String>,
    mood: Option<String>,
    once: Option<String>,
    key_env: Option<String>,
    dry_run: bool,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            mock: false,
            model: "deepseek-chat".into(),
            base_url: None,
            provider: None,
            persona_spec: "lumei".into(),
            list_personas: false,
            show_prompt: false,
            inject: None,
            mood: None,
            once: None,
            key_env: None,
            dry_run: false,
        }
    }
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--mock" => args.mock = true,
            "--dry-run" => args.dry_run = true,
            "--list-personas" => args.list_personas = true,
            "--show-prompt" => args.show_prompt = true,
            "--model" => args.model = it.next().ok_or("--model 需要参数")?,
            "--base-url" => args.base_url = Some(it.next().ok_or("--base-url 需要参数")?),
            "--persona" => args.persona_spec = it.next().ok_or("--persona 需要参数")?,
            "--inject" => args.inject = Some(it.next().ok_or("--inject 需要参数")?),
            "--mood" => args.mood = Some(it.next().ok_or("--mood 需要参数")?),
            "--once" => args.once = Some(it.next().ok_or("--once 需要参数")?),
            "--key-env" => args.key_env = Some(it.next().ok_or("--key-env 需要参数")?),
            "--provider" => {
                let v = it.next().ok_or("--provider 需要参数")?;
                args.provider = Some(ProviderKind::parse(&v));
            }
            "-h" | "--help" => {
                println!("{}", help_text());
                std::process::exit(0);
            }
            other => return Err(format!("未知参数: {other}")),
        }
    }
    Ok(args)
}

fn help_text() -> &'static str {
    "\
llm-demo —— OpenAI 兼容网关 + 角色提示词注入

  --mock               离线回放，不联网、不需要 API Key
  --model <id>         模型 id（默认 deepseek-chat）
  --base-url <url>     覆盖 base_url（默认 https://api.deepseek.com/v1）
  --provider <kind>    deepseek | openai | ollama | custom
  --persona <id|path>  角色：内置 id 或角色卡 JSON 路径（默认 lanlan）
  --list-personas      列出内置角色
  --show-prompt        打印 S1~S7 装配结果后退出（看注入效果）
  --inject <text>      注入一条运行时状态（S7 尾部），如「今天下雨了」
  --mood <id>          注入角色卡里预设的心情（见 --list-personas / /mood）
  --once <text>        单轮对话后退出
  --key-env <VAR>      API Key 所在环境变量
  --dry-run            只打印将要发送的请求体

交互命令：
  /persona <id>        热切换角色（清空历史，重新注入）
  /mood [id]           查看 / 切换心情预设（如 sweet 撒娇、jealous 吃醋）
  /inject <text>       设置运行时状态（自定义文本）
  /clear-inject        清除运行时状态
  /segments            查看当前 S1~S7 分段与 token
  /reset               清空对话历史
  /exit                退出"
}

fn infer_provider(args: &Args) -> ProviderKind {
    if let Some(p) = args.provider {
        return p;
    }
    let looks_deepseek = args.model.starts_with("deepseek")
        || args
            .base_url
            .as_deref()
            .is_some_and(|u| u.contains("deepseek"));
    if looks_deepseek {
        ProviderKind::DeepSeek
    } else {
        ProviderKind::Custom
    }
}

fn default_base_url(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::DeepSeek => "https://api.deepseek.com/v1",
        ProviderKind::OpenAI => "https://api.openai.com/v1",
        ProviderKind::Ollama => "http://127.0.0.1:11434/v1",
        ProviderKind::Custom => "https://api.deepseek.com/v1",
    }
}

fn default_key_env(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::DeepSeek => "DEEPSEEK_API_KEY",
        ProviderKind::OpenAI => "OPENAI_API_KEY",
        _ => "DEEPSEEK_API_KEY",
    }
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_target(false)
        .init();

    if let Err(msg) = run().await {
        eprintln!("{msg}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let args = parse_args()?;

    if args.list_personas {
        print_persona_list();
        return Ok(());
    }

    let persona = load(&args.persona_spec).map_err(|e| e.to_string())?;

    let initial_note = resolve_initial_note(&persona, &args)?;

    if args.show_prompt {
        let assembled = assemble(
            &persona,
            PromptInput {
                summary: None,
                history: &[],
                user_input: "（示例用户输入：今天好累）",
                runtime_note: initial_note.as_deref(),
            },
        );
        print_assembled(&persona, &assembled);
        return Ok(());
    }

    // 离线模式
    if args.mock {
        if args.dry_run {
            eprintln!("[dry-run] mock 模式不构造真实请求体");
        }
        let provider: Arc<dyn ChatProvider> = Arc::new(
            llm::mock::MockProvider::new(MOCK_REPLY)
                .with_reasoning("（离线回放：这里展示思维链折叠）"),
        );
        return chat_loop(provider, &args, persona, initial_note).await;
    }

    let kind = infer_provider(&args);
    let base_url = args
        .base_url
        .clone()
        .unwrap_or_else(|| default_base_url(kind).to_string());
    let key_env = args
        .key_env
        .clone()
        .unwrap_or_else(|| default_key_env(kind).to_string());
    let secret: Arc<dyn SecretProvider> = Arc::new(EnvSecret::new(key_env.clone()));

    let provider = OpenAiCompatProvider::new(OpenAiCompatConfig::new(
        kind.as_str(),
        kind,
        base_url.clone(),
        secret.clone(),
    ));

    if args.dry_run {
        let assembled = assemble(
            &persona,
            PromptInput {
                summary: None,
                history: &[],
                user_input: "你好",
                runtime_note: initial_note.as_deref(),
            },
        );
        let req = build_request(&persona, &args.model, assembled.messages);
        let body = provider.build_body(&req).map_err(|e| e.to_string())?;
        println!("POST {}/chat/completions", base_url.trim_end_matches('/'));
        println!(
            "Authorization: Bearer <{}>",
            if secret.get().await.is_ok() {
                "已设置"
            } else {
                "未设置"
            }
        );
        println!("{}", serde_json::to_string_pretty(&body).unwrap());
        return Ok(());
    }

    // 先验一次 Key，避免流式开始后才报 401
    if let Err(e) = secret.get().await {
        eprintln!("{}", human_error(&e));
        return Err("未开始对话：API Key 不可用".into());
    }

    chat_loop(Arc::new(provider), &args, persona, initial_note).await
}

/// `--mood` 优先于 `--inject`；两者都给时拼在一起。
fn resolve_initial_note(persona: &Persona, args: &Args) -> Result<Option<String>, String> {
    let mood_note = match &args.mood {
        Some(id) => {
            let m = persona
                .mood_presets
                .iter()
                .find(|m| &m.id == id)
                .ok_or_else(|| {
                    format!(
                        "角色 {} 没有心情 `{id}`，可选：{}",
                        persona.id,
                        persona
                            .mood_presets
                            .iter()
                            .map(|m| m.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })?;
            Some(m.injection())
        }
        None => None,
    };
    Ok(match (mood_note, args.inject.clone()) {
        (Some(m), Some(i)) => Some(format!("{m}；另外：{i}")),
        (Some(m), None) => Some(m),
        (None, Some(i)) => Some(i),
        (None, None) => None,
    })
}

fn print_persona_list() {
    println!("内置角色：\n");
    for p in builtins() {
        let prefix = persona::estimate_tokens(&persona::static_prefix(p));
        println!(
            "  {:<8} {:<12} {:>4} token  {}",
            p.id,
            p.name,
            prefix,
            p.tagline.as_deref().unwrap_or("")
        );
    }
    println!("\n也可以用 --persona <path.json> 加载自己的角色卡。");
}

fn print_assembled(p: &Persona, a: &AssembledPrompt) {
    println!(
        "角色：{}（id: {}）  前缀 hash: {:016x}",
        p.display_name(),
        p.id,
        a.prefix_hash
    );
    println!(
        "system 前缀约 {} token · 本轮总计约 {} token\n",
        a.prefix_tokens(),
        a.total_tokens
    );
    for seg in &a.segments {
        let tag = if seg.cacheable {
            "缓存前缀"
        } else {
            "每轮变化"
        };
        println!(
            "── {} {} · {} token · {} ──",
            seg.id.label(),
            seg.title,
            seg.tokens,
            tag
        );
        for line in seg.text.lines() {
            println!("   {line}");
        }
        println!();
    }
    println!("最终 messages（{} 条）：", a.messages.len());
    for (i, m) in a.messages.iter().enumerate() {
        let preview: String = m
            .content
            .as_deref()
            .unwrap_or("")
            .chars()
            .take(40)
            .collect();
        println!("  [{i}] {:?}: {preview}…", m.role);
    }
}

async fn chat_loop(
    provider: Arc<dyn ChatProvider>,
    args: &Args,
    mut persona: Persona,
    initial_note: Option<String>,
) -> Result<(), String> {
    let mut history: Vec<Message> = Vec::new();
    let mut runtime_note: Option<String> = initial_note;

    println!(
        "角色：{}（id: {}）  provider: {}",
        persona.display_name(),
        persona.id,
        provider.id()
    );
    println!(
        "命令：/persona <id> 换角色 · /mood <id> 切换心情 · /inject <文本> 注入状态 · /segments 看分段 · /reset 清空 · /exit 退出"
    );
    println!();
    if let Some(g) = &persona.greeting {
        println!("{}> {}\n", persona.name, g);
    }

    let stdin = io::stdin();
    loop {
        print!("你> ");
        io::stdout().flush().ok();

        let mut line = String::new();
        if stdin.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            break;
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        if let Some(cmd) = line.strip_prefix('/') {
            let (name, rest) = split_command(cmd);
            match name {
                "exit" | "quit" => break,
                "reset" => {
                    history.clear();
                    println!("（历史已清空，角色设定仍然生效）");
                }
                "segments" => {
                    let assembled = assemble(
                        &persona,
                        PromptInput {
                            summary: None,
                            history: &history,
                            user_input: "（当前输入）",
                            runtime_note: runtime_note.as_deref(),
                        },
                    );
                    print_assembled(&persona, &assembled);
                }
                "mood" => {
                    if rest.is_empty() {
                        if persona.mood_presets.is_empty() {
                            println!("该角色卡没有预设心情");
                        } else {
                            println!("{} 的心情预设：", persona.name);
                            for m in &persona.mood_presets {
                                println!("  {:<8} {} — {}", m.id, m.label, m.note);
                            }
                        }
                    } else {
                        match persona.mood_presets.iter().find(|m| m.id == rest) {
                            Some(m) => {
                                runtime_note = Some(m.injection());
                                println!("（{}现在：{}）", persona.name, m.label);
                            }
                            None => println!(
                                "未知心情 `{rest}`，可选：{}",
                                persona
                                    .mood_presets
                                    .iter()
                                    .map(|m| m.id.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                        }
                    }
                }
                "inject" => {
                    if rest.is_empty() {
                        println!("用法：/inject 今天下雨了");
                    } else {
                        runtime_note = Some(rest.to_string());
                        println!("（已注入运行时状态：{rest}）");
                    }
                }
                "clear-inject" => {
                    runtime_note = None;
                    println!("（已清除运行时状态）");
                }
                "persona" => {
                    if rest.is_empty() {
                        println!(
                            "当前角色：{}（可选：{}）",
                            persona.id,
                            persona::builtin_ids().join(", ")
                        );
                    } else {
                        match load(rest) {
                            Ok(p) => {
                                persona = p;
                                history.clear();
                                runtime_note = None;
                                println!("（已切换角色：{}，历史已清空）", persona.display_name());
                                if let Some(g) = &persona.greeting {
                                    println!("\n{}> {}\n", persona.name, g);
                                }
                            }
                            Err(e) => println!("切换失败：{e}"),
                        }
                    }
                }
                other => println!("未知命令：/{other}（/exit 退出）"),
            }
            continue;
        }

        let assembled = assemble(
            &persona,
            PromptInput {
                summary: None,
                history: &history,
                user_input: line,
                runtime_note: runtime_note.as_deref(),
            },
        );
        let req = build_request(&persona, &args.model, assembled.messages);

        match run_turn(provider.as_ref(), req, &args.model).await {
            Ok(assistant) => {
                history.push(Message::user(line));
                history.push(assistant);
            }
            Err(e) => eprintln!("\n{}", human_error(&e)),
        }
    }
    Ok(())
}

fn split_command(cmd: &str) -> (&str, &str) {
    match cmd.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (cmd.trim(), ""),
    }
}

fn build_request(p: &Persona, model: &str, messages: Vec<Message>) -> ChatRequest {
    let mut req = ChatRequest::new(model, messages).streaming();
    req.temperature = p.model_overrides.temperature;
    req.max_tokens = p.model_overrides.max_output_tokens;
    req
}

/// 跑一轮流式对话。
async fn run_turn(
    provider: &dyn ChatProvider,
    req: ChatRequest,
    model: &str,
) -> Result<Message, LlmError> {
    let cancel = CancellationToken::new();
    let mut stream = provider.stream(req, cancel);

    let mut text = String::new();
    let mut reasoning = String::new();
    let mut usage = Usage::default();
    let mut finish = FinishReason::Unknown;
    let started = std::time::Instant::now();

    print!("宠物> ");
    io::stdout().flush().ok();

    while let Some(item) = stream.next().await {
        match item? {
            ChatDelta::Start { .. } => {}
            ChatDelta::Text { text: piece } => {
                print!("{piece}");
                io::stdout().flush().ok();
                text.push_str(&piece);
            }
            ChatDelta::Reasoning { text: piece } => reasoning.push_str(&piece),
            ChatDelta::ToolCall { name, .. } => eprintln!("[tool_call: {name:?}]"),
            ChatDelta::Usage {
                prompt_tokens,
                completion_tokens,
                cached_tokens,
            } => {
                usage = Usage {
                    prompt_tokens,
                    completion_tokens,
                    cached_tokens,
                };
            }
            ChatDelta::Done { finish_reason } => {
                finish = finish_reason;
                break;
            }
        }
    }

    let elapsed = started.elapsed();

    if !reasoning.is_empty() {
        println!("\n\x1b[2m[思考] {}\x1b[0m", ellipsis(&reasoning, 80));
    }
    if !text.is_empty() {
        println!();
    }

    let spec = llm::spec_or_default(model);
    let cost = spec.estimate_cost(
        usage.prompt_tokens,
        usage.cached_tokens,
        usage.completion_tokens,
    );
    eprintln!(
        "\x1b[2m[{:.2}s · in {} / out {} · 缓存命中 {} · 约 ${:.6} · {:?}]\x1b[0m",
        elapsed.as_secs_f64(),
        usage.prompt_tokens,
        usage.completion_tokens,
        usage.cached_tokens,
        cost,
        finish
    );

    Ok(Message {
        role: llm::Role::Assistant,
        content: Some(text),
        reasoning_content: if reasoning.is_empty() {
            None
        } else {
            Some(reasoning)
        },
        ..Default::default()
    })
}

fn ellipsis(s: &str, max: usize) -> String {
    let cleaned = s.replace('\n', " ");
    if cleaned.chars().count() <= max {
        cleaned
    } else {
        cleaned.chars().take(max).collect::<String>() + "…"
    }
}

/// 把错误翻译成「用户下一步该做什么」。
fn human_error(e: &LlmError) -> String {
    let action = match e.user_action() {
        UserAction::Retry => "可以重试",
        UserAction::Reconfigure => "请检查 API Key / 余额 / 模型名",
        UserAction::Wait => "请稍后重试",
        UserAction::Abort => "该错误重试无意义",
    };
    format!("出错（{action}）：{}", e.message)
}
