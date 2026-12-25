//! RMAT 离线演示用 Strata 兼容 Mock 服务（纯 Rust 实现，仅用于界面预览 / 无 GPU 试用）。
//!
//! 用法：
//!   rmat-demo --port 18082
//! 然后在 config.toml 中设置 [strata].base_url = "http://127.0.0.1:18082/v1"。

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

const MODEL: &str = "demo-strata-model";

const DEMO_ANSWER: &str = "### 本地优先的 AI 工作台\n\n\
RMAT 把两种后端放进同一个终端界面：\n\n\
- **本地 Strata**：驱动本机已安装的 Strata 运行时，模型与推理都在本机完成。\n\
- **在线 DSH**：通过用户名/密码（HTTP Basic Auth）与 API 令牌连接 DSH Web。\n\
- 会话、模型选择、思考过程与工具调用都在同一个界面里呈现。\n\n\
启动本地 Strata 的示例命令：\n\n\
```bash\n\
strata runtime start --profile launch-compact-128k --wait 90\n\
```\n\n\
在 RMAT 中也可以按 F4 查看/配置/启动/停止/重启本地模型服务（S/X/T），按 F6 控制台启动 Strata，并实时监测硬盘本地模型（M 更换模型）。\n";

const DEMO_REASONING: &str = "用户想要一个简短介绍和启动示例。先给出三点能力，再附上一段可执行的命令。";

fn send_json(stream: &mut TcpStream, status: u16, body: &Value) {
    let text = serde_json::to_string(body).unwrap_or_else(|_| "{}".to_string());
    let bytes = text.as_bytes();
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(bytes);
    let _ = stream.flush();
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn handle_connection(mut stream: TcpStream) {
    let Ok(clone) = stream.try_clone() else { return };
    let mut reader = BufReader::new(clone);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    if method == "GET" {
        if path.starts_with("/v1/models") {
            send_json(
                &mut stream,
                200,
                &json!({
                    "object": "list",
                    "data": [{
                        "id": MODEL,
                        "object": "model",
                        "owned_by": "strata-mock",
                        "max_model_len": 32768,
                        "context_length": 32768,
                        "status": {"value": "loaded"},
                        "architecture": {"input_modalities": ["text"], "output_modalities": ["text"]},
                    }]
                }),
            );
        } else if path.starts_with("/v1/status") {
            send_json(
                &mut stream,
                200,
                &json!({
                    "service": "strata-mock",
                    "model": MODEL,
                    "loaded": true,
                    "started": now_secs().saturating_sub(42),
                    "uptime_s": 42,
                    "context": {"native": 32768},
                    "concurrency": {"serving": 1, "requested": 1},
                    "activity": {"requests": 1, "in_flight": 0},
                    "engine": {"version": "demo-mock"},
                    "machine": {
                        "gpu": {"name": "Demo GPU (mock)", "used_mib": 333.0, "total_mib": 8188.0},
                        "ram": {"used_gib": 8.0, "total_gib": 32.0},
                    }
                }),
            );
        } else if path.starts_with("/user/balance") {
            send_json(
                &mut stream,
                200,
                &json!({
                    "is_available": true,
                    "balance_infos": [{
                        "currency": "CNY",
                        "total_balance": "42.50",
                        "granted_balance": "2.50",
                        "topped_up_balance": "40.00",
                    }]
                }),
            );
        } else if path.starts_with("/health") {
            send_json(&mut stream, 200, &json!({"ok": true}));
        } else {
            send_json(&mut stream, 404, &json!({"error": {"message": "not found"}}));
        }
        return;
    }
    if method != "POST" || !path.starts_with("/v1/chat/completions") {
        send_json(&mut stream, 404, &json!({"error": {"message": "not found"}}));
        return;
    }
    let mut body_bytes = vec![0u8; content_length];
    if content_length > 0 && reader.read_exact(&mut body_bytes).is_err() {
        return;
    }
    let body: Value = serde_json::from_slice(&body_bytes).unwrap_or_else(|_| json!({}));
    let prompt = body
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|messages| {
            messages.iter().rev().find(|m| m.get("role").and_then(Value::as_str) == Some("user"))
        })
        .and_then(|m| m.get("content"))
        .map(|content| content.as_str().map(str::to_string).unwrap_or_else(|| content.to_string()))
        .unwrap_or_default();
    let answer = if prompt.contains("你是谁") || prompt.contains("介绍你自己") {
        "你好！我是 **RMAT** 的演示模型：完全在本机运行的 Strata 兼容 Mock 服务，用来预览 TUI 的流式输出。"
            .to_string()
    } else {
        DEMO_ANSWER.to_string()
    };
    let usage = json!({"prompt_tokens": 28, "completion_tokens": 160, "total_tokens": 188});
    let streaming = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
    if !streaming {
        send_json(
            &mut stream,
            200,
            &json!({
                "id": "chatcmpl-demo",
                "object": "chat.completion",
                "model": MODEL,
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": answer,
                        "reasoning_content": DEMO_REASONING,
                    },
                    "finish_reason": "stop",
                }],
                "usage": usage,
            }),
        );
        return;
    }
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    let emit = |stream: &mut TcpStream, delta: Value, finish: Option<&str>| -> bool {
        let chunk = json!({
            "id": "chatcmpl-demo",
            "object": "chat.completion.chunk",
            "model": MODEL,
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
        });
        let line = format!("data: {chunk}\n\n");
        if stream.write_all(line.as_bytes()).is_err() || stream.flush().is_err() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(35));
        true
    };
    if !emit(&mut stream, json!({"role": "assistant", "content": ""}), None) {
        return;
    }
    let reasoning_chars: Vec<char> = DEMO_REASONING.chars().collect();
    for chunk in reasoning_chars.chunks(6) {
        let text: String = chunk.iter().collect();
        if !emit(&mut stream, json!({"reasoning_content": text}), None) {
            return;
        }
    }
    let answer_chars: Vec<char> = answer.chars().collect();
    for chunk in answer_chars.chunks(7) {
        let text: String = chunk.iter().collect();
        if !emit(&mut stream, json!({"content": text}), None) {
            return;
        }
    }
    let chunk = json!({
        "id": "chatcmpl-demo",
        "object": "chat.completion.chunk",
        "model": MODEL,
        "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
        "usage": usage,
    });
    let _ = stream.write_all(format!("data: {chunk}\n\n").as_bytes());
    let _ = stream.write_all(b"data: [DONE]\n\n");
    let _ = stream.flush();
}

fn main() {
    let mut host = "127.0.0.1".to_string();
    let mut port = 18082u16;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--host" => {
                if let Some(v) = args.next() {
                    host = v;
                }
            }
            "--port" => {
                if let Some(v) = args.next().and_then(|v| v.parse().ok()) {
                    port = v;
                }
            }
            "-h" | "--help" => {
                println!(
                    "RMAT demo mock (Strata-compatible)\n\n用法: rmat-demo [--host 127.0.0.1] [--port 18082]"
                );
                return;
            }
            _ => {}
        }
    }
    let addr = format!("{host}:{port}");
    let listener = match TcpListener::bind(&addr) {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("rmat-demo: 无法监听 {addr}: {err}");
            std::process::exit(1);
        }
    };
    println!("RMAT demo mock listening on http://{addr}/v1  (model: {MODEL})");
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                std::thread::spawn(move || handle_connection(stream));
            }
            Err(err) => eprintln!("rmat-demo: 连接错误: {err}"),
        }
    }
}
