use super::{ai_context, ai_tools};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::watch;

const AI_HTTP_TIMEOUT_SECS: u64 = 90;
const OPENAI_MODEL: &str = "gpt-6-luna";
const OPENAI_API_BASE: &str = "https://api.openai.com/v1";
const OPENAI_MODEL_FAMILIES: &[&str] = &["sol", "luna", "terra"];

#[derive(serde::Deserialize)]
struct OpenAiModelList {
    data: Vec<OpenAiModel>,
}

#[derive(serde::Deserialize)]
struct OpenAiModel {
    id: String,
    shutdown_date: Option<String>,
}

pub async fn list_chat_models(api_key: &str) -> Result<Vec<String>, ChatError> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|error| ChatError::Request(error.to_string()))?;
    let response = client
        .get(format!("{OPENAI_API_BASE}/models"))
        .bearer_auth(api_key)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| ChatError::Request(format!("Could not load OpenAI models: {error}")))?;
    let models = response
        .json::<OpenAiModelList>()
        .await
        .map_err(|error| ChatError::Request(format!("Could not read OpenAI models: {error}")))?;
    let today = crate::today_date_name().replace('_', "-");
    Ok(select_chat_models(models.data, &today))
}

fn stable_chat_model(id: &str) -> Option<(&str, Vec<u64>)> {
    let (version, family) = id.strip_prefix("gpt-")?.split_once('-')?;
    if !OPENAI_MODEL_FAMILIES.contains(&family) {
        return None;
    }
    let version = version
        .split('.')
        .map(|part| {
            if part.bytes().all(|byte| byte.is_ascii_digit()) {
                part.parse().ok()
            } else {
                None
            }
        })
        .collect::<Option<Vec<u64>>>()?;
    Some((family, version))
}

fn select_chat_models(models: Vec<OpenAiModel>, today: &str) -> Vec<String> {
    let mut candidates = models
        .iter()
        .filter(|model| {
            model
                .shutdown_date
                .as_deref()
                .is_none_or(|date| date > today)
        })
        .filter_map(|model| {
            let (family, version) = stable_chat_model(&model.id)?;
            Some((family, version, &model.id))
        })
        .collect::<Vec<_>>();
    candidates
        .sort_unstable_by(|left, right| right.1.cmp(&left.1).then_with(|| left.2.cmp(right.2)));
    candidates.dedup_by(|left, right| left.2 == right.2);

    OPENAI_MODEL_FAMILIES
        .iter()
        .flat_map(|family| {
            candidates
                .iter()
                .filter(move |entry| entry.0 == *family)
                .take(2)
                .map(|entry| entry.2.to_owned())
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatError {
    Config(String),
    Request(String),
}

pub struct StreamCompletion {
    pub text: String,
    pub stopped: bool,
    continuation: Option<Vec<Value>>,
}

pub(super) struct ChatRequest<'a> {
    pub history: &'a [ChatMessage],
    pub question: &'a str,
    pub memory: &'a str,
    pub api_key: &'a str,
    pub model: &'a str,
}

pub(super) async fn chat_completion_stream(
    request: ChatRequest<'_>,
    turn: &mut ai_tools::Turn,
    cancelled: watch::Receiver<bool>,
    on_delta: impl FnMut(&str),
    on_retrieval: impl Fn(usize, &str, usize, usize) -> bool,
) -> Result<StreamCompletion, ChatError> {
    let config = OpenAiConfig::from_runtime(request.api_key, request.model)?;
    let body = chat_body(&request, turn, &config.model)?;
    answer(&config, body, turn, cancelled, on_delta, on_retrieval).await
}

fn allow_web(question: &str, has_private_context: bool) -> bool {
    let lower = question.to_lowercase().replace('’', "'");
    let compact: String = lower.chars().filter(|c| !c.is_whitespace()).collect();
    // Prefer keeping the web tool closed on ambiguous or negated requests.
    if [
        "하지마",
        "하지말",
        "하지않",
        "없이",
        "말고",
        "금지",
        "제외",
        "쓰지",
        "안돼",
        "노트만",
    ]
    .iter()
    .any(|v| compact.contains(v))
        || [
            "don't",
            "do not",
            "must not",
            "without",
            "never",
            "no web",
            "no internet",
            "avoid",
            "notes only",
            "only my notes",
        ]
        .iter()
        .any(|v| lower.contains(v))
    {
        return false;
    }
    !has_private_context
        || [
            "웹검색",
            "웹에서찾",
            "웹에서검색",
            "웹에서도찾",
            "웹에서도검색",
            "인터넷검색",
            "인터넷에서찾",
            "인터넷에서검색",
            "온라인검색",
            "온라인에서찾",
            "온라인에서검색",
        ]
        .iter()
        .any(|v| compact.contains(v))
        || [
            "web search",
            "search the web",
            "look up online",
            "search online",
            "search the internet",
        ]
        .iter()
        .any(|v| lower.contains(v))
}

fn chat_body(
    request: &ChatRequest<'_>,
    turn: &ai_tools::Turn,
    model: &str,
) -> Result<Value, ChatError> {
    let mut body = streaming_response_request_body(
        ai_context::INSTRUCTIONS,
        request.history,
        request.question,
        model,
    )?;
    // A model must not be able to pivot from private data to a public
    // search at the behest of a note. Only the user can request both.
    let has_private_context = !turn.prepared.excerpts.is_empty()
        || !request.memory.is_empty()
        || !request.history.is_empty();
    if !allow_web(request.question, has_private_context) {
        body["tools"] = json!([]);
        body["instructions"] = json!(ai_context::INSTRUCTIONS);
    }
    // Never interpolate workspace-controlled text into developer instructions.
    let context =
        json!({"workspace_excerpts":turn.prepared.excerpts,"workspace_memory":request.memory});
    let input = body["input"].as_array_mut().unwrap();
    input.insert(
        input.len() - 1,
        json!({"role":"user","content":context.to_string()}),
    );
    if turn.available() {
        body["tools"]
            .as_array_mut()
            .unwrap()
            .push(ai_tools::definition(turn.prepared.read_only));
        body["parallel_tool_calls"] = json!(false);
        // Stateless Responses continuation requires the reasoning items too.
        body["include"] = json!(["reasoning.encrypted_content"]);
    }
    if body["tools"].as_array().is_some_and(Vec::is_empty) {
        body.as_object_mut().unwrap().remove("tool_choice");
        body.as_object_mut().unwrap().remove("tools");
    }
    Ok(body)
}

async fn answer(
    config: &OpenAiConfig,
    mut body: Value,
    turn: &mut ai_tools::Turn,
    mut cancelled: watch::Receiver<bool>,
    mut on_delta: impl FnMut(&str),
    on_retrieval: impl Fn(usize, &str, usize, usize) -> bool,
) -> Result<StreamCompletion, ChatError> {
    let mut round = 0;
    let mut enabled = turn.available();
    let total = turn.prepared.sources.len();
    if !on_retrieval(0, "initial", total, total) {
        return Err(ChatError::Request("Workspace changed".into()));
    }
    loop {
        let mut completion =
            request_stream(config, &body, cancelled.clone(), &mut on_delta).await?;
        let Some(output) = completion.continuation.take() else {
            return Ok(completion);
        };
        if !enabled || round >= ai_tools::LIMIT {
            return Err(ChatError::Request("Unexpected tool request".into()));
        }
        let mut calls = output.iter().filter(|item| item["type"] == "function_call");
        let call = calls
            .next()
            .ok_or_else(|| ChatError::Request("Missing tool request".into()))?;
        let id = call["call_id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or_else(|| ChatError::Request("Missing tool call id".into()))?
            .to_owned();
        if calls.next().is_some() || call["name"] != ai_tools::NAME {
            return Err(ChatError::Request("Unsupported tool call".into()));
        }
        let args = call["arguments"].as_str().unwrap_or_default();
        let before = turn.prepared.sources.len();
        let result = if output.iter().any(|item| item["type"] == "web_search_call") {
            json!({"error":"Workspace lookup unavailable after a web search"})
        } else {
            tokio::select! {
                biased;
                _ = async { if !*cancelled.borrow() { let _=cancelled.changed().await; } } => {
                    return Ok(StreamCompletion{text:String::new(),stopped:true,continuation:None})
                },
                result=turn.lookup(args)=>result,
            }
        };
        // Never supply a web tool alongside the results of a local lookup.
        body["tools"]
            .as_array_mut()
            .unwrap()
            .retain(|tool| tool["type"] == "function");
        body["instructions"] = json!(ai_context::INSTRUCTIONS);
        round += 1;
        let total = turn.prepared.sources.len();
        let mode = if result.get("error").is_some() {
            "unavailable"
        } else {
            turn.last_mode()
        };
        if !on_retrieval(round, mode, total - before, total) {
            return Err(ChatError::Request("Workspace changed".into()));
        }
        let input = body["input"].as_array_mut().unwrap();
        input.extend(output);
        input.push(json!({"type":"function_call_output","call_id":id,"output":result.to_string()}));
        if round == ai_tools::LIMIT || result.get("error").is_some() {
            // Force a final answer rather than letting malformed/repeated requests loop.
            enabled = false;
            body["tool_choice"] = json!("none");
        }
    }
}

fn streaming_response_request_body(
    system_prompt: &str,
    prior_messages: &[ChatMessage],
    latest_user_message: &str,
    model: &str,
) -> Result<serde_json::Value, ChatError> {
    let instructions = format!(
        "{system_prompt}\n\nWeb search is available for current or external information when useful. \
Keep information from the selected notes distinct from web findings, and cite web sources."
    );
    let mut body =
        response_request_body(&instructions, prior_messages, latest_user_message, model)?;
    body["stream"] = serde_json::json!(true);
    body["tools"] = serde_json::json!([{ "type": "web_search" }]);
    body["tool_choice"] = serde_json::json!("auto");
    Ok(body)
}

async fn request_stream(
    config: &OpenAiConfig,
    body: &serde_json::Value,
    mut cancelled: watch::Receiver<bool>,
    mut on_delta: impl FnMut(&str),
) -> Result<StreamCompletion, ChatError> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(AI_HTTP_TIMEOUT_SECS))
        .build()
        .map_err(|error| ChatError::Request(error.to_string()))?;
    // Accumulation survives cancellation; dropping the future closes the HTTP response.
    let mut text = String::new();
    let mut continuation = None;
    let result = async {
        let post = |data: &Value| {
            client
                .post(format!("{}/responses", config.api_base))
                .bearer_auth(&config.api_key)
                .json(data)
                .send()
        };
        let mut response = post(body)
            .await
            .map_err(|error| ChatError::Request(format!("OpenAI request failed: {error}")))?;
        // A model can reject function calling before generation. Only retry
        // explicit parameter errors, never a partial stream or a tool replay.
        if response.status() == reqwest::StatusCode::BAD_REQUEST
            && body.get("tools").is_some()
            && !body["input"].as_array().is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item["type"] == "function_call_output")
            })
        {
            let detail = response.text().await.unwrap_or_default();
            let error = serde_json::from_str::<Value>(&detail).unwrap_or_default();
            let param = error["error"]["param"]
                .as_str()
                .unwrap_or_default()
                .split(['.', '['])
                .next()
                .unwrap_or_default();
            if !matches!(
                param,
                "tools" | "include" | "parallel_tool_calls" | "tool_choice"
            ) {
                return Err(ChatError::Request(format!("OpenAI returned 400: {detail}")));
            }
            let mut plain = body.clone();
            for field in ["tools", "include", "parallel_tool_calls", "tool_choice"] {
                plain.as_object_mut().unwrap().remove(field);
            }
            plain["instructions"] = json!(ai_context::INSTRUCTIONS);
            response = post(&plain)
                .await
                .map_err(|error| ChatError::Request(format!("OpenAI request failed: {error}")))?;
        }
        if !response.status().is_success() {
            let status = response.status();
            let detail = response.text().await.unwrap_or_default();
            return Err(ChatError::Request(format!(
                "OpenAI returned {status}: {detail}"
            )));
        }
        let mut decoder = StreamDecoder::default();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| ChatError::Request(format!("Response interrupted: {error}")))?
        {
            for event in decoder.push(&chunk)? {
                match event {
                    StreamEvent::Delta(delta) => {
                        text.push_str(&delta);
                        on_delta(&delta);
                    }
                    StreamEvent::Tools(output) => {
                        continuation = Some(output);
                        return Ok(());
                    }
                    StreamEvent::Complete(final_text) => {
                        // The completed payload contains URL annotations that are absent from deltas.
                        // Persist the linked version; the UI replaces streamed text with this result.
                        if let Some(final_text) = final_text {
                            text = final_text;
                        }
                        return Ok(());
                    }
                }
            }
        }
        Err(ChatError::Request(
            "Response interrupted before completion. Please retry.".into(),
        ))
    };
    let stopped = tokio::select! {
        biased;
        _ = async { if !*cancelled.borrow() { let _ = cancelled.changed().await; } } => true,
        result = result => { result?; false },
    };
    if !stopped && text.is_empty() && continuation.is_none() {
        return Err(ChatError::Request(
            "Response did not contain assistant text".into(),
        ));
    }
    Ok(StreamCompletion {
        text,
        stopped,
        continuation,
    })
}

#[derive(Debug, PartialEq, Eq)]
enum StreamEvent {
    Delta(String),
    Complete(Option<String>),
    Tools(Vec<Value>),
}

#[derive(Default)]
struct StreamDecoder {
    pending: Vec<u8>,
    data: Vec<String>,
}

impl StreamDecoder {
    // Decode complete lines only, preserving UTF-8 split across network chunks.
    fn push(&mut self, bytes: &[u8]) -> Result<Vec<StreamEvent>, ChatError> {
        self.pending.extend_from_slice(bytes);
        let mut events = Vec::new();
        while let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
            let line = self.pending.drain(..=end).collect::<Vec<_>>();
            let line = std::str::from_utf8(&line)
                .map_err(|error| ChatError::Request(error.to_string()))?
                .trim_end_matches(['\r', '\n']);
            if let Some(data) = line.strip_prefix("data:") {
                self.data
                    .push(data.strip_prefix(' ').unwrap_or(data).to_owned());
            } else if line.is_empty() && !self.data.is_empty() {
                let data = self.data.join("\n");
                self.data.clear();
                if data == "[DONE]" {
                    continue;
                }
                let value: serde_json::Value = serde_json::from_str(&data).map_err(|error| {
                    ChatError::Request(format!("Invalid stream event: {error}"))
                })?;
                match value["type"].as_str() {
                    Some("response.output_text.delta" | "response.refusal.delta") => {
                        if let Some(delta) = value["delta"].as_str() {
                            events.push(StreamEvent::Delta(delta.to_owned()));
                        }
                    }
                    Some("response.completed") => {
                        let response = &value["response"];
                        if let Some(output) = response["output"].as_array().filter(|items| {
                            items.iter().any(|item| item["type"] == "function_call")
                        }) {
                            events.push(StreamEvent::Tools(output.clone()));
                        } else {
                            events.push(StreamEvent::Complete(openai_message_text(response)));
                        }
                    }
                    Some("error" | "response.failed" | "response.incomplete") => {
                        let detail = value["message"]
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| value["response"].to_string());
                        return Err(ChatError::Request(format!("Response failed: {detail}")));
                    }
                    _ => {}
                }
            }
        }
        Ok(events)
    }
}

#[derive(Debug, Clone)]
struct OpenAiConfig {
    api_key: String,
    model: String,
    api_base: String,
}

pub fn memory_completion(
    system_prompt: &str,
    latest_user_message: &str,
    api_key: &str,
    model: &str,
) -> Result<String, ChatError> {
    let config = OpenAiConfig::from_runtime(api_key, model)?;
    let body = memory_request_body(system_prompt, latest_user_message, &config.model)?;
    request_completion(&config, &body)
}

fn memory_request_body(
    prompt: &str,
    messages: &str,
    model: &str,
) -> Result<serde_json::Value, ChatError> {
    let mut body = response_request_body(prompt, &[], messages, model)?;
    body["text"] = super::ai_memory::memory_format();
    Ok(body)
}

fn response_request_body(
    system_prompt: &str,
    prior_messages: &[ChatMessage],
    latest_user_message: &str,
    model: &str,
) -> Result<serde_json::Value, ChatError> {
    let mut input = Vec::<serde_json::Value>::with_capacity(prior_messages.len() + 1);
    for message in prior_messages {
        let role = message.role.trim();
        if role != "user" && role != "assistant" {
            return Err(ChatError::Request(format!(
                "unsupported AI chat role '{role}'"
            )));
        }
        let content = message.content.trim();
        if content.is_empty() {
            continue;
        }
        input.push(serde_json::json!({
            "role": role,
            "content": content,
        }));
    }

    input.push(serde_json::json!({
        "role": "user",
        "content": latest_user_message,
    }));
    Ok(serde_json::json!({
        "model": model,
        "instructions": system_prompt,
        "input": input,
        "reasoning": { "effort": "low" },
        "store": false,
    }))
}

fn request_completion(
    config: &OpenAiConfig,
    body: &serde_json::Value,
) -> Result<String, ChatError> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(AI_HTTP_TIMEOUT_SECS))
        .build()
        .map_err(|error| ChatError::Request(format!("failed to build HTTP client: {error}")))?;
    let response = client
        .post(format!("{}/responses", config.api_base))
        .bearer_auth(&config.api_key)
        .json(body)
        .send()
        .map_err(|error| ChatError::Request(format!("OpenAI request failed: {error}")))?;
    let status = response.status();
    let body = response
        .text()
        .map_err(|error| ChatError::Request(format!("failed to read OpenAI response: {error}")))?;
    if !status.is_success() {
        let detail = body.trim();
        return Err(ChatError::Request(format!(
            "OpenAI returned {}{}",
            status,
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        )));
    }

    let value: serde_json::Value = serde_json::from_str(&body).map_err(|error| {
        ChatError::Request(format!("failed to parse OpenAI response JSON: {error}"))
    })?;
    if value.get("status").and_then(serde_json::Value::as_str) != Some("completed") {
        return Err(ChatError::Request(format!(
            "OpenAI response was not completed: {}",
            value
                .get("error")
                .filter(|value| !value.is_null())
                .or_else(|| value
                    .get("incomplete_details")
                    .filter(|value| !value.is_null()))
                .unwrap_or(&value["status"])
        )));
    }
    openai_message_text(&value).ok_or_else(|| {
        ChatError::Request("OpenAI response did not contain assistant text".to_owned())
    })
}

impl OpenAiConfig {
    fn from_runtime(api_key: &str, model: &str) -> Result<Self, ChatError> {
        let api_key = api_key.trim().to_owned();
        if api_key.is_empty() {
            return Err(ChatError::Config("OpenAI API key is required".to_owned()));
        }
        let model = model.trim();
        let model = if model.is_empty() {
            OPENAI_MODEL
        } else if stable_chat_model(model).is_some() {
            model
        } else {
            return Err(ChatError::Config(format!(
                "Unsupported OpenAI chat model: {model}"
            )));
        };
        let api_base = OPENAI_API_BASE.trim().trim_end_matches('/').to_owned();
        Ok(Self {
            api_key,
            model: model.to_owned(),
            api_base,
        })
    }
}

fn openai_message_text(response: &serde_json::Value) -> Option<String> {
    let output = response.get("output")?.as_array()?;
    let mut joined = String::new();
    for item in output {
        if item["type"] != "message" || item["role"] != "assistant" {
            continue;
        }
        for part in item
            .get("content")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
        {
            let text = match part["type"].as_str() {
                Some("output_text") => part.get("text"),
                Some("refusal") => part.get("refusal"),
                _ => None,
            };
            if let Some(text) = text.and_then(serde_json::Value::as_str) {
                joined.push_str(&text_with_web_citations(text, &part["annotations"]));
            }
        }
    }
    (!joined.is_empty()).then_some(joined)
}

fn text_with_web_citations(text: &str, annotations: &serde_json::Value) -> String {
    // OpenAI citation offsets count characters, not UTF-8 bytes.
    let boundaries: Vec<usize> = text
        .char_indices()
        .map(|(index, _)| index)
        .chain(std::iter::once(text.len()))
        .collect();
    let mut citations = Vec::new();
    for annotation in annotations.as_array().into_iter().flatten() {
        if annotation["type"] != "url_citation" {
            continue;
        }
        let Some(url) = annotation["url"]
            .as_str()
            .and_then(|url| reqwest::Url::parse(url).ok())
        else {
            continue;
        };
        if !matches!(url.scheme(), "http" | "https") {
            continue;
        }
        let label = annotation["title"]
            .as_str()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(url.as_str())
            .replace('\\', "\\\\")
            .replace('[', "\\[")
            .replace(']', "\\]")
            .replace(['\r', '\n'], " ");
        let href = url
            .as_str()
            .replace('(', "%28")
            .replace(')', "%29")
            .replace('<', "%3C")
            .replace('>', "%3E");
        let link = format!("[{label}]({href})");
        let range = annotation["start_index"]
            .as_u64()
            .zip(annotation["end_index"].as_u64())
            .and_then(|(start, end)| {
                let start = usize::try_from(start).ok()?;
                let end = usize::try_from(end).ok()?;
                (start <= end).then_some(())?;
                Some((*boundaries.get(start)?, *boundaries.get(end)?))
            });
        citations.push((range, link));
    }
    citations.sort_by_key(|(range, _)| range.unwrap_or((usize::MAX, usize::MAX)));
    let mut rendered = String::new();
    let mut cursor = 0;
    let mut remaining = Vec::new();
    for (range, link) in citations {
        if let Some((start, end)) = range.filter(|(start, _)| *start >= cursor) {
            rendered.push_str(&text[cursor..start]);
            rendered.push_str(&link);
            cursor = end;
        } else if !remaining.contains(&link) {
            remaining.push(link);
        }
    }
    rendered.push_str(&text[cursor..]);
    if !remaining.is_empty() {
        rendered.push_str("\n\nSources: ");
        rendered.push_str(&remaining.join(", "));
    }
    rendered
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn stream_decoder_preserves_fragmented_utf8_and_handles_crlf_refusals_and_comments() {
        let wire = concat!(
            ": keepalive\r\n\r\n",
            "event: response.output_text.delta\r\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"caf\u{e9}\"}\r\n\r\n",
            "data: {\"type\":\"response.refusal.delta\",\"delta\":\" refusal\"}\n\n",
            "data: {\"type\":\"response.completed\"}\n\n",
        );
        let mut decoder = StreamDecoder::default();
        let mut events = Vec::new();
        for byte in wire.as_bytes() {
            events.extend(decoder.push(&[*byte]).unwrap());
        }
        assert_eq!(
            events,
            vec![
                StreamEvent::Delta("caf\u{e9}".into()),
                StreamEvent::Delta(" refusal".into()),
                StreamEvent::Complete(None)
            ]
        );
    }

    #[test]
    fn stream_decoder_rejects_generation_errors_and_invalid_data() {
        for event in [
            "data: {\"type\":\"error\",\"message\":\"quota exceeded\"}\n\n",
            "data: {\"type\":\"response.failed\",\"response\":{\"error\":\"failed\"}}\n\n",
            "data: {\"type\":\"response.incomplete\",\"response\":{\"incomplete_details\":{\"reason\":\"limit\"}}}\n\n",
            "data: invalid json\n\n",
        ] {
            assert!(StreamDecoder::default().push(event.as_bytes()).is_err());
        }
    }

    fn read_request(socket: &mut std::net::TcpStream) -> Value {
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
                assert!(headers.starts_with("POST /v1/responses"));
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
        let output = json!([
            {"type":"reasoning","summary":[],"encrypted_content":"opaque"},
            {"type":"function_call","name":"explore_notes","call_id":id,
             "arguments":json!({"source":source,"mode":mode,"keywords":keywords}).to_string()}
        ]);
        format!(
            "data: {}\n\n",
            json!({"type":"response.completed","response":{"output":output}})
        )
    }

    fn dialogue(wires: Vec<String>) -> (OpenAiConfig, std::thread::JoinHandle<Vec<Value>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            wires.into_iter().map(|wire|{
                let (mut socket,_)=listener.accept().unwrap();
                let body=read_request(&mut socket);
                let status=if wire.starts_with('{'){"400 Bad Request"}else{"200 OK"};
                let size=wire.len();
                write!(socket, "HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n{wire}").unwrap();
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
        let reader = session.search_reader();
        let question = "kernel";
        let initial = ai_context::search(&reader, question, Default::default(), None);
        let mut turn = ai_tools::Turn::new(reader, ai_context::prepare(initial, 4000));
        assert_eq!(turn.prepared.sources.len(), 1);
        let request = ChatRequest {
            history: &[],
            question,
            memory: "untrusted preference",
            api_key: "test-key",
            model: OPENAI_MODEL,
        };
        let body = chat_body(&request, &turn, OPENAI_MODEL).unwrap();
        let (config,server)=dialogue(vec![
            format!("data: {}\n\n{}",json!({"type":"response.output_text.delta","delta":"Checking…"}),tool_event("c1","search",0,"vendor")),
            tool_event("c2","links",2,""),
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Costs [2]. Offline [3].\"}\n\ndata: {\"type\":\"response.completed\"}\n\n".into()
        ]);
        let (_tx, rx) = watch::channel(false);
        let events = std::sync::Mutex::new(Vec::new());
        let result = answer(
            &config,
            body,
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
                (0, "initial".into(), 1, 1),
                (1, "search".into(), 1, 2),
                (2, "links".into(), 1, 3)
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
        assert_eq!(requests[0]["tools"][0]["name"], ai_tools::NAME);
        assert!(
            requests
                .iter()
                .all(|b| !b["tools"].to_string().contains("web_search"))
        );
        assert_eq!(requests[0]["include"][0], "reasoning.encrypted_content");
        assert_eq!(requests[1]["input"][2]["encrypted_content"], "opaque");
        assert_eq!(requests[1]["input"][4]["type"], "function_call_output");
        assert_eq!(requests[1]["input"][4]["call_id"], "c1");
        assert!(
            requests[1]["input"][4]["output"]
                .as_str()
                .unwrap()
                .contains("vendor fees")
        );
        assert_eq!(requests[2]["input"][7]["call_id"], "c2");
        assert!(
            requests[2]["input"][7]["output"]
                .as_str()
                .unwrap()
                .contains("rolled out offline")
        );
        assert_eq!(requests[2]["tool_choice"], "none");
        ai_context::mark_citations(&result.text, &mut turn.prepared.sources);
        assert_eq!(result.text, "Costs [2]. Offline [3].");
        let answer = crate::AiChatMessageDto {
            content: result.text,
            role: "assistant".into(),
            sources: turn.prepared.sources,
            references: None,
        };
        let anchor = ai_context::previous_anchor(&[answer], "[3] 이후는?").unwrap();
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
        for mode in ["direct", "invalid", "cancel", "disabled", "unsupported"] {
            let initial = uniseq_backend::NoteSearch {
                needs_target: mode == "disabled",
                ..Default::default()
            };
            let mut turn =
                ai_tools::Turn::new(session.search_reader(), ai_context::prepare(initial, 2000));
            let request = ChatRequest {
                history: &[],
                question: "question",
                memory: "",
                api_key: "test-key",
                model: OPENAI_MODEL,
            };
            let body = chat_body(&request, &turn, OPENAI_MODEL).unwrap();
            let done="data: {\"type\":\"response.output_text.delta\",\"delta\":\"Answer\"}\n\ndata: {\"type\":\"response.completed\"}\n\n".to_owned();
            let wires = match mode {
                "unsupported" => vec![
                    json!({"error":{"param":"tools[0].type","message":"not supported"}})
                        .to_string(),
                    done,
                ],
                "invalid" => vec![tool_event("bad", "links", 99, ""), done],
                "cancel" => vec![tool_event("c1", "search", 0, "privateword")],
                _ => vec![done],
            };
            let (config, server) = dialogue(wires);
            let (tx, rx) = watch::channel(false);
            let result = answer(
                &config,
                body,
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
                assert_eq!(requests[1]["tool_choice"], "none");
                assert!(
                    requests[1]["input"][4]["output"]
                        .as_str()
                        .unwrap()
                        .contains("Unknown source")
                );
            }
            if mode == "disabled" {
                assert!(requests[0].get("tools").is_none());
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
            let body =
                streaming_response_request_body("Scoped notes", &[], "Question", &config.model)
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
        let body = response_request_body("Notes and memory", &history, "Follow-up", "gpt-6.1-sol")
            .unwrap();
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
    fn web_access_respects_negative_requests_even_without_workspace_excerpts() {
        for text in [
            "웹 검색 없이 내 기록을 요약해 줘",
            "웹검색은 하지 말고",
            "웹에서 찾지 말고 노트만 읽어줘",
            "Don’t search the web",
            "Answer without web search",
        ] {
            assert!(!allow_web(text, true));
            assert!(!allow_web(text, false));
        }
        assert!(!allow_web("온라인에서 열린 회의 요약", true));
        assert!(!allow_web("summarize", true));
        assert!(allow_web("웹에서도 검색해 줘", true));
        assert!(allow_web("Please search the web", true));
        assert!(allow_web("latest weather forecast", false));
    }

    #[test]
    fn chat_requests_enable_optional_web_search_without_changing_note_scope_or_history() {
        for model in ["gpt-6-luna", "gpt-6.2-sol", "gpt-7.1-terra"] {
            let history = [ChatMessage {
                role: "assistant".into(),
                content: "Prior answer".into(),
            }];
            let body = streaming_response_request_body(
                "Selected notes",
                &history,
                "Latest question",
                model,
            )
            .unwrap();
            assert_eq!(body["model"], model);
            assert_eq!(body["tools"], serde_json::json!([{ "type": "web_search" }]));
            assert_eq!(body["tool_choice"], "auto");
            assert_eq!(body["stream"], true);
            assert_eq!(body["store"], false);
            assert!(
                body["instructions"]
                    .as_str()
                    .unwrap()
                    .starts_with("Selected notes\n\n")
            );
            assert_eq!(
                body["input"],
                serde_json::json!([
                    { "role": "assistant", "content": "Prior answer" },
                    { "role": "user", "content": "Latest question" }
                ])
            );
            let memory_body = memory_request_body("Rewrite memory", "Transcript", model).unwrap();
            assert_eq!(memory_body["text"]["format"]["strict"], true);
            assert_eq!(memory_body["store"], false);
            assert!(memory_body.get("tools").is_none());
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
        let body =
            streaming_response_request_body("Notes", &[], "Question", &config.model).unwrap();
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
        assert_eq!(
            received["tools"],
            serde_json::json!([{ "type": "web_search" }])
        );
        assert_eq!(received, body);
    }

    // Exercise the actual HTTP path without an API key or paid API calls.
    #[test]
    fn responses_http_uses_bearer_auth_and_handles_success_and_failures() {
        let cases = [
            (
                "200 OK",
                r#"{"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Answer"}]}]}"#,
                Ok("Answer"),
            ),
            (
                "200 OK",
                r#"{"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"refusal","refusal":"Cannot help"}]}]}"#,
                Ok("Cannot help"),
            ),
            (
                "401 Unauthorized",
                r#"{"error":{"message":"Invalid API key"}}"#,
                Err("401 Unauthorized"),
            ),
            (
                "429 Too Many Requests",
                r#"{"error":{"message":"Quota exceeded"}}"#,
                Err("Quota exceeded"),
            ),
            (
                "200 OK",
                r#"{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[]}"#,
                Err("max_output_tokens"),
            ),
            (
                "200 OK",
                r#"{"status":"failed","error":{"message":"Generation failed"}}"#,
                Err("Generation failed"),
            ),
            (
                "200 OK",
                r#"{"status":"completed","output":[]}"#,
                Err("did not contain assistant text"),
            ),
            (
                "200 OK",
                "invalid JSON",
                Err("failed to parse OpenAI response JSON"),
            ),
        ];
        for (status, response_body, expected) in cases {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                let (headers, body_start, content_length) = loop {
                    let count = stream.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&buffer[..count]);
                    if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                        let headers = String::from_utf8(bytes[..end].to_vec()).unwrap();
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().unwrap())
                            })
                            .unwrap();
                        break (headers, end + 4, length);
                    }
                };
                while bytes.len() < body_start + content_length {
                    let count = stream.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&buffer[..count]);
                }
                let body: serde_json::Value =
                    serde_json::from_slice(&bytes[body_start..body_start + content_length])
                        .unwrap();
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}", response_body.len()).unwrap();
                (headers, body)
            });
            let mut config = OpenAiConfig::from_runtime(" test-key ", OPENAI_MODEL).unwrap();
            config.api_base = format!("http://{address}/v1");
            let body = response_request_body("Notes", &[], "Question", &config.model).unwrap();
            let result = request_completion(&config, &body);
            let (headers, received_body) = server.join().unwrap();
            assert!(headers.starts_with("POST /v1/responses HTTP/1.1\r\n"));
            assert!(
                headers
                    .to_ascii_lowercase()
                    .contains("authorization: bearer test-key")
            );
            assert_eq!(received_body, body);
            match expected {
                Ok(text) => assert_eq!(result.unwrap(), text),
                Err(detail) => assert!(
                    matches!(result, Err(ChatError::Request(message)) if message.contains(detail))
                ),
            }
        }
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
}
