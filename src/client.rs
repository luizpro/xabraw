use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};

use crate::Result;
use crate::theme::{self, Voice};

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
    done: bool,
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
}

impl Endpoint {
    pub fn new(
        url: &str,
        model: &str,
        max_tokens: usize,
        api_key: Option<String>,
        basic: Option<(String, String)>,
    ) -> Self {
        Self {
            http: Client::new(),
            url: url.into(),
            model: model.into(),
            max_tokens,
            api_key,
            basic,
        }
    }

    fn request(&self, body: &Value) -> RequestBuilder {
        let mut rb = self.http.post(&self.url).json(body);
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
        });
        if self.max_tokens > 0 {
            body.as_object_mut()
                .map(|fields| fields.insert("max_tokens".into(), json!(self.max_tokens)));
        }
        body
    }

    pub async fn completion(&self, messages: &[Value], tools: &Value) -> Result<Reply> {
        self.stream(messages, tools).await
    }

    async fn stream(&self, messages: &[Value], tools: &Value) -> Result<Reply> {
        let mut resp = self.request(&self.body(messages, tools)).send().await?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format!(
                "{status}: {}",
                clipped(&resp.text().await.unwrap_or_default())
            )
            .into());
        }
        let mut reply = Reply::default();
        let mut buf = String::new();
        while !reply.done {
            let future = std::pin::pin!(resp.chunk());
            tokio::select! {
                chunk = future => match chunk? {
                    Some(bytes) => {
                        buf.push_str(&String::from_utf8_lossy(&bytes));
                        drain(&mut buf, &mut reply)?;
                    }
                    None => break,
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
        Ok(reply)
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
                // so appending them yields "shellshellshell". Position is the
                // only signal every provider agrees on: a delta carrying an
                // `id` opens a new call, and only arguments are appended.
                let id = tc.get("id").and_then(Value::as_str);
                let name = tc.pointer("/function/name").and_then(Value::as_str);
                let args = tc.pointer("/function/arguments").and_then(Value::as_str);
                let same = id.is_none() || id == reply.calls.last().map(|call| call.id.as_str());
                if !same || reply.calls.is_empty() {
                    reply.calls.push(Call::default());
                }
                let slot = reply.calls.last_mut().expect("pushed above");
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

fn clipped(text: &str) -> String {
    if text.len() > 2_000 {
        format!("{}…", &text[..text.floor_char_boundary(2_000)])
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
        });
        let endpoint = Endpoint::new(&url, "test", 4096, None, None);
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
