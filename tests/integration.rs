//! 不依赖真实网络/GPU 的集成测试：用进程内 HTTP Mock 验证 SSE、Strata 探测与 DSH 协议。

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mt_ai_tui::config::DshAccount;
use mt_ai_tui::dsh::{DshClient, DshError};
use mt_ai_tui::model::ChatTurn;
use mt_ai_tui::openai::{ChatStreamItem, OpenAiEndpoint, stream_chat};
use mt_ai_tui::strata;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

#[derive(Clone, Debug)]
struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl Request {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

#[derive(Clone, Debug)]
struct Response {
    status: u16,
    reason: &'static str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Response {
    fn json(status: u16, value: Value) -> Self {
        let reason = match status {
            200 => "OK",
            400 => "Bad Request",
            401 => "Unauthorized",
            404 => "Not Found",
            _ => "Status",
        };
        Self {
            status,
            reason,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: value.to_string().into_bytes(),
        }
    }

    fn sse(body: impl Into<String>) -> Self {
        Self {
            status: 200,
            reason: "OK",
            headers: vec![("Content-Type".into(), "text/event-stream".into())],
            body: body.into().into_bytes(),
        }
    }

    fn empty(status: u16, reason: &'static str, headers: Vec<(String, String)>) -> Self {
        Self { status, reason, headers, body: Vec::new() }
    }
}

type Handler = Arc<dyn Fn(&Request) -> Response + Send + Sync>;

struct MockServer {
    addr: SocketAddr,
    shutdown: Option<oneshot::Sender<()>>,
    join: tokio::task::JoinHandle<()>,
}

impl MockServer {
    async fn start(handler: Handler) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, mut rx) = oneshot::channel::<()>();
        let join = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut rx => break,
                    accepted = listener.accept() => {
                        if let Ok((stream, _)) = accepted {
                            let handler = handler.clone();
                            tokio::spawn(async move {
                                let _ = serve_connection(stream, handler).await;
                            });
                        }
                    }
                }
            }
        });
        Self { addr, shutdown: Some(tx), join }
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    async fn stop(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        let _ = self.join.await;
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

async fn serve_connection(mut stream: TcpStream, handler: Handler) -> std::io::Result<()> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find(&buf, b"\r\n\r\n") {
            header_end = pos;
            break;
        }
        if buf.len() > 2_000_000 {
            return Ok(());
        }
    }
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split_whitespace();
    let method = first.next().unwrap_or("").to_string();
    let path = first.next().unwrap_or("").to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let content_length: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut body = buf[header_end + 4..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_length);
    let req = Request { method, path, headers, body };
    let resp = handler(&req);
    let mut out = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        resp.status,
        resp.reason,
        resp.body.len()
    );
    for (k, v) in &resp.headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("\r\n");
    stream.write_all(out.as_bytes()).await?;
    stream.write_all(&resp.body).await?;
    stream.flush().await?;
    Ok(())
}

#[tokio::test]
async fn local_strata_sse_stream_and_probe_work_over_http() {
    let captured: Arc<Mutex<Vec<Request>>> = Arc::new(Mutex::new(Vec::new()));
    let cap = captured.clone();
    let server = MockServer::start(Arc::new(move |req| {
        cap.lock().unwrap().push(req.clone());
        match (req.method.as_str(), req.path.as_str()) {
            ("POST", "/v1/chat/completions") => {
                let sse = concat!(
                    "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":null}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"思考一下\"},\"finish_reason\":null}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"你好，\"},\"finish_reason\":null}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"本地世界\"},\"finish_reason\":null}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":4,\"total_tokens\":16}}\n\n",
                    "data: [DONE]\n\n"
                );
                Response::sse(sse)
            }
            ("GET", "/v1/models") => {
                if req.headers.get("authorization").map(String::as_str) != Some("Bearer local-key") {
                    return Response::json(401, json!({"error":{"message":"bad key"}}));
                }
                Response::json(
                    200,
                    json!({"object":"list","data":[{"id":"qwen4-test","max_model_len":32768,"status":{"value":"loaded"}}]}),
                )
            }
            ("GET", "/v1/status") => Response::json(
                200,
                json!({
                    "model":"qwen4-test","loaded":true,"uptime_s":42,"engine":{"version":"0.1.83"},
                    "context":{"native":32768},"concurrency":{"serving":1},"activity":{"requests":3},
                    "machine":{"gpu":{"name":"Mock GPU","used_mib":512.0,"total_mib":8192.0},"ram":{"used_gib":4.0,"total_gib":16.0}}
                }),
            ),
            _ => Response::json(404, json!({"error":{"message":"not found"}})),
        }
    }))
    .await;

    // 1) 流式对话
    let client = reqwest::Client::new();
    let endpoint = OpenAiEndpoint {
        base_url: format!("{}/v1", server.base()),
        api_key: "local-key".into(),
        model: "qwen4-test".into(),
        timeout_secs: 20,
    };
    let turns = vec![ChatTurn { role: "user".into(), content: "你好".into() }];
    let mut items = Vec::new();
    let outcome = stream_chat(&client, &endpoint, &turns, |item| items.push(item)).await.unwrap();
    assert_eq!(outcome.content, "你好，本地世界");
    assert_eq!(outcome.reasoning, "思考一下");
    assert_eq!(outcome.usage.total_tokens, Some(16));
    assert_eq!(outcome.finish_reason.as_deref(), Some("stop"));
    assert!(items.contains(&ChatStreamItem::Content("你好，".into())));
    assert!(items.iter().any(|i| matches!(i, ChatStreamItem::Usage { total_tokens: Some(16), .. })));

    {
        let reqs = captured.lock().unwrap();
        let chat = reqs.iter().find(|r| r.path == "/v1/chat/completions").unwrap();
        assert_eq!(chat.headers.get("authorization").map(String::as_str), Some("Bearer local-key"));
        let body = chat.json();
        assert_eq!(body["model"], "qwen4-test");
        assert_eq!(body["stream"], true);
        assert_eq!(body["messages"][0]["content"], "你好");
    }

    // 2) Strata 探测
    let status = strata::probe(&client, &format!("{}/v1", server.base()), "local-key").await;
    assert!(status.reachable, "{:?}", status.error);
    assert_eq!(status.active_model.as_deref(), Some("qwen4-test"));
    assert_eq!(status.context_length, Some(32768));
    assert_eq!(status.gpu.as_deref(), Some("Mock GPU"));
    assert_eq!(status.engine.as_deref(), Some("Strata Engine 0.1.83"));
    assert_eq!(status.requests, Some(3));
    assert_eq!(status.models.len(), 1);

    // 3) 错误/缺失 API key 应得到带提示的失败
    let unauth = strata::probe(&client, &format!("{}/v1", server.base()), "").await;
    assert!(!unauth.reachable);
    let err = unauth.error.unwrap_or_default();
    assert!(err.contains("api_key"), "unexpected error: {err}");

    server.stop().await;
}

#[tokio::test]
async fn dsh_handshake_basic_auth_and_verify() {
    let connects = Arc::new(AtomicUsize::new(0));
    let connects_h = connects.clone();
    let expected_auth = "Basic dXNlcjpwYXNz"; // user:pass
    let server = MockServer::start(Arc::new(move |req| {
        let authed = req.headers.get("authorization").map(String::as_str) == Some(expected_auth);
        match (req.method.as_str(), req.path.split('?').next().unwrap_or("")) {
            ("GET", "/connect") => {
                if !authed {
                    return Response::empty(401, "Unauthorized", vec![]);
                }
                let path = &req.path;
                if !path.contains("token=good-token") || !path.contains("interactions=answer") {
                    return Response::empty(401, "Unauthorized", vec![]);
                }
                connects_h.fetch_add(1, Ordering::SeqCst);
                Response::empty(
                    302,
                    "Found",
                    vec![
                        ("Location".into(), "./api/remote.mux".into()),
                        ("Set-Cookie".into(), "dsh-auth-test=v2.sig; Max-Age=2592000; Path=/; HttpOnly; SameSite=Strict".into()),
                    ],
                )
            }
            ("POST", "/api/session/modelCatalog") => {
                if !authed || req.headers.get("cookie").map(String::as_str) != Some("dsh-auth-test=v2.sig") {
                    return Response::empty(401, "Unauthorized", vec![]);
                }
                rpc_ok(req, json!({
                    "default":{"provider":"deepseek-official","model":"deepseek-flash","reasoningEffort":"high"},
                    "routableProviders":["deepseek-official","strata-local"],
                    "groups":[
                        {"id":"deepseek-official","name":"DeepSeek","models":[{"id":"deepseek-flash","name":"Flash"}]},
                        {"id":"strata-local","name":"Strata 本地","models":[{"id":"qwen4-35b-a3b-compact","name":"Qwen4"}]}
                    ],
                    "failures":[]
                }))
            }
            ("POST", "/api/session/list") => {
                if !authed || req.headers.get("cookie").map(String::as_str) != Some("dsh-auth-test=v2.sig") {
                    return Response::empty(401, "Unauthorized", vec![]);
                }
                rpc_ok(req, json!({"items":[{"sessionId":"s1","updatedAt":100,"cwd":"/work","running":false,"projections":{"values":{"title":"已有会话"}}}]}))
            }
            _ => Response::empty(404, "Not Found", vec![]),
        }
    }))
    .await;

    let account = DshAccount {
        url: server.base(),
        username: "user".into(),
        password: "pass".into(),
        token: "good-token".into(),
        saved_at: 0,
    };
    let client = DshClient::new(&account, 10).unwrap();
    let info = client.verify_login().await.unwrap();
    assert_eq!(info.session_count, 1);
    assert_eq!(info.model_count, 2);
    assert_eq!(info.provider_count, 2);
    assert_eq!(info.default_model.unwrap().reasoning_effort.as_deref(), Some("high"));
    assert!(connects.load(Ordering::SeqCst) >= 1);
    let sessions = client.list_sessions().await.unwrap();
    assert_eq!(sessions[0].title, "已有会话");

    // 错误令牌 → 认证失败
    let mut bad_token = account.clone();
    bad_token.token = "bad-token".into();
    let client_bad = DshClient::new(&bad_token, 10).unwrap();
    let err = client_bad.verify_login().await.unwrap_err();
    assert!(matches!(err, DshError::Auth(_)), "unexpected: {err}");

    // 错误密码 → 认证失败
    let mut bad_pass = account.clone();
    bad_pass.password = "wrong".into();
    let client_bad = DshClient::new(&bad_pass, 10).unwrap();
    let err = client_bad.verify_login().await.unwrap_err();
    assert!(matches!(err, DshError::Auth(_)), "unexpected: {err}");

    server.stop().await;
}

#[tokio::test]
async fn dsh_prompt_turn_polls_until_idle_and_cancel_rpc_works() {
    let state_calls = Arc::new(AtomicUsize::new(0));
    let prompt_bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let state_h = state_calls.clone();
    let prompts_h = prompt_bodies.clone();
    let server = MockServer::start(Arc::new(move |req| {
        match (req.method.as_str(), req.path.split('?').next().unwrap_or("")) {
            ("GET", "/connect") => Response::empty(
                302,
                "Found",
                vec![("Set-Cookie".into(), "dsh-auth-test=v2.sig; Path=/".into())],
            ),
            ("POST", "/api/session/state") => {
                let n = state_h.fetch_add(1, Ordering::SeqCst);
                let cursor = if n == 0 { 0 } else { 2 };
                rpc_ok(req, json!({"cursor":cursor,"active":true,"running":false,"queue":[],"pendingInput":[]}))
            }
            ("POST", "/api/session/prompt") => {
                prompts_h.lock().unwrap().push(req.json());
                rpc_ok(req, json!({"accepted":true}))
            }
            ("POST", "/api/session/events") => rpc_ok(
                req,
                json!({"cursor":2,"hasMore":false,"records":[
                    {"type":"event","event":{"type":"user/message","seq":0,"time":1000,"data":{"content":[{"type":"text","text":"hi"}],"source":{"kind":"user"}}}},
                    {"type":"event","event":{"type":"assistant/message","seq":1,"time":1001,"data":{"message":{"role":"assistant","content":[{"type":"text","text":"done"}],"source":{"model":"qwen4"}}}}}
                ]}),
            ),
            ("POST", "/api/session/cancel") => rpc_ok(req, json!({"accepted":true})),
            _ => Response::empty(404, "Not Found", vec![]),
        }
    }))
    .await;

    let account = DshAccount {
        url: server.base(),
        username: String::new(),
        password: String::new(),
        token: "tok".into(),
        saved_at: 0,
    };
    let client = DshClient::new(&account, 10).unwrap();
    let mut updates = Vec::new();
    client
        .run_prompt_turn("session-1", "hi", Duration::from_millis(10), Duration::from_secs(5), |update| {
            updates.push(update)
        })
        .await
        .unwrap();
    assert!(!updates.is_empty());
    let last = updates.last().unwrap();
    assert!(last.finished);
    assert_eq!(last.messages.len(), 2);
    assert_eq!(last.messages[0].content, "hi");
    assert_eq!(last.messages[1].content, "done");
    assert_eq!(last.messages[1].model.as_deref(), Some("qwen4"));
    {
        let bodies = prompt_bodies.lock().unwrap();
        assert_eq!(bodies.len(), 1);
        assert_eq!(bodies[0]["type"], "client-request");
        assert_eq!(bodies[0]["payload"]["args"]["request"]["sessionId"], "session-1");
        assert_eq!(bodies[0]["payload"]["args"]["request"]["content"][0]["text"], "hi");
    }
    client.cancel("session-1").await.unwrap();
    server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn strata_control_plane_discovers_profile_and_runs_ops_with_fake_cli() {
    use std::os::unix::fs::PermissionsExt;

    use mt_ai_tui::config::StrataConfig;
    use mt_ai_tui::strata::{StrataOp, discover, run_op};

    let dir = std::env::temp_dir().join(format!("mt-fake-strata-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("strata");
    std::fs::write(
        &script,
        r#"#!/bin/sh
case "$1" in
  --version) echo "strata 9.9.9 (fake build)" ;;
  profile) echo '{"schema_version":1,"ok":true,"profiles":[{"id":"app-1"},{"id":"launch-fake"}]}' ;;
  runtime)
    case "$2" in
      start)
        case "$*" in
          *"--plan"*) echo '{"ok":true,"plan":{"launch":{"model_name":"fake-model","effective":{"host":"127.0.0.1","port":18099}}}}' ;;
          *) echo '{"ok":true,"state":"running"}' ;;
        esac ;;
      stop) echo '{"ok":true,"state":"stopped"}' ;;
      verify) echo '{"ok":true,"verification":{"ok":true}}' ;;
      restart) echo '{"ok":true,"state":"running"}' ;;
    esac ;;
  *) echo '{"ok":false,"error":"unexpected args"}' >&2; exit 2 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let cfg = StrataConfig { command: script.to_string_lossy().to_string(), ..Default::default() };
    let client = reqwest::Client::new();
    let discovery = discover(&cfg, &client).await;
    assert!(discovery.cli_installed, "note: {:?}", discovery.note);
    assert_eq!(discovery.cli_version.as_deref(), Some("strata 9.9.9 (fake build)"));
    assert_eq!(discovery.profile.as_deref(), Some("launch-fake"));
    assert_eq!(discovery.auto_base_url.as_deref(), Some("http://127.0.0.1:18099/v1"));
    assert_eq!(discovery.plan_model.as_deref(), Some("fake-model"));
    assert_eq!(discovery.effective_base_url, "http://127.0.0.1:18099/v1");

    let msg = run_op(StrataOp::Start, &cfg, "launch-fake").await.unwrap();
    assert!(msg.contains("已启动"), "{msg}");
    let msg = run_op(StrataOp::Stop, &cfg, "launch-fake").await.unwrap();
    assert!(msg.contains("已停止"), "{msg}");
    let msg = run_op(StrataOp::Verify, &cfg, "launch-fake").await.unwrap();
    assert!(msg.contains("校验通过"), "{msg}");

    // 失败路径：脚本以 ok=false 拒绝启动
    let fail_script = dir.join("strata-fail");
    std::fs::write(
        &fail_script,
        "#!/bin/sh\necho '{\"ok\":false,\"error\":\"model load failed\"}'\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&fail_script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let fail_cfg = StrataConfig { command: fail_script.to_string_lossy().to_string(), ..Default::default() };
    let err = run_op(StrataOp::Start, &fail_cfg, "launch-fake").await.unwrap_err();
    assert!(err.contains("model load failed"), "{err}");

    let _ = std::fs::remove_dir_all(&dir);
}

fn rpc_ok(req: &Request, value: Value) -> Response {
    let body = req.json();
    let rpc_id = body.get("rpcId").and_then(Value::as_str).unwrap_or("").to_string();
    Response::json(200, json!({"type":"server-response","rpcId":rpc_id,"result":{"ok":true,"value":value}}))
}
