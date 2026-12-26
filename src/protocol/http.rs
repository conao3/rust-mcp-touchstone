use super::*;
use reqwest::{
    StatusCode,
    blocking::{Client, Response},
    header::CONTENT_TYPE,
};

pub(super) struct Http {
    url: String,
    client: Client,
    session: Option<String>,
}

impl Http {
    pub fn new(url: String) -> Result<Self> {
        Ok(Self {
            url,
            client: Client::builder()
                .timeout(TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            session: None,
        })
    }

    fn headers(
        &self,
        mut req: reqwest::blocking::RequestBuilder,
        a: &Audit,
    ) -> reqwest::blocking::RequestBuilder {
        if let Some(s) = &self.session {
            req = req.header("Mcp-Session-Id", s);
        }
        if !a.version.is_empty() {
            req = req.header("MCP-Protocol-Version", &a.version);
        }
        req.header("Accept", "application/json, text/event-stream")
    }

    pub fn send(&mut self, a: &mut Audit, v: &Value) -> Result<Value> {
        let res = self
            .headers(self.client.post(&self.url), a)
            .json(v)
            .send()?
            .error_for_status()?;
        if v.get("id").is_none() {
            ensure!(
                res.status() == StatusCode::ACCEPTED && res.bytes()?.is_empty(),
                "expected empty HTTP 202 for notification"
            );
            return Ok(Value::Null);
        }
        ensure!(
            res.status() == StatusCode::OK,
            "expected HTTP 200 for request"
        );
        if v["method"] == "initialize"
            && let Some(s) = res.headers().get("Mcp-Session-Id")
        {
            a.report.check(&["MCP080"]);
            if s.is_empty() || !s.as_bytes().iter().all(u8::is_ascii_graphic) {
                a.report.error(
                    "MCP080",
                    "http",
                    "session id must contain visible ASCII characters only",
                );
            }
            let s = s.to_str()?;
            self.session = Some(s.into());
        }
        let mime = res
            .headers()
            .get(CONTENT_TYPE)
            .context("missing Content-Type")?
            .to_str()?
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_ascii_lowercase();
        match mime.as_str() {
            "application/json" => {
                let reply: Value = res.json()?;
                a.observe(Server, &reply);
                ensure!(
                    reply["id"] == v["id"] && reply.get("method").is_none(),
                    "expected matching HTTP response"
                );
                Ok(reply)
            }
            "text/event-stream" => stream(self, a, res, &v["id"]),
            _ => bail!("unsupported Content-Type {mime}"),
        }
    }

    /// Sends a ping outside the audited exchange and returns the HTTP status.
    fn ping(
        &self,
        session: Option<&str>,
        version: &str,
        origin: Option<&str>,
    ) -> Result<StatusCode> {
        let mut req = self
            .client
            .post(&self.url)
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", version);
        if let Some(session) = session {
            req = req.header("Mcp-Session-Id", session);
        }
        if let Some(origin) = origin {
            req = req.header("Origin", origin);
        }
        let mut body = request(1, "ping", json!({}));
        body["id"] = json!("touchstone-edge");
        Ok(req.json(&body).send()?.status())
    }

    /// Checks how the server treats invalid session, version and origin headers.
    pub fn edges(&self, a: &mut Audit) -> Result<()> {
        if a.version == "2024-11-05" {
            return Ok(());
        }
        let version = a.version.clone();
        let session = self.session.as_deref();
        if session.is_some() {
            a.report.check(&["MCP081", "MCP082"]);
            let status = self.ping(None, &version, None)?;
            if status != StatusCode::BAD_REQUEST {
                a.report.warn(
                    "MCP081",
                    "http",
                    format!("expected 400 without a session id, got {status}"),
                );
            }
            let status = self.ping(Some("touchstone-unknown-session"), &version, None)?;
            if status != StatusCode::NOT_FOUND {
                a.report.warn(
                    "MCP082",
                    "http",
                    format!("expected 404 for an unknown session id, got {status}"),
                );
            }
        }
        if a.structured() {
            a.report.check(&["MCP084"]);
            let status = self.ping(session, "1900-01-01", None)?;
            if status != StatusCode::BAD_REQUEST {
                a.report.error(
                    "MCP084",
                    "http",
                    format!("expected 400 for an unsupported protocol version, got {status}"),
                );
            }
        }
        a.report.check(&["MCP085"]);
        let status = self.ping(session, &version, Some("https://touchstone.invalid"))?;
        if !status.is_client_error() {
            let message = format!("expected a foreign Origin to be rejected, got {status}");
            if self.loopback()? {
                a.report.error("MCP085", "http", message);
            } else {
                a.report.warn("MCP085", "http", message);
            }
        }
        Ok(())
    }

    /// Loopback servers are the target of DNS rebinding.
    fn loopback(&self) -> Result<bool> {
        let url = reqwest::Url::parse(&self.url)?;
        let host = url.host_str().unwrap_or_default();
        Ok(host == "localhost"
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback()))
    }

    pub fn close(&self, a: &mut Audit) -> Result<()> {
        if let Some(session) = &self.session {
            let status = self
                .headers(self.client.delete(&self.url), a)
                .send()?
                .status();
            ensure!(
                status.is_success() || status == StatusCode::METHOD_NOT_ALLOWED,
                "session termination failed: {status}"
            );
            if status.is_success() && !a.version.is_empty() {
                a.report.check(&["MCP083"]);
                let status = self.ping(Some(session), &a.version, None)?;
                if status != StatusCode::NOT_FOUND {
                    a.report.error(
                        "MCP083",
                        "http",
                        format!("expected 404 for a terminated session, got {status}"),
                    );
                }
            }
        }
        Ok(())
    }
}

fn stream(http: &Http, a: &mut Audit, res: Response, id: &Value) -> Result<Value> {
    let mut data = Vec::new();
    for line in BufReader::new(res).lines() {
        let line = line?;
        if let Some(field) = line.strip_prefix("data:") {
            data.push(field.strip_prefix(' ').unwrap_or(field).to_owned());
        } else if line.is_empty() && !data.is_empty() {
            let v: Value = serde_json::from_str(&data.join("\n"))?;
            data.clear();
            a.observe(Server, &v);
            if v.get("method").is_none() {
                ensure!(&v["id"] == id, "unexpected SSE response id");
                return Ok(v);
            }
            if v.get("id").is_some() {
                let reply = answer(a, &v);
                a.observe(Client, &reply);
                let ack = http
                    .headers(http.client.post(&http.url), a)
                    .json(&reply)
                    .send()?;
                ensure!(
                    ack.status() == StatusCode::ACCEPTED && ack.bytes()?.is_empty(),
                    "expected empty HTTP 202 for client response"
                );
            }
        }
    }
    bail!("SSE stream ended before a response")
}
