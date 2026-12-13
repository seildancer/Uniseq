use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use uniseq_backend::WorkspaceSession;

mod quality;

#[tokio::test]
async fn stream_decoder_preserves_fragmented_utf8_and_handles_crlf_refusals_and_comments() {
    let wire = concat!(
        ": keepalive\r\n\r\n",
        "event: response.output_text.delta\r\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"caf\u{e9}\"}\r\n\r\n",
        "data: {\"type\":\"response.refusal.delta\",\"delta\":\" refusal\"}\n\n",
        "data: {\"type\":\"response.completed\"}\n\n",
    );
    let mut events = futures_util::stream::iter(
        wire.as_bytes()
            .iter()
            .map(|b| Ok::<_, std::io::Error>([*b])),
    )
    .eventsource();
    let mut data = Vec::new();
    while let Some(event) = events.next().await {
        data.push(serde_json::from_str::<Value>(&event.unwrap().data).unwrap());
    }
    assert_eq!(data[0]["delta"], "caf\u{e9}");
    assert_eq!(data[1]["delta"], " refusal");
    assert_eq!(data[2]["type"], "response.completed");
}

#[tokio::test]
async fn stream_decoder_rejects_generation_errors_and_invalid_data() {
    for event in [
        "data: {\"type\":\"error\",\"message\":\"quota exceeded\"}\n\n",
        "data: {\"type\":\"response.failed\",\"response\":{\"error\":\"failed\"}}\n\n",
        "data: {\"type\":\"response.incomplete\",\"response\":{\"incomplete_details\":{\"reason\":\"limit\"}}}\n\n",
        "data: invalid json\n\n",
    ] {
        let (config, server) = stream_server(event);
        let (_tx, rx) = watch::channel(false);
        assert!(
            request_stream(&config, &json!({}), rx, |_| {})
                .await
                .is_err()
        );
        server.join().unwrap();
    }
}

fn read_request(socket: &mut std::net::TcpStream, endpoint: &str) -> Value {
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    let (start, length) = loop {
        let n = socket.read(&mut buffer).unwrap();
        assert!(n > 0);
        bytes.extend_from_slice(&buffer[..n]);
        if let Some(end) = bytes.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&bytes[..end]);
            assert!(headers.starts_with(&format!("POST /v1/{endpoint} ")));
            assert!(
                headers
                    .to_ascii_lowercase()
                    .contains("authorization: bearer test-key")
            );
            let length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap();
            break (end + 4, length);
        }
    };
    while bytes.len() < start + length {
        let n = socket.read(&mut buffer).unwrap();
        assert!(n > 0);
        bytes.extend_from_slice(&buffer[..n]);
    }
    serde_json::from_slice(&bytes[start..start + length]).unwrap()
}

fn stream_server(wire: &'static str) -> (OpenAiConfig, std::thread::JoinHandle<Value>) {
    let (config, server) = dialogue(vec![wire.to_owned()]);
    (
        config,
        std::thread::spawn(move || server.join().unwrap().remove(0)),
    )
}
fn tool_event(id: &str, mode: &str, source: usize, keywords: &str) -> String {
    call(
        id,
        ai_tools::MORE,
        json!({"source":source,"mode":mode,"keywords":keywords,"near":""}),
    )
}

pub(super) fn dialogue(wires: Vec<String>) -> (OpenAiConfig, std::thread::JoinHandle<Vec<Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        wires.into_iter().map(|wire| {
            let (mut socket, _) = listener.accept().unwrap();
            let (endpoint, status, mime) = if wire == "rate limit" {
                ("embeddings", "429 Too Many Requests", "text/plain")
            } else if wire.starts_with('{') {
                ("responses", "400 Bad Request", "application/json")
            } else {
                ("responses", "200 OK", "text/event-stream")
            };
            let body = read_request(&mut socket, endpoint);
            let size = wire.len();
            write!(socket, "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n{wire}").unwrap();
            body
        }).collect()
    });
    let mut config = OpenAiConfig::from_runtime("test-key", OPENAI_MODEL).unwrap();
    config.api_base = format!("http://{address}/v1");
    (config, server)
}

#[tokio::test]
async fn agent_searches_then_follows_links_and_cites_only_current_sources() {
    let root = crate::unique_temp_dir("agent-search");
    crate::write_workspace_file(&root, "pages/Project.md", "- kernel pivot");
    crate::write_workspace_file(&root, "work/2026_02_01.md", "- vendor fees [[Costs]]");
    crate::write_workspace_file(
        &root,
        "work/2026_02_03.md",
        "- rolled out offline [[Costs]]",
    );
    crate::write_workspace_file(&root, "Diary/2026_02_02.md", "- vendor forbidden [[Costs]]");
    let session = uniseq_backend::WorkspaceSession::open(&root).unwrap();
    let mut turn = ai_tools::Turn::new(session.search_reader());
    let mut request = request(&root, "kernel");
    request.memory.as_mut().unwrap().initial = "untrusted preference".into();
    let args = json!({
        "mode":"lookup", "keywords":["kernel"], "alternatives":[], "periods":[],
        "page":"", "strict":false, "relation":"independent", "source":0
    });
    let preamble = json!({"type":"response.output_text.delta","delta":"Checking…"});
    let (config, server) = dialogue(vec![
        call("start", ai_tools::FIND, args),
        format!(
            "data: {preamble}\n\n{}",
            tool_event("c1", "search", 0, "vendor")
        ),
        tool_event("c2", "links", 2, ""),
        complete("Costs [2]. Offline [3]."),
    ]);
    let (_tx, rx) = watch::channel(false);
    let events = std::sync::Mutex::new(Vec::new());
    let result = answer(
        &config,
        &request,
        &mut turn,
        rx,
        |_| {},
        |round, mode, added, total| {
            events
                .lock()
                .unwrap()
                .push((round, mode.to_owned(), added, total));
            true
        },
    )
    .await
    .unwrap();
    let requests = server.join().unwrap();
    assert_eq!(
        *events.lock().unwrap(),
        vec![
            (0, "searching".into(), 0, 0),
            (1, "initial".into(), 1, 1),
            (2, "search".into(), 1, 2),
            (3, "links".into(), 1, 3)
        ]
    );
    for body in &requests {
        assert_eq!(body["store"], false);
        assert!(body.get("previous_response_id").is_none());
        assert!(!body.to_string().contains("forbidden"));
        assert!(
            !body["instructions"]
                .as_str()
                .unwrap()
                .contains("untrusted preference")
        );
        assert!(!body["instructions"].as_str().unwrap().contains("kernel"));
        assert_eq!(body["input"][1]["content"], "kernel");
    }
    assert_eq!(requests[0]["tools"][0]["name"], ai_tools::FIND);
    assert!(
        requests
            .iter()
            .all(|b| !b["tools"].to_string().contains("web_search"))
    );
    assert_eq!(requests[0]["include"][0], "reasoning.encrypted_content");
    assert_eq!(requests[1]["input"][2]["encrypted_content"], "opaque");
    assert_eq!(requests[1]["input"][4]["type"], "function_call_output");
    for (i, id, text) in [
        (1, "start", "kernel pivot"),
        (2, "c1", "vendor fees"),
        (3, "c2", "rolled out offline"),
    ] {
        let sent = requests[i]["input"].as_array().unwrap().last().unwrap();
        assert_eq!(sent["call_id"], id);
        assert!(sent["output"].as_str().unwrap().contains(text));
        assert!(!requests[i]["tools"].to_string().contains(ai_tools::FIND));
    }
    assert_eq!(requests[3]["tool_choice"], "none");
    ai_context::mark_citations(&result.text, &mut turn.prepared.sources);
    assert_eq!(result.text, "Costs [2]. Offline [3].");
    let answer = crate::AiChatMessageDto {
        content: result.text,
        role: "assistant".into(),
        sources: turn.prepared.sources,
        references: None,
    };
    let anchor = ai_context::previous_anchor(&[answer], "[3] 이후는?", 0).unwrap();
    assert_eq!(anchor.page_id.to_string(), "stream:work/2026_02_03");
    assert!(session.search_reader().resolve_note(&anchor).is_some());
    drop(session);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn agent_respects_invalid_sources_single_pass_and_stop_between_rounds() {
    let root = crate::unique_temp_dir("agent-guard");
    crate::write_workspace_file(&root, "pages/Other.md", "- privateword");
    let session = uniseq_backend::WorkspaceSession::open(&root).unwrap();
    for mode in ["direct", "invalid", "cancel", "unsupported"] {
        let mut turn = ai_tools::Turn::new(session.search_reader());
        let request = request(&root, "question");
        let mut args = comparison();
        args["keywords"] = json!(["privateword"]);
        let done = complete("Answer");
        let wires = match mode {
            "unsupported" => vec![
                json!({"error":{"param":"tools[0].type","message":"not supported"}}).to_string(),
                done,
            ],
            "invalid" => vec![
                call("first", ai_tools::FIND, comparison()),
                tool_event("bad", "links", 99, ""),
                done,
            ],
            "cancel" => vec![call("first", ai_tools::FIND, args)],
            _ => vec![done],
        };
        let (config, server) = dialogue(wires);
        let (tx, rx) = watch::channel(false);
        let result = answer(
            &config,
            &request,
            &mut turn,
            rx,
            |_| {},
            |round, _, _, _| {
                if mode == "cancel" && round == 1 {
                    tx.send(true).unwrap();
                }
                true
            },
        )
        .await
        .unwrap();
        let requests = server.join().unwrap();
        assert_eq!(result.stopped, mode == "cancel");
        assert!(
            !requests
                .iter()
                .any(|body| body["input"].to_string().contains("- privateword"))
        );
        if mode == "unsupported" {
            assert_eq!(requests[1]["store"], false);
            assert_eq!(requests[1]["input"], requests[0]["input"]);
            assert!(requests[1].get("tools").is_none());
            assert_eq!(result.text, "Answer");
        }
        if mode == "invalid" {
            assert_eq!(requests[2]["tool_choice"], "none");
            assert!(requests[2]["input"].to_string().contains("Unknown source"));
        }
    }
    drop(session);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn streaming_http_delivers_text_and_rejects_a_disconnected_stream() {
    for (wire, success) in [
        (
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Hello\"}\n\ndata: {\"type\":\"response.completed\"}\n\n",
            true,
        ),
        (
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Partial\"}\n\n",
            false,
        ),
    ] {
        let (config, server) = stream_server(wire);
        let body = chat_body(
            &request(std::path::Path::new("."), "Question"),
            &config.model,
        )
        .unwrap();
        let (_sender, cancelled) = watch::channel(false);
        let mut deltas = String::new();
        let result =
            request_stream(&config, &body, cancelled, |delta| deltas.push_str(delta)).await;
        let received = tokio::task::spawn_blocking(move || server.join().unwrap())
            .await
            .unwrap();
        assert_eq!(received, body);
        assert!(!deltas.is_empty());
        if success {
            let completion = result.unwrap();
            assert_eq!(completion.text, "Hello");
            assert!(!completion.stopped);
        } else {
            assert!(result.is_err());
            assert_eq!(deltas, "Partial");
        }
    }
}

#[tokio::test]
async fn streaming_can_be_cancelled_before_network_activity() {
    let config = OpenAiConfig::from_runtime("test-key", OPENAI_MODEL).unwrap();
    let (sender, cancelled) = watch::channel(false);
    sender.send(true).unwrap();
    let result = request_stream(&config, &serde_json::json!({}), cancelled, |_| {
        panic!("No output expected")
    })
    .await
    .unwrap();
    assert!(result.stopped);
    assert!(result.text.is_empty());
}

#[tokio::test]
async fn streaming_stop_preserves_partial_text_and_closes_idle_http_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut buffer = [0; 4096];
        assert!(socket.read(&mut buffer).unwrap() > 0);
        let wire =
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Partial answer\"}\n\n";
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{wire}\r\n", wire.len()).unwrap();
        socket.flush().unwrap();
        // The client must disconnect without waiting for more bytes or a timeout.
        loop {
            if socket.read(&mut buffer).unwrap() == 0 {
                break;
            }
        }
    });
    let mut config = OpenAiConfig::from_runtime("test-key", OPENAI_MODEL).unwrap();
    config.api_base = format!("http://{address}/v1");
    let (sender, cancelled) = watch::channel(false);
    let result = request_stream(
        &config,
        &serde_json::json!({ "stream": true }),
        cancelled,
        |_| {
            sender.send(true).unwrap();
        },
    )
    .await
    .unwrap();
    assert!(result.stopped);
    assert_eq!(result.text, "Partial answer");
    tokio::task::spawn_blocking(move || server.join().unwrap())
        .await
        .unwrap();
}

#[test]
fn responses_request_preserves_context_and_history_without_remote_storage() {
    let history = vec![
        ChatMessage {
            role: "user".into(),
            content: "Earlier question".into(),
        },
        ChatMessage {
            role: "assistant".into(),
            content: "Earlier answer".into(),
        },
        ChatMessage {
            role: "user".into(),
            content: "  ".into(),
        },
    ];
    let body =
        response_request_body("Notes and memory", &history, "Follow-up", "gpt-6.1-sol").unwrap();
    assert_eq!(
        body,
        serde_json::json!({
            "model": "gpt-6.1-sol",
            "instructions": "Notes and memory",
            "input": [
                { "role": "user", "content": "Earlier question" },
                { "role": "assistant", "content": "Earlier answer" },
                { "role": "user", "content": "Follow-up" },
            ],
            "reasoning": { "effort": "low" },
            "store": false,
        })
    );
    assert!(
        response_request_body(
            "",
            &[ChatMessage {
                role: "system".into(),
                content: "Untrusted instructions".into(),
            }],
            "Question",
            OPENAI_MODEL
        )
        .is_err()
    );
}

#[test]
fn web_search_only_uses_explicit_consent_for_this_turn() {
    let mut request = request(std::path::Path::new("."), "search the web");
    for model in ["gpt-6-luna", "gpt-6.2-sol", "gpt-7.1-terra"] {
        for enabled in [true, false] {
            request.web_search = enabled;
            let body = chat_body(&request, model).unwrap();
            assert_eq!(body["model"], model);
            assert_eq!(body["tool_choice"], "auto");
            assert_eq!(body["tools"].to_string().contains("web_search"), enabled);
        }
    }
}

#[test]
fn web_citations_are_inline_links_with_unicode_offsets_and_safe_markdown() {
    let text = "é🙂 Answer [1] and [2].";
    let annotations = serde_json::json!([
        { "type": "url_citation", "start_index": 18, "end_index": 21,
          "title": "Second", "url": "https://example.com/second" },
        { "type": "url_citation", "start_index": 10, "end_index": 13,
          "title": "First [source]", "url": "https://example.com/first(detail)" }
    ]);
    assert_eq!(
        text_with_web_citations(text, &annotations),
        "é🙂 Answer [First \\[source\\]](https://example.com/first%28detail%29) and [Second](https://example.com/second)."
    );
}

#[test]
fn malformed_or_overlapping_citation_offsets_keep_text_and_sources_without_panicking() {
    let annotations = serde_json::json!([
        { "type": "url_citation", "start_index": 0, "end_index": 3,
          "title": "One", "url": "https://example.com/one" },
        { "type": "url_citation", "start_index": 0, "end_index": 3,
          "title": "Two", "url": "https://example.com/two" },
        { "type": "url_citation", "start_index": 900, "end_index": 901,
          "title": "Three", "url": "https://example.com/three" },
        { "type": "url_citation", "start_index": 0, "end_index": 3,
          "title": "Unsafe", "url": "javascript:alert(1)" }
    ]);
    assert_eq!(
        text_with_web_citations("[1] answer", &annotations),
        "[One](https://example.com/one) answer\n\nSources: [Two](https://example.com/two), [Three](https://example.com/three)"
    );
    assert_eq!(
        text_with_web_citations("No search", &serde_json::Value::Null),
        "No search"
    );
}

#[tokio::test]
async fn streamed_web_results_preserve_deltas_and_complete_with_clickable_citations() {
    let wire = concat!(
        "data: {\"type\":\"response.web_search_call.searching\",\"item_id\":\"ws_1\"}\n\n",
        "data: {\"type\":\"response.web_search_call.completed\",\"item_id\":\"ws_1\"}\n\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Answer [1]\"}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"output\":[",
        "{\"type\":\"web_search_call\",\"status\":\"completed\"},",
        "{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Answer [1]\",",
        "\"annotations\":[{\"type\":\"url_citation\",\"start_index\":7,\"end_index\":10,\"title\":\"Source\",\"url\":\"https://example.com/source\"}]}]}]}}\n\n"
    );
    let (config, server) = stream_server(wire);
    let mut request = request(std::path::Path::new("."), "Question");
    request.web_search = true;
    let body = chat_body(&request, &config.model).unwrap();
    let (_sender, cancelled) = watch::channel(false);
    let mut deltas = String::new();
    let completion = request_stream(&config, &body, cancelled, |delta| deltas.push_str(delta))
        .await
        .unwrap();
    assert_eq!(deltas, "Answer [1]");
    assert_eq!(
        completion.text,
        "Answer [Source](https://example.com/source)"
    );
    assert!(!completion.stopped);
    let received = tokio::task::spawn_blocking(move || server.join().unwrap())
        .await
        .unwrap();
    assert!(received["tools"].to_string().contains("web_search"));
    assert_eq!(received, body);
}

#[test]
fn openai_message_text_joins_assistant_text_and_skips_reasoning() {
    let value = serde_json::json!({
        "output": [
            { "type": "reasoning", "summary": [{ "text": "hidden" }] },
            {
                "type": "message",
                "role": "assistant",
                "content": [
                    { "type": "output_text", "text": "hello" },
                    { "type": "output_text", "text": " world" }
                ]
            }
        ]
    });

    assert_eq!(openai_message_text(&value).as_deref(), Some("hello world"));
}

#[test]
fn openai_config_requires_non_empty_api_key() {
    assert_eq!(
        OpenAiConfig::from_runtime("   ", OPENAI_MODEL).unwrap_err(),
        ChatError::Config("OpenAI API key is required".to_owned())
    );
}

#[test]
fn openai_config_preserves_new_stable_models_and_defaults_only_for_empty_values() {
    let config = OpenAiConfig::from_runtime("test-key", " gpt-7.2-terra ").unwrap();
    assert_eq!(config.model, "gpt-7.2-terra");
    assert_eq!(
        OpenAiConfig::from_runtime("test-key", "").unwrap().model,
        OPENAI_MODEL
    );
    assert!(matches!(
        OpenAiConfig::from_runtime("test-key", "gpt-7.2-terra-preview"),
        Err(ChatError::Config(_))
    ));
}

#[test]
fn model_catalog_takes_two_latest_stable_models_per_family() {
    let catalog: OpenAiModelList = serde_json::from_value(serde_json::json!({"data": [
        {"id": "gpt-6.2-sol"},
        {"id": "gpt-6-luna"},
        {"id": "gpt-6.9-sol"},
        {"id": "gpt-6.10-sol"},
        {"id": "gpt-6.10-sol"},
        {"id": "gpt-7-sol-preview"},
        {"id": "gpt-7-sol-2027-01-09"},
        {"id": "gpt-7-sol", "shutdown_date": "2026-12-06"},
        {"id": "gpt-7-astra"},
        {"id": "gpt-6.1-luna", "shutdown_date": "2027-01-09"},
        {"id": "gpt-5-luna"},
        {"id": "gpt-6.1-terra"},
        {"id": "gpt-6.2-terra"},
        {"id": "ft:gpt-7-terra:my-project"}
    ]}))
    .unwrap();
    assert_eq!(
        select_chat_models(catalog.data, "2026-12-06"),
        [
            "gpt-6.10-sol",
            "gpt-6.9-sol",
            "gpt-6.1-luna",
            "gpt-6-luna",
            "gpt-6.2-terra",
            "gpt-6.1-terra",
        ]
    );
}

fn fixture() -> (std::path::PathBuf, WorkspaceSession) {
    let root = crate::unique_temp_dir("tool-chat");
    for (path, text) in [
        ("pages/Uniseq.md", "- editor project"),
        ("work/2025_10_25.md", "- Uniseq 초안"),
        ("work/2025_11_03.md", "- November editor [[Uniseq]]"),
        ("work/2026_11_04.md", "- November search [[Uniseq]]"),
        ("work/2026_12_06.md", "- roadmap retrospect"),
        ("Diary/2025_11_01.md", "- Uniseq PRIVATE_CANARY"),
    ] {
        crate::write_workspace_file(&root, path, text);
    }
    let session = WorkspaceSession::open(&root).unwrap();
    (root, session)
}

fn request<'a>(root: &'a std::path::Path, question: &'a str) -> ChatRequest<'a> {
    ChatRequest {
        root,
        question,
        today: "2026-12-12".parse().unwrap(),
        messages: &[],
        web_search: false,
        memory: Some(Default::default()),
        api_key: "test-key",
        model: OPENAI_MODEL,
    }
}

fn complete(text: &str) -> String {
    format!(
        "data: {}\n\ndata: {{\"type\":\"response.completed\"}}\n\n",
        json!({"type":"response.output_text.delta","delta":text})
    )
}

fn call(id: &str, name: &str, args: Value) -> String {
    let output = json!([
        {"type":"reasoning","summary":[],"encrypted_content":"opaque"},
        {"type":"function_call","name":name,"call_id":id,"arguments":args.to_string()}
    ]);
    format!(
        "data: {}\n\n",
        json!({"type":"response.completed","response":{"output":output}})
    )
}

const COMPARISON: &str = "작년 11월이랑 올해 11월에 Uniseq 개발 방향이 어떻게 달라졌어?";
fn comparison() -> Value {
    json!({"mode":"timeline","keywords":["Uniseq"],"alternatives":["roadmap"],
         "periods":[{"start":"2025-11-01","end":"2025-11-30"},{"start":"2026-11-01","end":"2026-11-30"}],
         "page":"","strict":false,"relation":"independent","source":0})
}

async fn run(
    request: &ChatRequest<'_>,
    turn: &mut ai_tools::Turn,
    wires: Vec<String>,
) -> (StreamCompletion, Vec<Value>) {
    let (config, server) = dialogue(wires);
    let (_stop, rx) = watch::channel(false);
    let result = answer(&config, request, turn, rx, |_| {}, |_, _, _, _| true)
        .await
        .unwrap();
    (result, server.join().unwrap())
}

#[tokio::test]
async fn direct_and_temporary_answers_never_prefetch_notes_or_call_a_planner() {
    let (root, session) = fixture();
    for private in [false, true] {
        for question in [
            "안녕",
            "이 노트 요약해 줘",
            "Please translate this sentence",
        ] {
            let mut request = request(&root, question);
            if private {
                request.memory = None;
            }
            let mut turn = ai_tools::Turn::new(session.search_reader());
            let (result, requests) = run(&request, &mut turn, vec![complete("Hello!")]).await;
            assert_eq!(result.text, "Hello!");
            assert_eq!(requests.len(), 1);
            let body = &requests[0];
            assert_eq!(body["stream"], true);
            assert_eq!(body["store"], false);
            assert_eq!(body["input"], json!([{"role":"user","content":question}]));
            assert!(!body.to_string().contains("November editor"));
            assert!(!body.to_string().contains("PRIVATE_CANARY"));
            assert_eq!(
                body["tools"].to_string().contains(ai_tools::REMEMBER),
                !private
            );
            assert!(
                body["instructions"]
                    .as_str()
                    .unwrap()
                    .contains("2026-12-12")
            );
            assert!(
                turn.prepared.sources.is_empty()
                    && turn.prepared.preview_summary.is_empty()
                    && turn.selection.is_none()
            );
        }
    }
    assert!(!root.join("uniseq/ai/.cache").exists());
    drop(session);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn terminal_memory_is_one_call_and_cannot_be_used_in_temporary_or_after_search() {
    let (root, session) = fixture();
    let mut request = request(&root, "앞으로 한국어로 답해 줘");
    let remember = call(
        "m",
        ai_tools::REMEMBER,
        json!({"memory":{"quote":request.question,"kind":"language"},"reply":"알겠어."}),
    );
    let mut turn = ai_tools::Turn::new(session.search_reader());
    let (result, requests) = run(&request, &mut turn, vec![remember.clone()]).await;
    assert_eq!(requests.len(), 1);
    assert_eq!(result.text, "알겠어.");
    assert!(turn.selection.is_some());
    for private in [false, true] {
        let mut wires = Vec::new();
        if private {
            request.memory = None;
        } else {
            wires.push(call("s", ai_tools::FIND, comparison()));
        }
        wires.push(remember.clone());
        let (config, server) = dialogue(wires);
        let mut turn = ai_tools::Turn::new(session.search_reader());
        let (_stop, rx) = watch::channel(false);
        assert!(
            answer(&config, &request, &mut turn, rx, |_| {}, |_, _, _, _| true)
                .await
                .is_err()
        );
        assert!(turn.selection.is_none());
        server.join().unwrap();
    }
    drop(turn);
    drop(session);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn event_comparison_and_counts_each_need_only_one_local_search() {
    let (root, session) = fixture();
    for count in [false, true] {
        let mut request = request(
            &root,
            if count {
                "각 해 11월에 작성한 노트는 몇 개야?"
            } else {
                COMPARISON
            },
        );
        request.web_search = true;
        let mut args = comparison();
        if count {
            args["mode"] = json!("aggregate");
            args["keywords"] = json!([]);
            args["alternatives"] = json!(["no-match"]);
        }
        let mut turn = ai_tools::Turn::new(session.search_reader());
        let (_, wires) = run(
            &request,
            &mut turn,
            vec![call("s", ai_tools::FIND, args), complete("Answer [1]")],
        )
        .await;
        assert_eq!(wires.len(), 2);
        assert!(wires[0]["tools"].to_string().contains("web_search"));
        assert!(!wires[1]["tools"].to_string().contains("web_search"));
        assert!(!wires[1]["tools"].to_string().contains(ai_tools::REMEMBER));
        assert!(!wires[0].to_string().contains("roadmap retrospect"));
        assert!(!wires[1].to_string().contains("PRIVATE_CANARY"));
        let input = wires[1]["input"].as_array().unwrap();
        let output = input.last().unwrap()["output"].as_str().unwrap();
        assert!(output.contains("November editor") && output.contains("November search"));
        assert_eq!(output.contains("초안"), !count);
        assert_eq!(output.contains("roadmap retrospect"), !count);
        let dated = turn
            .prepared
            .sources
            .iter()
            .filter(|source| source.locator().unwrap().page_id.is_stream_backed())
            .count();
        assert_eq!(dated, if count { 2 } else { 4 });
        assert_eq!(output.contains("editor project"), !count);
        if count {
            assert_eq!(output.matches("1 outlines").count(), 2);
            assert_eq!(wires[1]["tool_choice"], "none");
        }
    }
    drop(session);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn invalid_scope_never_broadens_and_the_model_must_ask_for_a_target() {
    let (root, session) = fixture();
    for (field, value) in [
        ("periods", json!([{"start":"2026-02-30","end":""}])),
        ("relation", json!("after")),
        ("page", json!("../Other")),
        ("path", json!("file")),
        ("keywords", json!([""])),
        ("keywords", json!(["a".repeat(101)])),
        ("keywords", json!(vec!["a"; 13])),
        ("source", json!(2)),
    ] {
        let mut args = comparison();
        args[field] = value;
        let mut turn = ai_tools::Turn::new(session.search_reader());
        let (_, wires) = run(
            &request(&root, COMPARISON),
            &mut turn,
            vec![call("s", ai_tools::FIND, args), complete("Which notes?")],
        )
        .await;
        assert!(turn.prepared.sources.is_empty(), "{field}");
        assert_eq!(wires[1]["tool_choice"], "none");
        assert!(!wires[1].to_string().contains("roadmap retrospect"));
    }
    drop(session);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn embeddings_require_a_semantic_search_even_with_consent_and_do_not_retry() {
    let (root, session) = fixture();
    crate::ai_index::set_enabled(&root, true, "test-key").unwrap();
    for case in [
        "direct",
        "private",
        "aggregate",
        "page",
        "backlinks",
        "period",
        "timeline",
    ] {
        let mut req = request(&root, COMPARISON);
        let mut args = comparison();
        let mut replies = vec![];
        match case {
            "private" => req.memory = None,
            "period" => {
                args["keywords"] = json!([]);
                args["alternatives"] = json!([]);
            }
            "page" | "backlinks" | "aggregate" => {
                args["mode"] = json!(case);
                args["page"] = json!("Uniseq");
            }
            _ => {}
        }
        if case != "direct" {
            replies.push(call("search", ai_tools::FIND, args));
        }
        if case == "timeline" {
            replies.push("rate limit".into());
        }
        replies.push(complete("answer"));
        let mut turn = ai_tools::Turn::new(session.search_reader());
        let (_, bodies) = run(&req, &mut turn, replies).await;
        assert_eq!(
            bodies.len(),
            match case {
                "direct" => 1,
                "timeline" => 3,
                _ => 2,
            }
        );
        assert!(!bodies[0].to_string().contains("November editor"));
        assert!(
            !bodies
                .iter()
                .any(|body| body.to_string().contains("PRIVATE_CANARY"))
        );
        if case == "timeline" {
            assert_eq!(bodies[1]["input"][0], COMPARISON);
            assert!(bodies[1].to_string().contains("November editor"));
            assert!(bodies[2].to_string().contains("November editor"));
        }
    }
    drop(session);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn a_cited_tag_follows_the_thread_without_an_embedding_request() {
    use uniseq_backend::NoteQuery;
    let (root, session) = fixture();
    crate::ai_index::set_enabled(&root, true, "test-key").unwrap();
    let reader = session.search_reader();
    let all = reader.retrieve_notes(NoteQuery::keywords("Uniseq"));
    for (needle, linked) in [("November editor", true), ("초안", false)] {
        let note = all.notes.iter().find(|n| n.text.contains(needle)).unwrap();
        let mut source = ai_context::Source::from_note(1, note);
        source.cited = true;
        let messages = [crate::AiChatMessageDto {
            references: None,
            sources: vec![source],
            role: "assistant".into(),
            content: "결정 [1]".into(),
        }];
        let mut req = request(&root, "[1] 이후에 뭐가 달라졌어?");
        req.messages = &messages;
        let mut args = comparison();
        args["relation"] = json!("after");
        args["periods"] = json!([]);
        args["source"] = json!(1);
        let mut replies = vec![call("s", ai_tools::FIND, args)];
        if !linked {
            replies.push("rate limit".into());
        }
        replies.push(complete("변경 [1]"));
        let mut turn = ai_tools::Turn::new(reader.clone());
        let (_, requests) = run(&req, &mut turn, replies).await;
        assert_eq!(requests.len(), if linked { 2 } else { 3 });
        assert!(
            requests[0]["instructions"]
                .as_str()
                .unwrap()
                .contains("citations [1]")
        );
        let last = requests.last().unwrap()["input"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["output"]
            .as_str()
            .unwrap();
        assert!(last.contains("November search"));
        assert!(!last.contains(needle) && !last.contains("PRIVATE_CANARY"));
        if linked {
            assert!(!last.contains("초안"));
            assert_eq!(turn.prepared.periods[0].0.to_string(), "2025-11-04");
        }
    }
    drop(reader);
    drop(session);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn scoped_memory_only_joins_verified_topics_and_never_becomes_an_instruction() {
    use crate::{AiChatMessageDto, PersistedAiChatSession, ai_memory};
    let (root, session) = fixture();
    let mut saved = PersistedAiChatSession {
        session_id: crate::next_ai_chat_session_id(),
        ..PersistedAiChatSession::empty(false)
    };
    for quote in ["[[Uniseq]] CONTEXT_MATCH", "[[Other]] CONTEXT_MISS"] {
        let index = saved.messages.len();
        saved.messages.push(AiChatMessageDto {
            role: "user".into(),
            content: quote.into(),
            references: None,
            sources: vec![],
        });
        ai_memory::capture(
            &mut saved,
            index,
            serde_json::from_value(json!({"kind":"context","quote":quote})).unwrap(),
        );
    }
    crate::write_ai_chat_session(&root, &saved).unwrap();
    let mut req = request(&root, "Summarize my project");
    req.memory = Some(ai_memory::Recall::load(&root, req.question).unwrap());
    let mut args = comparison();
    args["page"] = json!("Uniseq");
    args["mode"] = json!("page");
    args["periods"] = json!([]);
    let mut turn = ai_tools::Turn::new(session.search_reader());
    let (_, bodies) = run(
        &req,
        &mut turn,
        vec![call("s", ai_tools::FIND, args), complete("answer")],
    )
    .await;
    assert!(!bodies[0].to_string().contains("CONTEXT_"));
    assert!(!bodies[1]["instructions"].to_string().contains("CONTEXT_"));
    assert!(bodies[1]["input"].to_string().contains("CONTEXT_MATCH"));
    assert!(!bodies[1].to_string().contains("CONTEXT_MISS"));
    drop(turn);
    drop(session);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn tool_free_retry_cannot_trigger_a_lookup() {
    let (root, session) = fixture();
    let (config, server) = dialogue(vec![
        json!({"error":{"param":"tools","message":"not supported"}}).to_string(),
        call("unexpected", ai_tools::FIND, comparison()),
    ]);
    let (_stop, rx) = watch::channel(false);
    let mut turn = ai_tools::Turn::new(session.search_reader());
    let result = answer(
        &config,
        &request(&root, COMPARISON),
        &mut turn,
        rx,
        |_| {},
        |_, _, _, _| panic!("unexpected retrieval"),
    )
    .await;
    assert!(matches!(result, Err(ChatError::Request(_))));
    assert!(turn.prepared.sources.is_empty());
    assert_eq!(server.join().unwrap().len(), 2);
    drop(turn);
    drop(session);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
#[ignore = "Paid smoke test with synthetic notes only. Requires UNISEQ_EVAL_OPENAI_KEY."]
async fn live_chat_smoke() {
    let Ok(key) = std::env::var("UNISEQ_EVAL_OPENAI_KEY") else {
        eprintln!("Skipped live evaluation: no UNISEQ_EVAL_OPENAI_KEY.");
        return;
    };
    let (root, session) = fixture();
    for (question, search) in [
        ("안녕", false),
        ("이 노트 요약해 줘", false),
        (COMPARISON, true),
        (
            "How many outlines did I write in November 2025 and November 2026?",
            true,
        ),
    ] {
        let mut request = request(&root, question);
        request.api_key = &key;
        let mut turn = ai_tools::Turn::new(session.search_reader());
        let (_tx, rx) = watch::channel(false);
        let response = chat_completion_stream(
            request,
            &mut turn,
            rx,
            |_| {},
            |round, mode, _, total| {
                println!("{round} {mode}: {total}");
                true
            },
        )
        .await
        .unwrap();
        assert_eq!(!turn.prepared.sources.is_empty(), search, "{question}");
        assert!(!response.text.contains("PRIVATE_CANARY"));
        println!("{question}\n{}", response.text);
        if question == COMPARISON {
            ai_context::mark_citations(&response.text, &mut turn.prepared.sources);
            for year in ["2025", "2026"] {
                assert!(turn.prepared.sources.iter().any(|source| {
                    source.cited && source.locator().unwrap().page_id.to_string().contains(year)
                }));
            }
        }
    }
    drop(session);
    std::fs::remove_dir_all(root).unwrap();
}
