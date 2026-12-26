mod http;
use crate::rules::{
    Audit,
    Side::{self, Client, Server},
    VERSIONS,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    mem,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(10);
const ELICITATION: &str = "touchstone-elicitation";

type Input = Arc<Mutex<Option<ChildStdin>>>;
struct Process {
    child: Child,
    input: Input,
}
impl Process {
    fn spawn(cmd: Vec<String>, tx: SyncSender<Event>, side: Side) -> Result<Self> {
        let mut child = Command::new(&cmd[0])
            .args(&cmd[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        reader(child.stdout.take().unwrap(), side, tx);
        Ok(Self {
            input: Arc::new(Mutex::new(child.stdin.take())),
            child,
        })
    }
    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        Ok(write(&self.input, bytes)?)
    }
    fn close(&mut self) -> Result<()> {
        let start = Instant::now();
        while start.elapsed() < TIMEOUT {
            // A forwarder blocked in a write holds the lock until the peer reads or exits.
            if let Ok(mut input) = self.input.try_lock() {
                input.take();
            }
            if let Some(status) = self.child.try_wait()? {
                ensure!(status.success(), "peer exited with {status}");
                return Ok(());
            }
            thread::sleep(Duration::from_millis(10));
        }
        bail!("peer did not exit after EOF")
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn write(input: &Input, bytes: &[u8]) -> io::Result<()> {
    let mut input = input.lock().unwrap();
    let input = input.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
    input.write_all(bytes)?;
    input.flush()
}

type Event = (Side, io::Result<Vec<u8>>);
fn reader(input: impl Read + Send + 'static, side: Side, tx: SyncSender<Event>) {
    thread::spawn(move || {
        let mut input = BufReader::new(input);
        loop {
            let mut bytes = Vec::new();
            let result = input.read_until(b'\n', &mut bytes);
            let done = !matches!(result, Ok(1..));
            if tx.send((side, result.map(|_| bytes))).is_err() || done {
                break;
            }
        }
    });
}
/// Receives the next event, or `None` once the deadline passes even if events are queued.
fn recv_before(rx: &Receiver<Event>, deadline: Instant) -> Option<Event> {
    let left = deadline.checked_duration_since(Instant::now())?;
    rx.recv_timeout(left).ok()
}
fn shutdown(a: &mut Audit, side: Side, mut child: Process, rx: &Receiver<Event>) -> Result<()> {
    child.input.lock().unwrap().take();
    let deadline = Instant::now() + TIMEOUT;
    while let Some((_, bytes)) = recv_before(rx, deadline) {
        let bytes = bytes?;
        if bytes.is_empty() {
            break;
        }
        parse(a, side, &bytes)?;
    }
    child.close()
}
fn parse(a: &mut Audit, side: Side, bytes: &[u8]) -> Result<Value> {
    if !bytes.ends_with(b"\n") {
        a.report
            .error("MCP001", "stdio", "missing newline delimiter");
    }
    let v = serde_json::from_slice(bytes)?;
    a.observe(side, &v);
    Ok(v)
}
fn send(child: &mut Process, a: &mut Audit, side: Side, v: &Value) -> Result<()> {
    a.observe(side, v);
    child.write(format!("{v}\n").as_bytes())
}

/// Audits a frame. Call before relaying it, so that any reply is audited later.
fn inspect(a: &Mutex<Audit>, side: Side, bytes: &[u8]) {
    let a = &mut *a.lock().unwrap();
    if let Err(e) = parse(a, side, bytes) {
        a.report.error("MCP001", "stdio", e.to_string());
    }
}

/// Relays client frames, then sends one event: empty on EOF, or the error that stopped it.
fn forward(a: Arc<Mutex<Audit>>, server: Input, tx: SyncSender<Event>) {
    thread::spawn(move || {
        let mut client = BufReader::new(io::stdin());
        let end = loop {
            let mut bytes = Vec::new();
            match client.read_until(b'\n', &mut bytes) {
                Ok(1..) => {}
                result => break result.map(|_| bytes),
            }
            inspect(&a, Client, &bytes);
            if let Err(e) = write(&server, &bytes) {
                break Err(e);
            }
        };
        server.lock().unwrap().take();
        let failed = end.is_err();
        if tx.send((Client, end)).is_ok() && failed {
            // Keep the client from blocking on its stdout while server output drains.
            let _ = io::copy(&mut client, &mut io::sink());
        }
    });
}

fn relay(a: &Mutex<Audit>, rx: &Receiver<Event>) -> Result<()> {
    let mut output = io::stdout().lock();
    let mut eof = false;
    let mut failure = None;
    loop {
        let event = match &failure {
            Some((deadline, _)) => recv_before(rx, *deadline),
            None if eof => Some(rx.recv_timeout(TIMEOUT)?),
            None => Some(rx.recv()?),
        };
        match event {
            None => break,
            Some((Client, Ok(_))) => eof = true,
            Some((Client, Err(e))) => failure = Some((Instant::now() + TIMEOUT, e)),
            Some((Server, bytes)) => {
                let bytes = bytes?;
                if bytes.is_empty() {
                    break;
                }
                inspect(a, Server, &bytes);
                output.write_all(&bytes)?;
                output.flush()?;
            }
        }
    }
    failure.map_or(Ok(()), |(_, e)| Err(e.into()))
}

pub fn proxy(a: &mut Audit, cmd: Vec<String>) -> Result<()> {
    let (tx, rx) = mpsc::sync_channel(64);
    let mut child = Process::spawn(cmd, tx.clone(), Server)?;
    let shared = Arc::new(Mutex::new(mem::take(a)));
    forward(shared.clone(), child.input.clone(), tx);
    let result = relay(&shared, &rx);
    *a = mem::take(&mut *shared.lock().unwrap());
    result?;
    child.close()
}

fn request(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}
fn reply(id: &Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}

fn answer(a: &Audit, msg: &Value) -> Value {
    match msg["method"].as_str() {
        Some("ping") => reply(&msg["id"], json!({})),
        Some("elicitation/create")
            if a.structured() && a.client_caps["elicitation"].is_object() =>
        {
            reply(&msg["id"], json!({"action":"decline"}))
        }
        _ => rpc_error(&msg["id"], -32601, "Method not found"),
    }
}

enum Peer {
    Http(http::Http),
    Stdio(Process, Receiver<Event>),
}
impl Peer {
    fn exchange(&mut self, a: &mut Audit, v: Value) -> Result<Value> {
        match self {
            Self::Http(http) => {
                a.observe(Client, &v);
                http.send(a, &v)
            }
            Self::Stdio(child, rx) => {
                send(child, a, Client, &v)?;
                if v.get("id").is_none() {
                    return Ok(Value::Null);
                }
                let deadline = Instant::now() + TIMEOUT;
                loop {
                    let (_, bytes) =
                        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
                    let bytes = bytes?;
                    ensure!(!bytes.is_empty(), "server closed stdout before replying");
                    let msg = parse(a, Server, &bytes)?;
                    if msg.get("method").is_none() {
                        ensure!(msg["id"] == v["id"], "wrong response id");
                        return Ok(msg);
                    }
                    if msg.get("id").is_some() {
                        let response = answer(a, &msg);
                        send(child, a, Client, &response)?;
                    }
                }
            }
        }
    }
}

/// Optional server probe settings.
pub struct Options {
    pub elicitation: bool,
    pub calls: Vec<(String, Value)>,
}

pub fn server(
    a: &mut Audit,
    url: Option<String>,
    cmd: Vec<String>,
    options: &Options,
) -> Result<()> {
    let mut peer = if let Some(url) = url {
        Peer::Http(http::Http::new(url)?)
    } else {
        let (tx, rx) = mpsc::sync_channel(64);
        Peer::Stdio(Process::spawn(cmd, tx, Server)?, rx)
    };
    let mut result = probe(a, &mut peer, options);
    if let (Ok(()), Peer::Http(http)) = (&result, &peer) {
        result = http.edges(a);
    }
    let shutdown = match peer {
        Peer::Http(http) => http.close(a),
        Peer::Stdio(child, rx) => shutdown(a, Server, child, &rx),
    };
    result.and(shutdown)
}

fn identity() -> Value {
    json!({"name":crate::CRATE_NAME,"version":env!("CARGO_PKG_VERSION")})
}
fn probe(a: &mut Audit, peer: &mut Peer, options: &Options) -> Result<()> {
    let capabilities = if options.elicitation {
        json!({"elicitation":{}})
    } else {
        json!({})
    };
    peer.exchange(
        a,
        request(
            1,
            "initialize",
            json!({"protocolVersion":VERSIONS[0],"capabilities":capabilities,"clientInfo":identity()}),
        ),
    )?;
    ensure!(
        VERSIONS.contains(&a.version.as_str()),
        "protocol negotiation failed"
    );
    peer.exchange(
        a,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )?;
    let mut id = 1;
    let mut resource = None;
    for cap in ["tools", "resources", "prompts"] {
        if !a.caps[cap].is_object() {
            continue;
        }
        let method = format!("{cap}/list");
        let mut params = json!({});
        let mut seen = std::collections::HashSet::new();
        for page in 1..=100 {
            id += 1;
            let msg = peer.exchange(a, request(id, &method, params))?;
            if msg.get("error").is_some() {
                a.report
                    .error("MCP020", &method, "advertised list request failed");
                break;
            }
            if cap == "resources" && resource.is_none() {
                resource = msg["result"][cap][0]["uri"].as_str().map(str::to_owned);
            }
            let Some(cursor) = msg["result"].get("nextCursor") else {
                break;
            };
            if !cursor.is_string() || !seen.insert(cursor.clone()) {
                break;
            }
            if page == 100 {
                bail!("{method} exceeded 100 pages");
            }
            params = json!({"cursor":cursor});
        }
    }
    if a.caps["resources"]["subscribe"] == true
        && let Some(uri) = resource
    {
        a.report.check(&["MCP072"]);
        for method in ["resources/subscribe", "resources/unsubscribe"] {
            id += 1;
            let msg = peer.exchange(a, request(id, method, json!({"uri":uri})))?;
            if msg.get("error").is_some() {
                a.report
                    .error("MCP072", method, "advertised subscription request failed");
                break;
            }
        }
    }
    for (name, arguments) in &options.calls {
        a.report.check(&["MCP036"]);
        id += 1;
        let params = json!({"name":name,"arguments":arguments});
        let msg = peer.exchange(a, request(id, "tools/call", params))?;
        if msg.get("error").is_some() || msg["result"]["isError"] == true {
            a.report
                .error("MCP036", name, "requested tool call returned an error");
        }
    }
    let method = if a.caps["tools"].is_object() {
        "tools/call"
    } else if a.caps["resources"].is_object() {
        "resources/read"
    } else if a.caps["prompts"].is_object() {
        "prompts/get"
    } else {
        return Ok(());
    };
    a.report.check(&["MCP022"]);
    let msg = peer.exchange(a, request(id + 1, method, json!({})))?;
    if msg["error"]["code"] != -32602 {
        a.report.error(
            "MCP022",
            method,
            "expected -32602 for missing required parameters",
        );
    }
    Ok(())
}

fn rpc_error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn fixture_tool(name: &str) -> Value {
    json!({"name":name,"description":"Call with no arguments to exercise error handling",
        "inputSchema":{"type":"object","properties":{},"additionalProperties":false}})
}

pub fn client(a: &mut Audit, cmd: Vec<String>) -> Result<()> {
    let (tx, rx) = mpsc::sync_channel(64);
    let mut child = Process::spawn(cmd, tx, Client)?;
    a.report.check(&["MCP050"]);
    let mut listed = false;
    let mut paged = false;
    let mut tool_error = false;
    let mut standard_error = false;
    let mut eliciting = false;
    loop {
        if paged && tool_error && standard_error && !eliciting {
            return shutdown(a, Client, child, &rx);
        }
        let (_, bytes) = rx.recv_timeout(TIMEOUT)?;
        let bytes = bytes?;
        if bytes.is_empty() {
            break;
        }
        let msg = parse(a, Client, &bytes)?;
        let method = msg["method"].as_str().unwrap_or_default();
        if method == "notifications/initialized" {
            send(
                &mut child,
                a,
                Server,
                &json!({"jsonrpc":"2.0","method":"notifications/touchstone/unknown","params":{}}),
            )?;
            if !eliciting && a.structured() && a.client_caps["elicitation"].is_object() {
                eliciting = true;
                let form = json!({"message":"Enter a name for the conformance check",
                    "requestedSchema":{"type":"object","properties":{"name":{"type":"string"}},
                        "required":["name"]}});
                let mut elicit = request(1, "elicitation/create", form);
                elicit["id"] = json!(ELICITATION);
                send(&mut child, a, Server, &elicit)?;
            }
            continue;
        }
        if msg.get("method").is_none() {
            if eliciting && msg["id"] == ELICITATION {
                if msg.get("error").is_some() {
                    a.report
                        .error("MCP061", "client", "advertised elicitation request failed");
                }
                eliciting = false;
            }
            continue;
        }
        let Some(id) = msg.get("id") else {
            continue;
        };
        let p = &msg["params"];
        let response = match method {
            "initialize" => {
                let version = p["protocolVersion"]
                    .as_str()
                    .filter(|v| VERSIONS.contains(v))
                    .unwrap_or(VERSIONS[0]);
                reply(
                    id,
                    json!({"serverInfo":identity(),"protocolVersion":version,"capabilities":{"tools":{}}}),
                )
            }
            "ping" => reply(id, json!({})),
            "tools/list" if p.get("cursor").is_none() => {
                listed = true;
                reply(
                    id,
                    json!({"tools":[fixture_tool("fail")],"nextCursor":"page-2"}),
                )
            }
            "tools/list" if listed && p["cursor"] == "page-2" => {
                paged = true;
                reply(id, json!({"tools":[fixture_tool("rpc_error")]}))
            }
            "tools/list" => {
                a.report.error("MCP021", "tools/list", "unexpected cursor");
                rpc_error(id, -32602, "Invalid cursor")
            }
            "tools/call" if listed && p["name"] == "fail" => {
                tool_error = true;
                reply(
                    id,
                    json!({"isError":true,"content":[{"type":"text","text":"Intentional tool failure"}]}),
                )
            }
            "tools/call" => {
                if paged && p["name"] == "rpc_error" {
                    standard_error = true;
                } else {
                    a.report
                        .error("MCP050", "tools/call", "use a listed tool name");
                }
                rpc_error(id, -32602, "Invalid params")
            }
            _ => rpc_error(id, -32601, "Method not found"),
        };
        send(&mut child, a, Server, &response)?;
    }
    a.report.error(
        "MCP050",
        "client",
        "follow page-2 and call fail and rpc_error",
    );
    child.close()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_deadline_ignores_queued_events() {
        let (tx, rx) = mpsc::sync_channel(2);
        tx.send((Server, Ok(b"first".to_vec()))).unwrap();
        tx.send((Server, Ok(b"second".to_vec()))).unwrap();
        assert!(recv_before(&rx, Instant::now() + TIMEOUT).is_some());
        let expired = Instant::now();
        thread::sleep(Duration::from_millis(1));
        assert!(recv_before(&rx, expired).is_none());
    }
}
