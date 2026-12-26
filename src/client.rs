use std::time::{Duration, Instant};

use reqwest::{Client, RequestBuilder, StatusCode};
use serde_json::{Value, json};

use crate::Result;
use crate::theme::{self, Voice};

/// How a failed request is retried: how many times, how long the endpoint is
/// given to answer, and how long to wait between attempts.
#[derive(Debug, Clone, Copy)]
pub struct Retry {
    /// Attempts after the first one (0: a single attempt, no retry).
    pub attempts: usize,
    /// How long one attempt may take before it is given up on.
    pub timeout: Duration,
    /// Wait before the first retry; each next wait is double the previous.
    pub backoff: Duration,
}

#[derive(Debug, Clone, Default)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub args: String,
}

#[derive(Debug, Default)]
pub struct Reply {
    pub content: String,
    pub reasoning: String,
    pub calls: Vec<Call>,
    pub interrupted: bool,
    pub truncated: bool,
    /// Prompt tokens the endpoint counted, when the stream carried usage: the
    /// provider's own size of the context, the only one the protocol offers.
    pub prompt_tokens: Option<u64>,
    /// Completion tokens the endpoint counted, when the stream carried usage.
    pub completion_tokens: Option<u64>,
    /// How long the request took, from send to `[DONE]`.
    pub elapsed: Duration,
    done: bool,
}

/// Seconds one metadata probe gets: the server answers or the run goes on
/// with the command line.
const METADATA_TIMEOUT: Duration = Duration::from_secs(5);

/// What the server says about itself: the models it serves and the context
/// window it holds. Anything it does not say stays `None`.
#[derive(Debug, Default)]
pub struct Metadata {
    pub models: Vec<String>,
    pub window: Option<usize>,
}

impl Endpoint {
    /// Take a name the server reported: the requests name it from here on.
    pub fn set_model(&mut self, model: &str) {
        self.model = model.into();
    }

    /// The prefix the server's other routes hang off: the version prefix the
    /// completions route sits in (`.../v1/chat/completions` -> `.../v1/`), since
    /// `models` and `props` are siblings of `chat`, not of `completions`. A URL
    /// without a version prefix falls back to its last `/`.
    fn base(&self) -> String {
        match self.url.rfind("/v1/") {
            Some(at) => self.url[..at + 4].to_string(),
            None => match self.url.rfind('/') {
                Some(cut) => self.url[..=cut].to_string(),
                None => self.url.clone(),
            },
        }
    }

    /// Ask the server what it is: the models it serves, the context window it
    /// holds. Three routes, none of them required -- a server that answers
    /// none leaves both empty, and the run goes on with the command line.
    /// Each probe gets five seconds of its own and never fails the run.
    pub async fn metadata(&self) -> Metadata {
        let base = self.base();
        let get = |url: String| async move {
            let mut rb = self.http.get(&url).timeout(METADATA_TIMEOUT);
            if let Some(key) = &self.api_key {
                rb = rb.bearer_auth(key);
            }
            if let Some((user, pass)) = &self.basic {
                rb = rb.basic_auth(user, Some(pass));
            }
            let response = rb.send().await.ok()?;
            response.json::<Value>().await.ok()
        };
        let mut meta = Metadata::default();
        if let Some(value) = get(format!("{base}models")).await {
            let list = value.pointer("/data").and_then(Value::as_array);
            meta.models = list
                .map(|list| {
                    list.iter()
                        .filter_map(|entry| entry.get("id")?.as_str())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            // The entry the requests name from here on carries the window the
            // server holds for it, chosen as `run` chooses the model itself.
            let chosen = list.and_then(|list| {
                let named = |wanted: &str| {
                    list.iter()
                        .find(|entry| entry.get("id").and_then(Value::as_str) == Some(wanted))
                };
                match (named(&self.model), list.len()) {
                    (Some(entry), _) => Some(entry),
                    (None, 1) => list.first(),
                    _ => None,
                }
            });
            if let Some(entry) = chosen {
                meta.window = window_of(entry);
            }
        }
        // llama.cpp answers /props with the window it runs, nested under the
        // generation defaults every request starts with.
        if let Some(value) = get(format!("{base}props")).await {
            meta.window = window_of(&value)
                .or_else(|| value.get("default_generation_settings").and_then(window_of))
                .or(meta.window);
        }
        // Ollama answers /api/show with `<arch>.context_length` per model.
        if meta.window.is_none() {
            let mut rb = self
                .http
                .post(format!("{base}api/show"))
                .json(&json!({ "name": self.model }))
                .timeout(METADATA_TIMEOUT);
            if let Some(key) = &self.api_key {
                rb = rb.bearer_auth(key);
            }
            if let Some((user, pass)) = &self.basic {
                rb = rb.basic_auth(user, Some(pass));
            }
            if let Ok(response) = rb.send().await
                && let Ok(value) = response.json::<Value>().await
            {
                meta.window = value
                    .get("model_info")
                    .and_then(Value::as_object)
                    .and_then(|fields| fields.values().find_map(|info| {
                        let key = info.get("key")?.as_str()?;
                        key.ends_with(".context_length")
                            .then(|| info.get("value")?.as_u64())?
                            .map(|n| n as usize)
                    }));
            }
        }
        meta
    }
}

/// The context window a JSON object states, under whichever name the servers
/// use for it.
fn window_of(value: &Value) -> Option<usize> {
    ["n_ctx", "context_length", "max_context_length", "max_model_len"]
        .iter()
        .filter_map(|key| value.get(*key))
        .find_map(Value::as_u64)
        .map(|n| n as usize)
}

fn reasoning_of(delta: &Value) -> Option<&str> {
    ["reasoning", "reasoning_content", "thinking"]
        .into_iter()
        .filter_map(|key| delta.get(key).and_then(Value::as_str))
        .find(|text| !text.is_empty())
}

pub struct Endpoint {
    http: Client,
    url: String,
    model: String,
    max_tokens: usize,
    api_key: Option<String>,
    basic: Option<(String, String)>,
    retry: Retry,
}

impl Endpoint {
    pub fn new(
        url: &str,
        model: &str,
        max_tokens: usize,
        api_key: Option<String>,
        basic: Option<(String, String)>,
        retry: Retry,
    ) -> Self {
        Self {
            http: Client::builder()
                .connect_timeout(retry.timeout)
                .read_timeout(retry.timeout)
                .build()
                .unwrap_or_default(),
            url: url.into(),
            model: model.into(),
            max_tokens,
            api_key,
            basic,
            retry,
        }
    }

    fn request(&self, body: &Value) -> RequestBuilder {
        let mut rb = self
            .http
            .post(&self.url)
            .json(body)
            .timeout(self.retry.timeout);
        if let Some(key) = &self.api_key {
            rb = rb.bearer_auth(key);
        }
        if let Some((user, pass)) = &self.basic {
            rb = rb.basic_auth(user, Some(pass));
        }
        rb
    }

    fn body(&self, messages: &[Value], tools: &Value) -> Value {
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "tools": tools,
            "stream": true,
            "stream_options": { "include_usage": true },
        });
        if self.max_tokens > 0 {
            body.as_object_mut()
                .map(|fields| fields.insert("max_tokens".into(), json!(self.max_tokens)));
        }
        body
    }

    /// The completion, retried while the endpoint is unavailable.
    ///
    /// A request that cannot be sent, that the endpoint refuses with a status
    /// worth retrying (408, 425, 429, 5xx) or whose stream is cut before
    /// `[DONE]` is retried up to `retry.attempts` times, waiting
    /// `retry.backoff`, then double, between attempts -- so an endpoint that
    /// is down for a long time is polled until it comes back. A refusal that
    /// is the request's own fault (401, 403, 404, 400, …) ends the turn at
    /// once: retrying it only wastes the wait.
    pub async fn completion(&self, messages: &[Value], tools: &Value) -> Result<Reply> {
        let body = self.body(messages, tools);
        let mut attempt = 0;
        let mut wait = self.retry.backoff;
        loop {
            match self.attempt(&body).await {
                Ok(reply) => return Ok(reply),
                Err(err) if attempt < self.retry.attempts && err.worth_retrying => {
                    attempt += 1;
                    theme::close();
                    theme::note(&format!(
                        "[{}: retrying in {} (attempt {}/{})]",
                        err,
                        human_wait(wait),
                        attempt,
                        self.retry.attempts,
                    ));
                    tokio::time::sleep(wait).await;
                    wait = wait.saturating_mul(2);
                }
                Err(err) => return Err(err.into()),
            }
        }
    }

    /// One attempt: send, read the whole stream, and say whether a failure is
    /// the endpoint's fault (worth retrying) or the request's own.
    async fn attempt(&self, body: &Value) -> std::result::Result<Reply, Failure> {
        let start = Instant::now();
        let mut resp = match self.request(body).send().await {
            Ok(resp) => resp,
            // Connection refused, DNS failure, timeout, TLS: the endpoint is
            // not answering, not the request being wrong.
            Err(err) => return Err(Failure::new(err.to_string(), true)),
        };
        let status = resp.status();
        if !status.is_success() {
            let text = clipped(&resp.text().await.unwrap_or_default());
            return Err(Failure::new(format!("{status}: {text}"), retryable(status)));
        }
        let mut reply = Reply::default();
        let mut buf = String::new();
        while !reply.done {
            let future = std::pin::pin!(resp.chunk());
            tokio::select! {
                chunk = future => match chunk {
                    Ok(Some(bytes)) => {
                        buf.push_str(&String::from_utf8_lossy(&bytes));
                        drain(&mut buf, &mut reply)
                            .map_err(|err| Failure::new(err.to_string(), true))?;
                    }
                    // The stream was cut before `[DONE]`: the endpoint died
                    // mid-answer. Whatever was printed is kept out of the
                    // history -- the attempt is retried from scratch.
                    Ok(None) => return Err(Failure::new("stream ended before [DONE]".into(), true)),
                    Err(err) => return Err(Failure::new(err.to_string(), true)),
                },
                _ = tokio::signal::ctrl_c() => {
                    reply.interrupted = true;
                    break;
                }
            }
        }
        if reply.content.trim().is_empty() && reply.reasoning.trim().is_empty() {
            theme::write(Voice::Model, "[empty output]");
        } else {
            theme::close();
        }
        reply.elapsed = start.elapsed();
        Ok(reply)
    }
}

/// A failed request: what went wrong, and whether the endpoint would answer
/// differently if asked again.
#[derive(Debug)]
pub struct Failure {
    message: String,
    worth_retrying: bool,
}

impl Failure {
    fn new(message: String, worth_retrying: bool) -> Self {
        Self {
            message,
            worth_retrying,
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

/// Statuses an endpoint returns while it is unavailable or overloaded: the
/// request was fine, the endpoint was not ready.
fn retryable(status: StatusCode) -> bool {
    status == StatusCode::REQUEST_TIMEOUT
        || status == StatusCode::TOO_EARLY
        || status == StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error()
}

/// A wait in human-readable units, for the retry note.
fn human_wait(wait: Duration) -> String {
    let secs = wait.as_secs();
    if secs == 0 {
        format!("{}ms", wait.as_millis())
    } else if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m{}s", secs / 60, secs % 60)
    }
}

fn drain(buf: &mut String, reply: &mut Reply) -> Result<()> {
    while let Some(pos) = buf.find('\n') {
        let line = buf[..pos].trim_end_matches('\r').to_string();
        buf.drain(..=pos);
        let Some(data) = line.strip_prefix("data:").map(str::trim) else {
            continue;
        };
        if data == "[DONE]" {
            reply.done = true;
            break;
        }
        let Ok(value) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        if value
            .pointer("/choices/0/finish_reason")
            .and_then(Value::as_str)
            == Some("length")
        {
            reply.truncated = true;
        }
        if let Some(tokens) = value.pointer("/usage/prompt_tokens").and_then(Value::as_u64) {
            reply.prompt_tokens = Some(tokens);
        }
        if let Some(tokens) = value
            .pointer("/usage/completion_tokens")
            .and_then(Value::as_u64)
        {
            reply.completion_tokens = Some(tokens);
        }
        let delta = value.pointer("/choices/0/delta");
        if let Some(text) = delta.and_then(|d| d.get("content")).and_then(Value::as_str) {
            theme::write(Voice::Model, text);
            reply.content.push_str(text);
        }
        if let Some(text) = delta.and_then(reasoning_of) {
            theme::write(Voice::Think, text);
            reply.reasoning.push_str(text);
        }
        if let Some(list) = delta
            .and_then(|d| d.get("tool_calls"))
            .and_then(Value::as_array)
        {
            list.iter().for_each(|tc| {
                // Providers differ wildly here. `index` is often absent, and
                // assuming 0 collapses every parallel call into one slot;
                // `id` and `name` are sometimes resent whole in every delta,
                // so appending them yields "shellshellshell". The slot is
                // found by `index` when the delta carries one, else by `id`:
                // a delta whose id matches a known call appends to it, a
                // delta with an unseen id opens a new call, and a delta
                // without either (argument fragments) appends to the last
                // call opened.
                let index = tc.get("index").and_then(Value::as_u64);
                let id = tc.get("id").and_then(Value::as_str);
                let name = tc.pointer("/function/name").and_then(Value::as_str);
                let args = tc.pointer("/function/arguments").and_then(Value::as_str);
                // An id always wins: when ids are present the stream is
                // keyed by id, and an index delta would otherwise open a
                // second slot for the same call. Without an id, the index
                // (when present) picks the slot; without either, the delta
                // appends to the last call opened.
                let slot = if let Some(id) = id {
                    match reply.calls.iter().position(|call| call.id == id) {
                        Some(position) => position,
                        None => {
                            reply.calls.push(Call::default());
                            reply.calls.len() - 1
                        }
                    }
                } else if let Some(index) = index {
                    while reply.calls.len() <= index as usize {
                        reply.calls.push(Call::default());
                    }
                    index as usize
                } else if reply.calls.is_empty() {
                    reply.calls.push(Call::default());
                    0
                } else {
                    reply.calls.len() - 1
                };
                let slot = reply.calls.get_mut(slot).expect("slot resolved above");
                if let Some(id) = id {
                    slot.id = id.to_string();
                }
                if let Some(name) = name {
                    slot.name = name.to_string();
                }
                if let Some(args) = args {
                    slot.args.push_str(args);
                }
            });
        }
    }
    Ok(())
}

/// Clip the error body to 2000 bytes; the ellipsis is part of the budget,
/// so the result never exceeds 2000 bytes.
fn clipped(text: &str) -> String {
    if text.len() > 2_000 {
        let cut = text.floor_char_boundary(2_000 - 1);
        format!("{}…", &text[..cut])
    } else {
        text.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Serve `body` as one SSE response and read back what the client built.
    fn reply(body: String) -> Reply {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}/v1", listener.local_addr().expect("addr"));
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 65_536];
            let _ = socket.read(&mut buf);
            let head =
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
            let _ = socket.write_all(head.as_bytes());
            let _ = socket.write_all(body.as_bytes());
            let _ = socket.write_all(b"data: [DONE]\n\n");
        });
        let endpoint = Endpoint::new(
            &url,
            "test",
            4096,
            None,
            None,
            Retry {
                attempts: 0,
                timeout: Duration::from_secs(5),
                backoff: Duration::from_millis(0),
            },
        );
        let messages = vec![json!({ "role": "user", "content": "go" })];
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(endpoint.completion(&messages, &json!([])))
            .expect("completion")
    }

    fn line(delta: &str) -> String {
        format!("data: {{\"choices\":[{{\"delta\":{delta}}}]}}\n\n")
    }

    #[test]
    fn a_provider_that_resends_the_whole_name_is_not_appended() {
        let body = format!(
            "{}{}{}",
            line(
                r#"{"tool_calls":[{"index":0,"id":"a","function":{"name":"shell","arguments":""}}]}"#
            ),
            line(r#"{"tool_calls":[{"index":0,"function":{"name":"shell","arguments":"{\"c"}}]}"#),
            line(
                r#"{"tool_calls":[{"index":0,"function":{"name":"shell","arguments":"ommand\":\"echo hi\"}"}}]}"#
            ),
        );
        let reply = reply(body);
        assert_eq!(reply.calls.len(), 1);
        assert_eq!(reply.calls[0].name, "shell");
        assert_eq!(reply.calls[0].args, r#"{"command":"echo hi"}"#);
    }

    #[test]
    fn parallel_calls_without_an_index_stay_separate() {
        let body = format!(
            "{}{}{}",
            line(r#"{"tool_calls":[{"id":"a","function":{"name":"shell","arguments":""}}]}"#),
            line(
                r#"{"tool_calls":[{"id":"a","function":{"arguments":"{\"command\":\"echo one\"}"}}]}"#
            ),
            line(
                r#"{"tool_calls":[{"id":"b","function":{"name":"shell","arguments":"{\"command\":\"echo two\"}"}}]}"#
            ),
        );
        let reply = reply(body);
        let calls = reply
            .calls
            .iter()
            .map(|call| call.args.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            calls,
            vec![r#"{"command":"echo one"}"#, r#"{"command":"echo two"}"#]
        );
        for call in &reply.calls {
            serde_json::from_str::<Value>(&call.args).expect("valid json");
        }
    }
}
