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
            let s = s.to_str()?;
            ensure!(
                !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic()),
                "invalid session id"
            );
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

    pub fn close(&self, a: &Audit) -> Result<()> {
        if self.session.is_some() {
            let status = self
                .headers(self.client.delete(&self.url), a)
                .send()?
                .status();
            ensure!(
                status.is_success() || status == StatusCode::METHOD_NOT_ALLOWED,
                "session termination failed: {status}"
            );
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
                let reply = answer(&v);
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
