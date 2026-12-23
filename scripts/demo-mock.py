#!/usr/bin/env python3
"""MT (AI-TUI) 的离线演示用 Strata 兼容 Mock 服务（仅用于界面预览 / 无 GPU 试用）。

它实现了 MT 本地模式用到的三个接口：
  GET  /v1/models
  GET  /v1/status
  POST /v1/chat/completions  （stream=true 时按 SSE 返回 reasoning_content 与 content）

用法：
  python3 scripts/demo-mock.py --port 18082
然后在 config.toml 中设置：
  [strata]
  base_url = "http://127.0.0.1:18082/v1"
启动 mt 即可看到流式回复（不会调用任何真实模型）。
"""
from __future__ import annotations

import argparse
import json
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MODEL = "demo-strata-model"

DEMO_ANSWER = """### 本地优先的 AI 工作台

MT 把两种后端放进同一个终端界面：

- **本地 Strata**：驱动本机已安装的 Strata 运行时，模型与推理都在本机完成。
- **在线 DSH**：通过用户名/密码（HTTP Basic Auth）与 API 令牌连接 DSH Web。
- 会话、模型选择、思考过程与工具调用都在同一个界面里呈现。

启动本地 Strata 的示例命令：

```bash
strata runtime start --profile launch-compact-128k --wait 90
```

在 MT 中也可以按 `F4` 打开控制台，再按 `S` 启动；需要停止时按 `X`。
"""

DEMO_REASONING = "用户想要一个简短介绍和启动示例。先给出三点能力，再附上一段可执行的命令。"


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):  # 静默访问日志
        pass

    def _send_json(self, status: int, obj: dict) -> None:
        body = json.dumps(obj, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path.startswith("/v1/models"):
            self._send_json(200, {"object": "list", "data": [{
                "id": MODEL, "object": "model", "owned_by": "strata-mock",
                "max_model_len": 32768, "context_length": 32768,
                "status": {"value": "loaded"},
                "architecture": {"input_modalities": ["text"], "output_modalities": ["text"]},
            }]})
        elif self.path.startswith("/v1/status"):
            self._send_json(200, {
                "service": "strata-mock", "model": MODEL, "loaded": True,
                "started": int(time.time()) - 42, "uptime_s": 42,
                "context": {"native": 32768}, "concurrency": {"serving": 1, "requested": 1},
                "activity": {"requests": 1, "in_flight": 0},
                "engine": {"version": "demo-mock"},
                "machine": {
                    "gpu": {"name": "Demo GPU (mock)", "used_mib": 333.0, "total_mib": 8188.0},
                    "ram": {"used_gib": 8.0, "total_gib": 32.0},
                },
            })
        elif self.path.startswith("/user/balance"):
            # DeepSeek 官方 /user/balance 形状，供在线模型提供方的余额查询演示/测试
            self._send_json(200, {
                "is_available": True,
                "balance_infos": [{
                    "currency": "CNY",
                    "total_balance": "42.50",
                    "granted_balance": "2.50",
                    "topped_up_balance": "40.00",
                }],
            })
        elif self.path.startswith("/health"):
            self._send_json(200, {"ok": True})
        else:
            self._send_json(404, {"error": {"message": "not found"}})

    def do_POST(self):
        if not self.path.startswith("/v1/chat/completions"):
            self._send_json(404, {"error": {"message": "not found"}})
            return
        length = int(self.headers.get("Content-Length", "0"))
        try:
            body = json.loads(self.rfile.read(length) or b"{}")
        except ValueError:
            body = {}
        messages = body.get("messages") or []
        prompt = ""
        for m in reversed(messages):
            if m.get("role") == "user":
                prompt = str(m.get("content", ""))
                break
        answer = DEMO_ANSWER
        if prompt and ("你是谁" in prompt or "介绍你自己" in prompt):
            answer = "你好！我是 **MT** 的演示模型：完全在本机运行的 Strata 兼容 Mock 服务，用来预览 TUI 的流式输出。"
        usage = {"prompt_tokens": 28, "completion_tokens": 160, "total_tokens": 188}
        if not body.get("stream"):
            self._send_json(200, {
                "id": "chatcmpl-demo", "object": "chat.completion", "model": MODEL,
                "choices": [{"index": 0, "message": {"role": "assistant", "content": answer, "reasoning_content": DEMO_REASONING}, "finish_reason": "stop"}],
                "usage": usage,
            })
            return

        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream; charset=utf-8")
        self.send_header("Cache-Control", "no-cache")
        self.send_header("Connection", "close")
        self.end_headers()

        def emit(delta: dict, finish=None) -> None:
            chunk = {"id": "chatcmpl-demo", "object": "chat.completion.chunk", "model": MODEL,
                     "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}
            self.wfile.write(("data: " + json.dumps(chunk, ensure_ascii=False) + "\n\n").encode("utf-8"))
            self.wfile.flush()
            time.sleep(0.035)

        try:
            emit({"role": "assistant", "content": ""})
            for i in range(0, len(DEMO_REASONING), 6):
                emit({"reasoning_content": DEMO_REASONING[i:i + 6]})
            for i in range(0, len(answer), 7):
                emit({"content": answer[i:i + 7]})
            chunk = {"id": "chatcmpl-demo", "object": "chat.completion.chunk", "model": MODEL,
                     "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": usage}
            self.wfile.write(("data: " + json.dumps(chunk, ensure_ascii=False) + "\n\n").encode("utf-8"))
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass


def main() -> None:
    parser = argparse.ArgumentParser(description="MT AI-TUI demo mock (Strata-compatible)")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=18082)
    args = parser.parse_args()
    server = ThreadingHTTPServer((args.host, args.port), Handler)
    print(f"MT demo mock listening on http://{args.host}:{args.port}/v1  (model: {MODEL})", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
