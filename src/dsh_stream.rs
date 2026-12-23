//! DSH 转发事件流（`$events`）WebSocket 客户端：接收审批/提问等 waterfall 请求。
//!
//! 协议：独立 `/connect` 握手获得 Cookie 后连接 `/api/remote.mux`，发送
//! `{"type":"open","streamId":...,"endpoint":"$events","payload":{"args":{}}}`；
//! 服务端通过 `item` 帧下发 `ready`、`waterfall`、`cancel` 等事件。
//! 用户的决定通过 HTTP RPC `$events/result` 回传（见 `DshClient::resolve_forwarded_event`）。

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{connect_async, tungstenite::protocol::Message};

use crate::dsh::{DshClient, DshError};

#[derive(Debug, Clone)]
pub enum DshForwardFrame {
    /// 事件流已建立，后续审批请求都携带这个 clientId。
    Ready { client_id: String, home: Option<String>, cookie: String },
    /// Host 发来的 waterfall 请求（例如 event = "approval/request"）。
    Waterfall { client_id: String, event: String, event_id: String, agent_id: String, request: Value },
    /// Host 取消了某个待处理请求。
    Cancelled { event_id: String },
    /// 连接断开/重连失败（用于提示与清理待确认项）。
    Disconnected { error: Option<String> },
}

/// 在后台维护 `$events` 事件流：断线后每 3 秒重连，直到任务被中止或接收端关闭。
pub async fn run_event_stream(client: Arc<DshClient>, tx: UnboundedSender<DshForwardFrame>) {
    let mut last_error: Option<String> = None;
    loop {
        if tx.is_closed() {
            break;
        }
        match pump_once(&client, &tx).await {
            Ok(()) => {
                last_error = None;
                let _ = tx.send(DshForwardFrame::Disconnected { error: None });
            }
            Err(err) => {
                if last_error.as_deref() != Some(err.as_str()) {
                    last_error = Some(err.clone());
                    let _ = tx.send(DshForwardFrame::Disconnected { error: Some(err) });
                }
            }
        }
        if tx.is_closed() {
            break;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

async fn pump_once(client: &Arc<DshClient>, tx: &UnboundedSender<DshForwardFrame>) -> Result<(), String> {
    let cookie = client.fresh_cookie().await.map_err(|e| format!("握手失败：{e}"))?;
    let url = client.event_stream_url().map_err(|e| e.to_string())?;
    let mut request =
        url.as_str().into_client_request().map_err(|e| format!("构造 WebSocket 请求失败：{e}"))?;
    request
        .headers_mut()
        .insert("Cookie", HeaderValue::from_str(&cookie).map_err(|_| "Cookie 含非法字符".to_string())?);
    if let Some(auth) = client.basic_auth_header() {
        request.headers_mut().insert(
            "Authorization",
            HeaderValue::from_str(&auth).map_err(|_| "Basic Auth 头非法".to_string())?,
        );
    }
    let (mut ws, _resp) = tokio::time::timeout(Duration::from_secs(10), connect_async(request))
        .await
        .map_err(|_| "连接事件流超时".to_string())?
        .map_err(|e| format!("WebSocket 连接失败：{e}"))?;

    let stream_id = uuid::Uuid::new_v4().to_string();
    let open = json!({
        "type": "open",
        "streamId": stream_id,
        "endpoint": "$events",
        "payload": { "args": {} },
    });
    ws.send(Message::Text(open.to_string().into()))
        .await
        .map_err(|e| format!("发送 $events open 失败：{e}"))?;

    let mut client_id: Option<String> = None;
    while let Some(message) = ws.next().await {
        let message = message.map_err(|e| format!("事件流读取失败：{e}"))?;
        match message {
            Message::Text(text) => {
                let value: Value =
                    serde_json::from_str(&text).map_err(|e| format!("事件流 JSON 无法解析：{e}"))?;
                if !handle_mux_frame(&mut client_id, &stream_id, tx, &value, &cookie)? {
                    break;
                }
            }
            Message::Binary(bytes) => {
                if let Ok(text) = std::str::from_utf8(&bytes) {
                    let value: Value =
                        serde_json::from_str(text).map_err(|e| format!("事件流 JSON 无法解析：{e}"))?;
                    if !handle_mux_frame(&mut client_id, &stream_id, tx, &value, &cookie)? {
                        break;
                    }
                }
            }
            Message::Ping(payload) => {
                let _ = ws.send(Message::Pong(payload)).await;
            }
            Message::Close(_) => return Ok(()),
            _ => {}
        }
    }
    Err("事件流连接已关闭".to_string())
}

/// 处理一个 mux 帧；返回 Ok(false) 表示流已结束、应断开重连。
pub fn handle_mux_frame(
    client_id: &mut Option<String>,
    stream_id: &str,
    tx: &UnboundedSender<DshForwardFrame>,
    value: &Value,
    cookie: &str,
) -> Result<bool, String> {
    if value.get("streamId").and_then(Value::as_str) != Some(stream_id) {
        return Ok(true);
    }
    match value.get("type").and_then(Value::as_str) {
        Some("item") => {
            let item = value.get("value").cloned().unwrap_or(Value::Null);
            if let Some(frame) = parse_event_item(client_id, &item, cookie) {
                let _ = tx.send(frame);
            }
            Ok(true)
        }
        Some("end") => Ok(false),
        Some("error") => {
            let message = value.pointer("/error/message").and_then(Value::as_str).unwrap_or("未知错误");
            Err(format!("DSH 事件流错误：{message}"))
        }
        _ => Ok(true),
    }
}

/// 解析 `$events` 流中的一个 logical item（ready / waterfall / cancel / emit）。
pub fn parse_event_item(
    client_id: &mut Option<String>,
    item: &Value,
    cookie: &str,
) -> Option<DshForwardFrame> {
    match item.get("type").and_then(Value::as_str)? {
        "ready" => {
            let id = item.get("clientId").and_then(Value::as_str)?.to_string();
            *client_id = Some(id.clone());
            Some(DshForwardFrame::Ready {
                client_id: id,
                home: item
                    .pointer("/host/home")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string),
                cookie: cookie.to_string(),
            })
        }
        "waterfall" => {
            let cid = client_id.clone()?;
            let event = item.get("event").and_then(Value::as_str)?.to_string();
            let event_id = item.get("eventId").and_then(Value::as_str)?.to_string();
            let agent_id = item.get("agentId").and_then(Value::as_str).unwrap_or("").to_string();
            let request = item.get("request").cloned().unwrap_or(Value::Null);
            Some(DshForwardFrame::Waterfall { client_id: cid, event, event_id, agent_id, request })
        }
        "cancel" => {
            let event_id = item.get("eventId").and_then(Value::as_str)?.to_string();
            Some(DshForwardFrame::Cancelled { event_id })
        }
        _ => None,
    }
}

/// 发起一次事件流连接（供集成测试/诊断使用，直接读到首帧 ready）。
pub async fn probe_event_stream(client: &Arc<DshClient>) -> Result<String, String> {
    let cookie = client.fresh_cookie().await.map_err(|e: DshError| format!("握手失败：{e}"))?;
    let url = client.event_stream_url().map_err(|e| e.to_string())?;
    let mut request =
        url.as_str().into_client_request().map_err(|e| format!("构造 WebSocket 请求失败：{e}"))?;
    request
        .headers_mut()
        .insert("Cookie", HeaderValue::from_str(&cookie).map_err(|_| "Cookie 含非法字符".to_string())?);
    if let Some(auth) = client.basic_auth_header() {
        request.headers_mut().insert(
            "Authorization",
            HeaderValue::from_str(&auth).map_err(|_| "Basic Auth 头非法".to_string())?,
        );
    }
    let (mut ws, _) = tokio::time::timeout(Duration::from_secs(10), connect_async(request))
        .await
        .map_err(|_| "连接事件流超时".to_string())?
        .map_err(|e| format!("WebSocket 连接失败：{e}"))?;
    let stream_id = uuid::Uuid::new_v4().to_string();
    let open =
        json!({ "type": "open", "streamId": stream_id, "endpoint": "$events", "payload": { "args": {} } });
    ws.send(Message::Text(open.to_string().into())).await.map_err(|e| e.to_string())?;
    while let Some(message) = ws.next().await {
        let message = message.map_err(|e| e.to_string())?;
        if let Message::Text(text) = message
            && let Ok(value) = serde_json::from_str::<Value>(&text)
            && let Some(Value::String(id)) = value.pointer("/value/clientId").cloned()
        {
            return Ok(id);
        }
    }
    Err("事件流未返回 ready".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ready_waterfall_and_cancel_frames() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut client_id = None;
        let ready = json!({"type":"ready","clientId":"cid-1","host":{"home":"/home/u"}});
        let frame = handle_mux_frame(
            &mut client_id,
            "s1",
            &tx,
            &json!({"type":"item","streamId":"s1","value":ready}),
            "ck",
        )
        .unwrap();
        assert!(frame);
        let f = rx.try_recv().unwrap();
        match f {
            DshForwardFrame::Ready { client_id: id, home, cookie } => {
                assert_eq!(id, "cid-1");
                assert_eq!(home.as_deref(), Some("/home/u"));
                assert_eq!(cookie, "ck");
            }
            _ => panic!("expected ready"),
        }
        let waterfall = json!({
            "type":"waterfall","event":"approval/request","eventId":"ev-1","agentId":"agent-1",
            "request":{"toolName":"bash","callId":"c1","reason":"执行命令","displayReason":{"en":"run","zh-CN":"运行"}}
        });
        handle_mux_frame(
            &mut client_id,
            "s1",
            &tx,
            &json!({"type":"item","streamId":"s1","value":waterfall}),
            "ck",
        )
        .unwrap();
        match rx.try_recv().unwrap() {
            DshForwardFrame::Waterfall { client_id: id, event, event_id, agent_id, request } => {
                assert_eq!(id, "cid-1");
                assert_eq!(event, "approval/request");
                assert_eq!(event_id, "ev-1");
                assert_eq!(agent_id, "agent-1");
                assert_eq!(request["toolName"], "bash");
            }
            _ => panic!("expected waterfall"),
        }
        let cancel = json!({"type":"cancel","eventId":"ev-1"});
        handle_mux_frame(
            &mut client_id,
            "s1",
            &tx,
            &json!({"type":"item","streamId":"s1","value":cancel}),
            "ck",
        )
        .unwrap();
        assert!(
            matches!(rx.try_recv().unwrap(), DshForwardFrame::Cancelled { event_id } if event_id == "ev-1")
        );
        // 其它 streamId 的帧被忽略
        assert!(
            handle_mux_frame(&mut client_id, "s1", &tx, &json!({"type":"end","streamId":"other"}), "ck")
                .unwrap()
        );
        // end 帧结束当前逻辑流
        assert!(
            !handle_mux_frame(&mut client_id, "s1", &tx, &json!({"type":"end","streamId":"s1"}), "ck")
                .unwrap()
        );
        // 未 ready 的 waterfall 无法关联 clientId
        let mut none_id = None;
        assert!(parse_event_item(&mut none_id, &waterfall, "ck").is_none());
    }
}
