use colored::{Color, Colorize};
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};
use std::io::Write;

use crate::Result;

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

#[derive(Debug, Default)]
struct Section(std::cell::RefCell<String>);

impl Section {
    fn reset(&self) {
        self.0.borrow_mut().clear();
    }

    fn show(&self, text: &str, label: &str, color: Color) {
        let mut current = self.0.borrow_mut();
        if current.as_str() != label {
            if !current.is_empty() {
                println!();
            }
            *current = label.to_string();
            print!("{}", label.color(color));
        }
        print!("{}", text.color(color));
        std::io::stdout().flush().ok();
    }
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
    section: Section,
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
            section: Section::default(),
        }
    }

    /// Label printed above model output: the real model name.
    fn model_label(&self) -> String {
        format!("{}: ", self.model)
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

    fn body(&self, messages: &[Value], tools: &Value, stream: bool) -> Value {
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "tools": tools,
            "stream": stream,
        });
        if self.max_tokens > 0 {
            body.as_object_mut()
                .map(|fields| fields.insert("max_tokens".into(), json!(self.max_tokens)));
        }
        body
    }

    pub async fn completion(
        &self,
        messages: &[Value],
        tools: &Value,
        stream: bool,
    ) -> Result<Reply> {
        if stream {
            self.stream(messages, tools).await
        } else {
            self.once(messages, tools).await
        }
    }

    async fn once(&self, messages: &[Value], tools: &Value) -> Result<Reply> {
        self.section.reset();
        let resp = self
            .request(&self.body(messages, tools, false))
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format!("{status}: {}", clipped(&body)).into());
        }
        let value: Value = serde_json::from_str(&body)?;
        let message = value
            .pointer("/choices/0/message")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let calls = message
            .get("tool_calls")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .map(|tc| Call {
                        id: tc
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .into(),
                        name: tc
                            .pointer("/function/name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .into(),
                        args: tc
                            .pointer("/function/arguments")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .into(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let content = message
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let reasoning = reasoning_of(&message).unwrap_or_default().to_string();
        if !reasoning.is_empty() {
            self.section.show(&reasoning, "think: ", Color::Magenta);
        }
        self.section
            .show(&content, &self.model_label(), Color::Cyan);
        println!();
        std::io::stdout().flush().ok();
        Ok(Reply {
            content,
            reasoning,
            calls,
            truncated: value
                .pointer("/choices/0/finish_reason")
                .and_then(Value::as_str)
                == Some("length"),
            ..Default::default()
        })
    }

    async fn stream(&self, messages: &[Value], tools: &Value) -> Result<Reply> {
        self.section.reset();
        let mut resp = self
            .request(&self.body(messages, tools, true))
            .send()
            .await?;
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
                        drain(&mut buf, &mut reply, &self.section, &self.model_label())?;
                    }
                    None => break,
                },
                _ = tokio::signal::ctrl_c() => {
                    reply.interrupted = true;
                    break;
                }
            }
        }
        if reply.content.trim().is_empty() {
            println!("{}", format!("{}[empty output]", self.model_label()).cyan());
        }
        println!();
        std::io::stdout().flush().ok();
        Ok(reply)
    }
}

fn drain(buf: &mut String, reply: &mut Reply, section: &Section, model_label: &str) -> Result<()> {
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
            section.show(text, model_label, Color::Cyan);
            reply.content.push_str(text);
        }
        if let Some(text) = delta.and_then(reasoning_of) {
            section.show(text, "think: ", Color::Magenta);
            reply.reasoning.push_str(text);
        }
        if let Some(list) = delta
            .and_then(|d| d.get("tool_calls"))
            .and_then(Value::as_array)
        {
            list.iter().for_each(|tc| {
                let idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                while reply.calls.len() <= idx {
                    reply.calls.push(Call::default());
                }
                let slot = &mut reply.calls[idx];
                if let Some(id) = tc.get("id").and_then(Value::as_str) {
                    slot.id.push_str(id);
                }
                if let Some(name) = tc.pointer("/function/name").and_then(Value::as_str) {
                    slot.name.push_str(name);
                }
                if let Some(args) = tc.pointer("/function/arguments").and_then(Value::as_str) {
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
