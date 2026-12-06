# HelloGithub- · 桌面桌宠 Agent

一个常驻桌面的桌宠 Agent。当前进度：**M1a（LLM 网关）+ 角色提示词注入系统**已可用。

- 整体架构：[docs/desktop-pet-agent-architecture.md](docs/desktop-pet-agent-architecture.md)
- 实现范围：只做**功能 1（角色化聊天机器人）**。功能 2 的桌面交互由既有模板承担；功能 3（情绪动画）、功能 4（记忆/工具/语音）为后续开发项。

## 目录

| 包 | 内容 |
| --- | --- |
| `crates/llm` | OpenAI 兼容网关：类型、SSE、Quirks、模型能力表、错误、重试、Mock |
| `crates/persona` | 角色卡 + 提示词注入（S1~S7 装配） |
| `crates/llm-cli` | `llm-demo` 验收 CLI（流式对话 + 分段可视化） |
| `crates/gui` | `persona-gui` 简易 test GUI（提示词检查 + 基础对话，浏览器访问） |

## 快速开始

需要 Rust 1.80+。

### 离线跑一遍（不需要 Key、不联网）

```bash
cargo run -p llm-cli -- --mock
```

交互中试试这几条，能直观看到「提示词注入」：

```text
/mood sweet          给噜妹切到「撒娇」状态（预设注入）
/mood jealous        切成「吃醋」
/segments            打印 S1~S7 分段、token、哪些属于缓存前缀
/inject 今天下雨了    注入一条自定义运行时状态（只影响 S7，不动缓存前缀）
```

### 只看注入结果，不聊天

```bash
# 看核心角色「噜妹」在「吃醋」状态下的完整装配（S1~S7 + 最终 messages）
cargo run -p llm-cli -- --show-prompt --mood jealous

# 换心情再看
cargo run -p llm-cli -- --show-prompt --mood sulky

# 列出角色及其前缀 token 占用
cargo run -p llm-cli -- --list-personas
```

### 真实调用 DeepSeek

```bash
export DEEPSEEK_API_KEY=sk-xxxxxxxx
cargo run -p llm-cli -- --mood sweet
```

```bash
# 推理模型（思维链折叠显示）
cargo run -p llm-cli -- --model deepseek-reasoner

# 单轮
cargo run -p llm-cli -- --once "今天好累啊" --mood sulky

# 只打印请求体（排障），能看到 quirks 生效后的真实 body
cargo run -p llm-cli -- --dry-run

# 换反代 / 换 Key 变量 / 接本地 Ollama
cargo run -p llm-cli -- --base-url https://my-proxy.example.com/v1 --key-env MY_KEY
cargo run -p llm-cli -- --provider ollama --base-url http://127.0.0.1:11434/v1 --model llama3.1
```

### 简易 test GUI（浏览器）

```bash
cargo run -p persona-gui            # 默认 http://127.0.0.1:7878
cargo run -p persona-gui -- 8080    # 换端口
```

左边对话，右边实时看 **S1~S7 注入结果**和**最终请求体**（`/chat/completions` 的 body）。
顶部可切心情、模型、以及「离线回放 / 真实 DeepSeek」。

- 离线回放：不需要 Key，回复是固定文案，用来验证链路与注入结构是否正常
- 真实模式：需要 `DEEPSEEK_API_KEY`（服务启动时读取）

它是 M1b（Tauri + React）之前的验收工具，故意做成零依赖单页 + 手写 HTTP 路由，不把依赖树撑大。

## 角色提示词注入系统

### 分段模型（顺序即缓存策略）

| 段 | 内容 | 变化频率 | 是否缓存前缀 |
| --- | --- | --- | --- |
| S1 | 全局硬规则（所有角色共用，优先级最高） | 恒定 | ✅ |
| S2 | 角色身份 / 背景 / 性格 / 语气 / 价值观 / 红线 | 角色内恒定 | ✅ |
| S3 | 示例对话（few-shot，模仿语气） | 角色内恒定 | ✅ |
| S4 | 场景常量（称呼习惯、季节等） | 低频 | ✅ |
| S5 | 对话摘要 | 低频 | ❌ |
| S6 | 最近 K 轮原文 | 每轮 | ❌ |
| S7 | 当前输入 + 运行时状态 | 每次 | ❌ |

S1~S4 拼成一个 system 消息，**byte 级稳定**：只要角色不变，前缀 hash 就不变，上游上下文缓存就能命中。`/inject`、换历史、换用户输入都不会改变它 —— 这一点有单测守着。

### 角色：噜妹

只有一个内置角色：**噜妹（LuMi）**，水豚噜噜的女朋友，网友二创角色。

- 设定：身高 40cm、体重 13.5kg、A 型血、生日 2024-12-02
- 人设：黏人、爱撒娇、小吃醋、嘴硬心软，闹别扭等噜噜哄
- 边界：不冒充官方设定（官方《平头哥》里没有她）、不涉及成人内容
- 用户默认扮演「噜噜」；用户说不是，就按用户说的叫

### 心情预设（演示用）

角色卡可以带一组 `mood_presets`，一键往 S7 注入当前状态，语气立刻变化——这正是「注入」最直观的演示：

```text
你> /mood jealous
（噜妹现在：吃醋）
你> 今天同事请我喝奶茶了
噜妹> 哼。奶茶有什么好喝的。……她请的还是他请的呀。
```

关键设计：心情**只写进 S7**（每轮变化的尾部），S1~S4 的缓存前缀不受影响。所以切心情不会让上游缓存失效，这和「改角色」是两码事：

| 操作 | 影响范围 | 前缀 hash |
| --- | --- | --- |
| `/mood`、`/inject` | 仅 S7 | 不变 ✅ |
| `/persona`、改角色卡 | S1~S4 | 变化（预期） |

### 自定义角色卡

`--persona` 支持内置 id 或 JSON 路径。最小可用卡片：

```json
{
  "id": "custom",
  "name": "小铁",
  "persona": {
    "identity": "一个只说真话的机器人，答前先标「事实：」或「观点：」。",
    "speech_style": "机械感但简短。",
    "boundaries": ["不猜测未经验证的信息"]
  },
  "greeting": "事实：你来了。观点：我有点高兴。",
  "mood_presets": [
    { "id": "calm", "label": "冷静", "note": "语速放慢，只陈述事实。" }
  ],
  "model_overrides": { "temperature": 0.3, "max_output_tokens": 256 }
}
```

字段全部可选（除 `id` / `name` / `persona.identity`），完整字段见 `crates/persona/personas/` 里的三张卡。

加载时会校验：`identity` 非空、示例对话 ≤ 5 组、静态前缀 ≤ 2400 token（超了会挤掉对话预算，直接报错而不是悄悄截断）。

## 测试

```bash
cargo test --workspace
```

77 个单测，分两块：

- **`llm`（48）**：SSE 分片（逐字节喂入、中文跨包截断）、chunk 解析、用量缓存字段（DeepSeek/OpenAI 两种写法）、错误映射（401/402/429/400/404/5xx）、Quirk 参数剔除、`reasoning_content` 剥离、`max_tokens` 钳制、重试退避。
- **`persona`（29）**：S1~S7 顺序、只有 S1~S4 标记为缓存前缀、前缀在运行时状态变化时不变、换角色前缀必变、摘要注入位置、全局规则优先于角色设定、心情预设校验（缺字段/重复 id）、内置卡片校验与体积上限。

## 设计要点（写代码时别踩的坑）

1. **`reasoning_content` 绝不回传**。DeepSeek 推理模型多轮时若把它放回 `messages`，直接 400。
2. **中文按字节缓冲，不按 chunk 解码**。SSE 一行被 TCP 切断时 `from_utf8_lossy` 会乱码；解码器只在事件凑齐后解码。
3. **参数按能力协商**，不靠模型名 if-else。不支持的参数一律不发。
4. **前缀里禁止放时间戳 / 随机 ID**。否则每轮缓存都失效，延迟和费用一起涨；运行时信息只能进 S7。
5. **角色卡红线不能放宽全局红线**。S1 永远在 S2 之前，且显式声明优先级。

## 下一步

| 里程碑 | 内容 |
| --- | --- |
| M1b | Tauri 插件（`chat_send` / `chat_cancel`）+ `ipc::Channel` 流式推前端 + SQLite 落库 |
| M1c 剩余 | 角色卡 CRUD 与编辑器 UI、缓存命中率实测 |
| M1d | 设置页（服务商 / 模型 / Key / 预算）、用量看板、打包 |
| M3 / M4 | 情绪动画联动、长期记忆与工具调用 |
