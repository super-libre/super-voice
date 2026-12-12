// SPDX-License-Identifier: GPL-3.0-only
//! `/v1/mcp` end to end: Super Voice's MCP server on a real daemon, which has
//! no model installed.
//!
//! Over the Unix socket a session token reaches it, as a test or the CLI
//! does. Over the TCP listener an assistant reaches it with its key, and with
//! nothing else: not with an `Origin`, and not with a session token. The
//! daemon runs in a home of its own, with `HOME` the test's, so connecting an
//! assistant writes only there.

mod common;

use common::{Method, StatusCode, TestDaemon};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::client::conn::http1::handshake;
use serde_json::{Value, json};
use std::path::PathBuf;
use super_voice_shared::daemon::http_client;

/// What `POST /v1/mcp` answered: the status, the content type, and the body.
struct Answer {
    status: StatusCode,
    content_type: String,
    /// The `Mcp-Session-Id` the daemon named the connection, if any.
    session_id: Option<String>,
    body: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", self.body))
    }

    /// The JSON-RPC message in the stream's one `message` event.
    fn message(&self) -> Value {
        assert_eq!(self.content_type, "text/event-stream", "{}", self.body);
        assert!(self.body.starts_with(": stream-open"), "{}", self.body);
        let data = self
            .body
            .split("\n\n")
            .find_map(|frame| {
                frame
                    .strip_prefix("event: message\ndata: ")
                    .map(str::to_string)
            })
            .unwrap_or_else(|| panic!("no message event: {}", self.body));
        serde_json::from_str(&data).expect("the event's data is JSON")
    }
}

/// Where a request goes.
enum Via<'a> {
    Socket(&'a PathBuf),
    Tcp(u16),
}

/// `method /v1/mcp`, with `body`, the bearer `token`, and `headers`.
async fn send(
    via: &Via<'_>,
    method: Method,
    token: Option<&str>,
    headers: &[(&str, &str)],
    body: &str,
) -> Answer {
    let host = match via {
        Via::Socket(_) => "voice.local".to_string(),
        Via::Tcp(port) => format!("127.0.0.1:{port}"),
    };
    let mut request = hyper::Request::builder()
        .method(method)
        .uri("/v1/mcp")
        .header("host", host)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request
        .body(Full::new(Bytes::from(body.to_string())))
        .expect("build request");
    let response = match via {
        Via::Socket(socket) => {
            let stream = super_engine_client::local::connect(socket)
                .await
                .expect("connect");
            exchange(stream, request).await
        }
        Via::Tcp(port) => {
            let stream = tokio::net::TcpStream::connect(("127.0.0.1", *port))
                .await
                .expect("connect over TCP");
            exchange(stream, request).await
        }
    };
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let session_id = response
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("read the body")
        .to_bytes();
    Answer {
        status,
        content_type,
        session_id,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

async fn exchange<S>(
    stream: S,
    request: hyper::Request<Full<Bytes>>,
) -> hyper::Response<hyper::body::Incoming>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let io = hyper_util::rt::TokioIo::new(stream);
    let (mut sender, connection) = handshake::<_, Full<Bytes>>(io).await.expect("handshake");
    tokio::spawn(async move {
        let _ = connection.await;
    });
    sender.send_request(request).await.expect("send request")
}

async fn post(via: &Via<'_>, token: &str, message: &Value) -> Answer {
    send(via, Method::POST, Some(token), &[], &message.to_string()).await
}

/// A daemon in a home of its own, which finds Codex there, with its TCP
/// listener on `port` when given.
async fn start(label: &str, port: Option<u16>) -> TestDaemon {
    let builder = common::daemon(label);
    let home = builder.home().root().join("home");
    std::fs::create_dir_all(home.join(".codex")).expect("mkdir .codex");
    if let Some(port) = port {
        let config = builder.home().config.join("super-voice/daemon.ron");
        std::fs::create_dir_all(config.parent().expect("parent")).expect("mkdir");
        std::fs::write(
            &config,
            format!(
                r#"(
    audio: (theme: "classic", volume: 100),
    transcription: (preferred_model: ""),
    http: (tcp: (port: {port})),
)"#
            ),
        )
        .expect("write config");
    }
    builder
        .env("HOME", &home)
        // Named as well: Windows finds the home folder without `HOME`, and
        // Codex's folder must be this one, never the user's.
        .env("CODEX_HOME", home.join(".codex"))
        .env("SUPER_VOICE_TREAT_AS_OFFICIAL", "1")
        // No desktop notification reaches whoever runs the suite.
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus")
        .start()
        .await
}

async fn token(daemon: &TestDaemon, scopes: &[&str]) -> String {
    http_client::auth_request(daemon.socket().to_path_buf(), "mcp test", scopes)
        .await
        .expect("auth_request")
        .session_token
}

fn initialize() -> Value {
    json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1" },
        },
    })
}

fn tool_names(answer: &Answer) -> Vec<String> {
    answer.json()["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| tool["name"].as_str().expect("name").to_string())
        .collect()
}

#[tokio::test]
async fn a_session_starts_and_lists_the_tools_it_may_use() {
    let daemon = start("mcp-session", None).await;
    let socket = daemon.socket().to_path_buf();
    let via = Via::Socket(&socket);
    let both = token(&daemon, &["speak", "transcribe"]).await;

    let answer = post(&via, &both, &initialize()).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    assert_eq!(answer.content_type, "application/json");
    let result = &answer.json()["result"];
    assert_eq!(result["protocolVersion"], "2025-11-25");
    assert_eq!(result["serverInfo"]["name"], "super-voice");
    assert!(
        result["instructions"]
            .as_str()
            .is_some_and(|text| text.contains("only while the user is talking to you by voice")),
        "{result}"
    );

    let answer = post(
        &via,
        &both,
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert_eq!(answer.status, StatusCode::ACCEPTED);
    assert!(answer.body.is_empty(), "{}", answer.body);

    let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
    let answer = post(&via, &both, &list).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    assert_eq!(tool_names(&answer), ["speak", "listen"]);

    let speak_only = token(&daemon, &["speak"]).await;
    assert_eq!(tool_names(&post(&via, &speak_only, &list).await), ["speak"]);
    let status_only = token(&daemon, &["status"]).await;
    assert!(tool_names(&post(&via, &status_only, &list).await).is_empty());

    let answer = post(
        &via,
        &both,
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }),
    )
    .await;
    assert_eq!(
        answer.json(),
        json!({ "jsonrpc": "2.0", "id": 3, "result": {} })
    );
}

/// With no model, each tool answers with an error the model sees, over the
/// stream, and `listen` fails before the microphone opens.
#[tokio::test]
async fn a_tool_with_no_model_answers_with_an_error() {
    let daemon = start("mcp-no-model", None).await;
    let socket = daemon.socket().to_path_buf();
    let via = Via::Socket(&socket);
    let both = token(&daemon, &["speak", "transcribe", "status"]).await;

    let answer = post(
        &via,
        &both,
        &json!({
            "jsonrpc": "2.0", "id": "s", "method": "tools/call",
            "params": { "name": "speak", "arguments": { "text": "Hello." } },
        }),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let message = answer.message();
    assert_eq!(message["id"], "s");
    assert_eq!(message["result"]["isError"], true, "{message}");

    let answer = post(
        &via,
        &both,
        &json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "listen", "arguments": {} },
        }),
    )
    .await;
    let message = answer.message();
    assert_eq!(message["id"], 4);
    assert_eq!(message["result"]["isError"], true, "{message}");
    assert!(
        message["result"]["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("speech to text model")),
        "{message}"
    );
    let status = http_client::status(socket.clone(), &both)
        .await
        .expect("status");
    assert!(!status.stt.busy, "nothing is recording: {status:?}");
}

/// What is not one MCP message is answered as MCP says.
#[tokio::test]
async fn what_is_not_a_message_is_refused() {
    let daemon = start("mcp-refused", None).await;
    let socket = daemon.socket().to_path_buf();
    let via = Via::Socket(&socket);
    let both = token(&daemon, &["speak", "transcribe"]).await;

    let answer = send(&via, Method::POST, Some(&both), &[], "{not json").await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.json()["error"]["code"], -32700);

    let answer = post(
        &via,
        &both,
        &json!([{ "jsonrpc": "2.0", "id": 1, "method": "ping" }]),
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.json()["error"]["code"], -32600);

    let answer = post(
        &via,
        &both,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "resources/list" }),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.json()["error"]["code"], -32601);

    let answer = send(
        &via,
        Method::POST,
        Some(&both),
        &[("mcp-protocol-version", "1999-01-01")],
        &initialize().to_string(),
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.body);

    let answer = send(&via, Method::GET, Some(&both), &[], "").await;
    assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED);

    let answer = send(&via, Method::POST, None, &[], &initialize().to_string()).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);

    // A cancel for a call that is not running is still a notification.
    let answer = post(
        &via,
        &both,
        &json!({
            "jsonrpc": "2.0", "method": "notifications/cancelled",
            "params": { "requestId": 99 },
        }),
    )
    .await;
    assert_eq!(answer.status, StatusCode::ACCEPTED);
}

/// A port nothing listens on, for the daemon's TCP listener.
fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port()
}

/// Over TCP an assistant gets in with its key alone; a page, a session
/// token, and a key revoked do not get in.
#[tokio::test]
async fn an_assistant_gets_in_over_tcp_with_its_key_alone() {
    let port = free_port();
    let daemon = start("mcp-tcp", Some(port)).await;
    let settings = token(&daemon, &["settings", "speak", "transcribe"]).await;
    let via = Via::Tcp(port);

    let (status, list) = daemon
        .request(Method::GET, "/assistants", Some(&settings), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list["address"],
        format!("http://127.0.0.1:{port}/v1/mcp"),
        "the daemon took the test's port"
    );
    let (status, _) = daemon
        .request(
            Method::POST,
            "/assistants/codex/connect",
            Some(&settings),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = daemon
        .request(Method::GET, "/assistants/codex/key", Some(&settings), None)
        .await;
    let key = body["key"].as_str().expect("key").to_string();

    let answer = post(&via, &key, &initialize()).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let instructions = answer.json()["result"]["instructions"].clone();
    assert!(
        instructions
            .as_str()
            .is_some_and(|text| text.contains("only while the user is talking to you by voice")),
        "{instructions}"
    );
    // Codex keeps the plugin's tools from its model by their marks. Its
    // model gets `context`, for the user's answer to a spoken reply.
    let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
    assert_eq!(
        tool_names(&post(&via, &key, &list).await),
        [
            "speak", "listen", "context", "stop", "status", "session", "turn", "announce"
        ]
    );
    // A key made by hand is for a client with no plugin of Super Voice's.
    // Its model gets `context`, for its own `listen` and the user's next
    // dictation.
    let (status, made) = daemon
        .request(
            Method::POST,
            "/assistants/keys",
            Some(&settings),
            Some(&json!({ "name": "My editor" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let by_hand = made["key"].as_str().expect("key").to_string();
    assert_eq!(
        tool_names(&post(&via, &by_hand, &list).await),
        ["speak", "listen", "context"]
    );

    let page = send(
        &via,
        Method::POST,
        Some(&key),
        &[("origin", "http://127.0.0.1:8910")],
        &initialize().to_string(),
    )
    .await;
    assert_eq!(page.status, StatusCode::FORBIDDEN, "{}", page.body);
    assert_eq!(page.json()["data"]["reason"], "browser_not_allowed");

    let session = post(&via, &settings, &initialize()).await;
    assert_eq!(session.status, StatusCode::UNAUTHORIZED, "{}", session.body);

    let (status, _) = daemon
        .request(Method::DELETE, "/assistants/codex", Some(&settings), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let revoked = post(&via, &key, &initialize()).await;
    assert_eq!(revoked.status, StatusCode::UNAUTHORIZED, "{}", revoked.body);
}

/// A tool call to `name` with `arguments`.
fn call(id: u64, name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": { "name": name, "arguments": arguments },
    })
}

/// What a tool call answered, as text.
fn said(answer: &Answer) -> String {
    let message = answer.message();
    message["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no text: {message}"))
        .to_string()
}

/// Each session of an assistant is its own: listed apart, with its folder,
/// and its name and its plugin's version when its plugin says them.
/// The plugin's tools are offered to Claude Code and Codex, for the app
/// alone; `announce` says nothing once the user turns announcing off; and a
/// session ends when its plugin says so, or its assistant is disconnected.
/// A session takes messages while its plugin asks for them: only then can
/// it be picked as the target, or sent one. A message is handed out once and
/// settled once; a muted session says so, and the pin goes when cleared.
#[tokio::test]
async fn a_session_is_picked_sent_a_message_and_muted() {
    let port = free_port();
    let daemon = start("mcp-messages", Some(port)).await;
    let settings = token(&daemon, &["settings", "speak", "transcribe"]).await;
    let via = Via::Tcp(port);
    let (status, _) = daemon
        .request(
            Method::POST,
            "/assistants/codex/connect",
            Some(&settings),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = daemon
        .request(Method::GET, "/assistants/codex/key", Some(&settings), None)
        .await;
    let key = body["key"].as_str().expect("key").to_string();
    post(&via, &key, &initialize()).await;
    let one = json!({ "id": "s1", "folder": "/home/me/app" });
    post(
        &via,
        &key,
        &call(2, "session", json!({ "event": "start", "session": one })),
    )
    .await;
    let codex = |list: &Value| list["assistants"][1].clone();
    let which = json!({ "assistant": "codex", "session": "s1" });

    // Its plugin has not asked for messages: it takes none.
    let (_, list) = daemon
        .request(Method::GET, "/assistants", Some(&settings), None)
        .await;
    assert!(
        codex(&list)["sessions"][0]
            .get("accepts_messages")
            .is_none(),
        "{list}"
    );
    assert!(list.get("focus").is_none(), "{list}");
    let (status, refused) = daemon
        .request(
            Method::PUT,
            "/assistants/target",
            Some(&settings),
            Some(&which),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error_code"], "session_cannot_take_messages");
    let message =
        json!({ "assistant": "codex", "session": "s1", "text": "Run the tests.", "spoken": true });
    let (status, refused) = daemon
        .request(
            Method::POST,
            "/assistants/messages",
            Some(&settings),
            Some(&message),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");

    // The `assistants` topic says what changes from here on.
    let (_events, mut events) = common::subscribe(daemon.socket(), &settings, "assistants").await;

    // It asks, and now takes them.
    let inbox = json!({ "event": "inbox", "session": one });
    let taken = post(&via, &key, &call(3, "session", inbox.clone())).await;
    assert_eq!(
        serde_json::from_str::<Value>(&said(&taken)).expect("JSON"),
        json!({ "messages": [] })
    );
    let (status, list) = daemon
        .request(
            Method::PUT,
            "/assistants/target",
            Some(&settings),
            Some(&which),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(codex(&list)["sessions"][0]["accepts_messages"], true);
    assert_eq!(
        list["focus"],
        json!({ "assistant": "codex", "session": "s1", "by": "pin", "until": null })
    );
    let heard = common::read_events_until(&mut events, "focus_changed").await;
    assert!(heard.contains(r#""by":"pin""#), "{heard}");

    let (status, queued) = daemon
        .request(
            Method::POST,
            "/assistants/messages",
            Some(&settings),
            Some(&message),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{queued}");
    assert_eq!(queued["state"], "queued");
    let id = queued["id"].as_str().expect("id").to_string();
    let heard = common::read_events_until(&mut events, r#""state":"queued""#).await;
    assert!(heard.contains(&id), "{heard}");
    let blank = json!({ "assistant": "codex", "session": "s1", "text": "  " });
    let (status, refused) = daemon
        .request(
            Method::POST,
            "/assistants/messages",
            Some(&settings),
            Some(&blank),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let gone = json!({ "assistant": "codex", "session": "s9", "text": "Hi." });
    let (status, refused) = daemon
        .request(
            Method::POST,
            "/assistants/messages",
            Some(&settings),
            Some(&gone),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{refused}");

    let taken = post(&via, &key, &call(4, "session", inbox.clone())).await;
    assert_eq!(
        serde_json::from_str::<Value>(&said(&taken)).expect("JSON"),
        json!({ "messages": [{ "id": id, "session": "s1", "text": "Run the tests.", "spoken": true }] })
    );
    let taken = post(&via, &key, &call(5, "session", inbox)).await;
    assert_eq!(
        serde_json::from_str::<Value>(&said(&taken)).expect("JSON"),
        json!({ "messages": [] }),
        "handed out once"
    );
    let delivered =
        json!({ "event": "delivered", "message": id, "outcome": "sent", "session": one });
    let settled = post(&via, &key, &call(6, "session", delivered.clone())).await;
    assert_eq!(said(&settled), "Noted.");
    let heard = common::read_events_until(&mut events, r#""state":"delivered""#).await;
    assert!(heard.contains(&id), "{heard}");
    let again = post(&via, &key, &call(7, "session", delivered)).await;
    assert!(
        said(&again).starts_with("No such message"),
        "{}",
        said(&again)
    );

    // Muted, the session says so, and so does its status.
    let mute = json!({ "assistant": "codex", "session": "s1", "muted": true });
    let (status, list) = daemon
        .request(
            Method::PATCH,
            "/assistants/sessions",
            Some(&settings),
            Some(&mute),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(codex(&list)["sessions"][0]["muted"], true);
    let heard = common::read_events_until(&mut events, r#""muted":true"#).await;
    assert!(heard.contains(r#""event":"session_state""#), "{heard}");
    let status_now = post(&via, &key, &call(8, "status", json!({ "session": one }))).await;
    assert_eq!(
        serde_json::from_str::<Value>(&said(&status_now)).expect("JSON")["muted"],
        true
    );
    let (status, list) = daemon
        .request(
            Method::PATCH,
            "/assistants/codex",
            Some(&settings),
            Some(&json!({ "speaks_aloud": false })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(codex(&list)["speaks_aloud"], false);

    let (status, list) = daemon
        .request(Method::DELETE, "/assistants/target", Some(&settings), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert!(list.get("focus").is_none(), "{list}");
}

/// Muting every assistant quiets each session, though none is muted on its
/// own: the list says so at its top, the `assistants` topic says it
/// changed, and a session's `speak` says nothing. Unmuting gives its voice
/// back.
#[tokio::test]
async fn muting_every_assistant_quiets_each_session() {
    let port = free_port();
    let daemon = start("mcp-all-muted", Some(port)).await;
    let settings = token(&daemon, &["settings", "speak", "transcribe"]).await;
    let via = Via::Tcp(port);
    let (status, _) = daemon
        .request(
            Method::POST,
            "/assistants/codex/connect",
            Some(&settings),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = daemon
        .request(Method::GET, "/assistants/codex/key", Some(&settings), None)
        .await;
    let key = body["key"].as_str().expect("key").to_string();
    post(&via, &key, &initialize()).await;
    let one = json!({ "id": "s1", "folder": "/home/me/app" });
    post(
        &via,
        &key,
        &call(2, "session", json!({ "event": "start", "session": one })),
    )
    .await;
    let (_, list) = daemon
        .request(Method::GET, "/assistants", Some(&settings), None)
        .await;
    assert!(list.get("muted").is_none(), "{list}");
    let (_events, mut events) = common::subscribe(daemon.socket(), &settings, "assistants").await;

    let (status, body) = daemon
        .request(
            Method::POST,
            "/settings/assistants_muted",
            Some(&settings),
            Some(&json!({ "enabled": true })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["assistants_muted"], true);
    common::read_events_until(&mut events, "assistants_changed").await;
    let (_, list) = daemon
        .request(Method::GET, "/assistants", Some(&settings), None)
        .await;
    assert_eq!(list["muted"], true, "{list}");
    let session = &list["assistants"][1]["sessions"][0];
    assert!(session.get("muted").is_none(), "its own mute: {list}");
    let status_now = post(&via, &key, &call(3, "status", json!({ "session": one }))).await;
    assert_eq!(
        serde_json::from_str::<Value>(&said(&status_now)).expect("JSON")["muted"],
        true
    );
    let spoken = post(
        &via,
        &key,
        &call(4, "speak", json!({ "text": "Hello.", "session": one })),
    )
    .await;
    assert!(said(&spoken).starts_with("Not said"), "{}", said(&spoken));

    let (status, _) = daemon
        .request(
            Method::POST,
            "/settings/assistants_muted",
            Some(&settings),
            Some(&json!({ "enabled": false })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = daemon
        .request(Method::GET, "/assistants", Some(&settings), None)
        .await;
    assert!(list.get("muted").is_none(), "{list}");
    let status_now = post(&via, &key, &call(5, "status", json!({ "session": one }))).await;
    assert_eq!(
        serde_json::from_str::<Value>(&said(&status_now)).expect("JSON")["muted"],
        false
    );
}

#[tokio::test]
async fn an_assistants_sessions_are_its_own() {
    let port = free_port();
    let daemon = start("mcp-sessions", Some(port)).await;
    let settings = token(&daemon, &["settings", "speak", "transcribe"]).await;
    let via = Via::Tcp(port);
    let (status, _) = daemon
        .request(
            Method::POST,
            "/assistants/codex/connect",
            Some(&settings),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = daemon
        .request(Method::GET, "/assistants/codex/key", Some(&settings), None)
        .await;
    let key = body["key"].as_str().expect("key").to_string();

    let answer = post(&via, &key, &initialize()).await;
    assert!(answer.session_id.is_some(), "the connection gets an id");

    let listed = post(
        &via,
        &key,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    )
    .await;
    assert_eq!(
        tool_names(&listed),
        [
            "speak", "listen", "context", "stop", "status", "session", "turn", "announce"
        ]
    );
    // The model's own tools first, the plugin's marked for the app alone.
    for tool in &listed.json()["result"]["tools"].as_array().expect("tools")[3..] {
        assert_eq!(tool["_meta"]["ui"]["visibility"], json!(["app"]), "{tool}");
    }

    let one = json!({ "id": "s1", "folder": "/home/me/app" });
    let two = json!({ "id": "s2", "name": "Release notes", "plugin_version": "0.3.0" });
    let started = post(
        &via,
        &key,
        &call(3, "session", json!({ "event": "start", "session": one })),
    )
    .await;
    assert_eq!(said(&started), "Started.");
    post(
        &via,
        &key,
        &call(4, "session", json!({ "event": "start", "session": two })),
    )
    .await;
    let sessions = |list: &Value| list["assistants"][1]["sessions"].clone();
    let (_, list) = daemon
        .request(Method::GET, "/assistants", Some(&settings), None)
        .await;
    assert_eq!(list["assistants"][1]["id"], "codex");
    let open = sessions(&list);
    assert_eq!(open.as_array().map(Vec::len), Some(2), "{list}");
    assert_eq!(open[0]["id"], "s1");
    assert_eq!(open[0]["folder"], "/home/me/app");
    assert!(open[0].get("name").is_none(), "{list}");
    assert!(open[0].get("plugin_version").is_none(), "{list}");
    assert_eq!(open[1]["name"], "Release notes");
    assert_eq!(open[1]["plugin_version"], "0.3.0");
    assert_eq!(open[1]["speaking"], false);

    let status = post(&via, &key, &call(5, "status", json!({ "session": one }))).await;
    assert_eq!(
        serde_json::from_str::<Value>(&said(&status)).expect("JSON"),
        json!({
            "speaking": false, "listening": false, "talk": true, "autosend": true,
            "muted": false,
        })
    );
    let stopped = post(&via, &key, &call(6, "stop", json!({ "session": two }))).await;
    assert_eq!(
        said(&stopped),
        "Nothing of this session's was playing or recording."
    );

    let (status, _) = daemon
        .request(
            Method::PATCH,
            "/assistants/codex",
            Some(&settings),
            Some(&json!({ "announce_when_needed": false })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let announced = post(
        &via,
        &key,
        &call(
            7,
            "announce",
            json!({ "text": "Codex needs you.", "session": one }),
        ),
    )
    .await;
    assert!(said(&announced).contains("turned announcing off"));

    let ended = post(
        &via,
        &key,
        &call(8, "session", json!({ "event": "end", "session": one })),
    )
    .await;
    assert_eq!(said(&ended), "Ended.");
    // Codex names its own session in `_meta`, with an agent's thread.
    let by_codex = json!({
        "jsonrpc": "2.0", "id": 9, "method": "tools/call",
        "params": {
            "name": "status", "arguments": {},
            "_meta": { "sessionId": "root-9", "threadId": "thread-1" },
        },
    });
    post(&via, &key, &by_codex).await;
    let (_, list) = daemon
        .request(Method::GET, "/assistants", Some(&settings), None)
        .await;
    let open = sessions(&list);
    let ids: Vec<&str> = open
        .as_array()
        .expect("sessions")
        .iter()
        .map(|session| session["id"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(ids, ["s2", "root-9"], "{list}");
    assert_eq!(open[1]["agents"], 1);

    // A call that names nothing, over a connection a session named itself
    // on, is that session's.
    let connection = [("mcp-session-id", "conn-1")];
    for body in [
        call(10, "status", json!({ "session": { "id": "s3" } })),
        call(11, "status", json!({})),
    ] {
        send(
            &via,
            Method::POST,
            Some(&key),
            &connection,
            &body.to_string(),
        )
        .await;
    }
    let (_, list) = daemon
        .request(Method::GET, "/assistants", Some(&settings), None)
        .await;
    let ids: Vec<String> = sessions(&list)
        .as_array()
        .expect("sessions")
        .iter()
        .map(|session| session["id"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(ids, ["s2", "root-9", "s3"], "{list}");

    let (status, _) = daemon
        .request(Method::DELETE, "/assistants/codex", Some(&settings), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = daemon
        .request(Method::GET, "/assistants", Some(&settings), None)
        .await;
    assert_eq!(sessions(&list), json!([]), "disconnecting forgets them");
}

/// OpenCode's plugin is told whether the user lets a prompt dictated into
/// it send by itself, from OpenCode's own switch, which Claude Code's leaves
/// alone.
#[tokio::test]
async fn opencode_is_told_whether_a_dictated_prompt_sends_by_itself() {
    let port = free_port();
    let daemon = start("mcp-opencode-autosend", Some(port)).await;
    std::fs::create_dir_all(daemon.home().config.join("opencode")).expect("OpenCode has run");
    let settings = token(&daemon, &["settings"]).await;
    let via = Via::Tcp(port);
    let (status, _) = daemon
        .request(
            Method::POST,
            "/assistants/opencode/connect",
            Some(&settings),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = daemon
        .request(
            Method::GET,
            "/assistants/opencode/key",
            Some(&settings),
            None,
        )
        .await;
    let key = body["key"].as_str().expect("key").to_string();
    post(&via, &key, &initialize()).await;

    let session = json!({ "id": "ses_1", "folder": "/home/me/app" });
    let mut id = 1;
    let mut autosends = async || {
        id += 1;
        let status = post(
            &via,
            &key,
            &call(id, "status", json!({ "session": session })),
        )
        .await;
        serde_json::from_str::<Value>(&said(&status)).expect("JSON")["autosend"].clone()
    };
    let set = async |assistant: &str, on: bool| {
        let (status, _) = daemon
            .request(
                Method::PATCH,
                &format!("/assistants/{assistant}"),
                Some(&settings),
                Some(&json!({ "autosend_dictated_prompts": on })),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
    };
    assert_eq!(autosends().await, true, "on until the user turns it off");
    set("opencode", false).await;
    assert_eq!(autosends().await, false);
    set("opencode", true).await;
    set("claude-code", false).await;
    assert_eq!(autosends().await, true, "Claude Code's switch is its own");
}

/// An assistant's turns are timed, and `GET /assistants/{id}/timings`
/// answers them with their summary. Only the times are kept: what the user
/// and the assistant said is in neither the answer nor the file.
#[tokio::test]
async fn an_assistants_turns_are_timed_without_their_words() {
    let port = free_port();
    let daemon = start("mcp-timings", Some(port)).await;
    let settings = token(&daemon, &["settings", "speak", "transcribe"]).await;
    let via = Via::Tcp(port);
    let (status, _) = daemon
        .request(
            Method::POST,
            "/assistants/codex/connect",
            Some(&settings),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = daemon
        .request(Method::GET, "/assistants/codex/key", Some(&settings), None)
        .await;
    let key = body["key"].as_str().expect("key").to_string();
    post(&via, &key, &initialize()).await;

    let (status, empty) = daemon
        .request(
            Method::GET,
            "/assistants/codex/timings",
            Some(&settings),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(empty["exchanges"], json!([]));
    assert_eq!(empty["summary"]["turns"], 0);
    assert_eq!(empty["waits"]["answer"], json!([]));

    let session = json!({ "id": "s1" });
    let prompt = "Rename the secret project files.";
    let reply = "Renamed the secret project files.";
    post(
        &via,
        &key,
        &call(
            2,
            "turn",
            json!({ "event": "prompt", "text": prompt, "spoken": false, "session": session }),
        ),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    post(
        &via,
        &key,
        &call(
            3,
            "turn",
            json!({ "event": "reply", "text": reply, "session": session }),
        ),
    )
    .await;

    let (status, timings) = daemon
        .request(
            Method::GET,
            "/assistants/codex/timings",
            Some(&settings),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{timings}");
    let exchanges = timings["exchanges"].as_array().expect("exchanges");
    assert_eq!(exchanges.len(), 1, "{timings}");
    let turn = &exchanges[0];
    assert_eq!(turn["kind"], "turn");
    assert_eq!(turn["session"], "s1");
    assert_eq!(turn["spoken"], false);
    assert_eq!(turn["read_aloud"], false);
    assert!(
        turn["answer_ms"].as_u64().is_some_and(|ms| ms >= 50),
        "{turn}"
    );
    assert_eq!(timings["summary"]["turns"], 1);
    assert_eq!(timings["summary"]["answer"]["count"], 1);
    // The answer's time is its wait's too, with the turn's time and session.
    assert_eq!(
        timings["waits"]["answer"],
        json!([{ "at": turn["at"], "session": "s1", "ms": turn["answer_ms"] }]),
        "{timings}"
    );
    assert_eq!(timings["waits"]["reply_first_audio"], json!([]));
    assert!(!timings.to_string().contains("secret"), "{timings}");

    let file = daemon
        .home()
        .state
        .join("super-voice/assistant-timings/codex.jsonl");
    let kept = std::fs::read_to_string(&file).expect("the timings file");
    assert_eq!(kept.lines().count(), 1, "{kept}");
    assert!(!kept.contains("secret"), "{kept}");

    let (status, _) = daemon
        .request(
            Method::GET,
            "/assistants/nobody/timings",
            Some(&settings),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let listener = token(&daemon, &["transcribe"]).await;
    let (status, _) = daemon
        .request(
            Method::GET,
            "/assistants/codex/timings",
            Some(&listener),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
