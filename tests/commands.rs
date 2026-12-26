use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::{Command, Stdio},
};

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_mcp-touchstone"))
}
fn run(args: &[&str], ok: bool) -> String {
    let out = cli().args(args).output().unwrap();
    assert_eq!(out.status.code(), Some(if ok { 0 } else { 1 }), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn server_pages_and_invalid_params() {
    run(
        &["check-server", "--", "sh", "tests/server.sh", "good"],
        true,
    );
    let s = run(
        &["check-server", "--", "sh", "tests/server.sh", "bad"],
        false,
    );
    for id in ["MCP100", "MCP120", "MCP032", "MCP022"] {
        assert!(s.contains(id), "{s}");
    }
}

#[test]
fn client_must_complete_scenario() {
    run(
        &["check-client", "--", "sh", "tests/client.sh", "good"],
        true,
    );
    let s = run(
        &["check-client", "--", "sh", "tests/client.sh", "bad"],
        false,
    );
    assert!(s.contains("MCP012") && s.contains("MCP050"));
}

#[test]
fn proxy_preserves_bytes_and_writes_report() {
    let path = std::env::temp_dir().join(format!("proxy-{}.json", std::process::id()));
    let mut child = cli()
        .args(["proxy", "--format", "json", "--report"])
        .arg(&path)
        .args(["--", "cat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let bytes =
        b"garbage\r\n{\"jsonrpc\":\"2.0\", \"id\":7,\"method\":\"notifications/initialized\"}\n";
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success());
    assert_eq!(out.stdout, bytes);
    let report: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    fs::remove_file(path).unwrap();
    assert!(report["errors"].as_u64().unwrap() >= 4);
}

#[test]
fn schema_filters_and_sarif() {
    let path = std::env::temp_dir().join(format!("schema-{}.json", std::process::id()));
    fs::write(
        &path,
        r##"{"type":"object","properties":{"x":{"$ref":"#"},"y":{"const":42}}}"##,
    )
    .unwrap();
    let p = path.to_str().unwrap();
    run(&["check-schema", p, "--providers", "anthropic"], true);
    let s = run(
        &[
            "check-schema",
            p,
            "--providers",
            "gemini",
            "--format",
            "sarif",
        ],
        false,
    );
    let report: Value = serde_json::from_str(&s).unwrap();
    assert_eq!(report["version"], "2.1.0");
    let run_data = &report["runs"][0];
    assert_eq!(run_data["tool"]["driver"]["rules"][0]["id"], "MCP130");
    assert_eq!(run_data["results"][0]["level"], "error");
    assert_eq!(
        run_data["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        p
    );
    assert_eq!(report["runs"][0]["results"][0]["ruleId"], "MCP130");
    assert!(s.contains("MCP132") && !s.contains("MCP110"));
    let s = run(&["check-schema", p, "--providers", "openai"], false);
    assert!(s.contains("MCP110") && s.contains("MCP111"));
    fs::remove_file(path).unwrap();
}

#[test]
fn streamable_http_session() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let responses = [
            (
                "200 OK",
                "application/json",
                r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"http","version":"1"}}}"#,
            ),
            ("202 Accepted", "application/json", ""),
            (
                "200 OK",
                "text/event-stream",
                ": comment\n\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/custom\"}\n\ndata: {\"jsonrpc\":\"2.0\",\ndata: \"id\":2,\"result\":{\"tools\":[]}}\n\n",
            ),
            (
                "200 OK",
                "application/json",
                r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32602,"message":"invalid"}}"#,
            ),
            ("400 Bad Request", "application/json", ""),
            ("404 Not Found", "application/json", ""),
            ("400 Bad Request", "application/json", ""),
            ("403 Forbidden", "application/json", ""),
            ("204 No Content", "application/json", ""),
            ("404 Not Found", "application/json", ""),
        ];
        for (i, (status, mime, body)) in responses.into_iter().enumerate() {
            let mut socket = listener.accept().unwrap().0;
            let mut input = BufReader::new(&socket);
            let headers: Vec<_> = input
                .by_ref()
                .lines()
                .map(Result::unwrap)
                .take_while(|s| !s.is_empty())
                .map(|s| s.to_lowercase())
                .collect();
            // Requests 4 to 7 probe invalid headers, 8 terminates the session and 9 reuses it.
            if i > 0 && !(4..8).contains(&i) {
                assert!(headers.iter().any(|s| s == "mcp-session-id: fixture"));
                assert!(
                    headers
                        .iter()
                        .any(|s| s == "mcp-protocol-version: 2025-06-18")
                );
            }
            assert_eq!(headers[0].starts_with("delete "), i == 8);
            if let Some(n) = headers
                .iter()
                .find_map(|s| s.strip_prefix("content-length: "))
            {
                input.read_exact(&mut vec![0; n.parse().unwrap()]).unwrap();
            }
            write!(socket,"HTTP/1.1 {status}\r\nMcp-Session-Id: fixture\r\nContent-Type: {mime}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    run(&["check-server", "--url", &url], true);
    server.join().unwrap();
}

#[test]
fn proxy_relays_a_complete_live_session() {
    let out = cli()
        .args([
            "check-server",
            "--",
            env!("CARGO_BIN_EXE_mcp-touchstone"),
            "proxy",
            "--format",
            "json",
            "--",
            "sh",
            "tests/server.sh",
            "good",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let summary: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(summary["errors"], 0);
}

#[test]
fn proxy_relays_a_client_backlog() {
    let mut child = cli()
        .args(["proxy", "--", "cat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let frame = format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"notifications/x\",\"params\":{{\"x\":\"{}\"}}}}\n",
        "x".repeat(20_000)
    );
    let bytes = frame.repeat(300).into_bytes();
    let expected = bytes.clone();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    std::thread::spawn(move || input.write_all(&bytes));
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut relayed = Vec::new();
        output.read_to_end(&mut relayed).unwrap();
        tx.send(relayed)
    });
    let relayed = rx.recv_timeout(std::time::Duration::from_secs(60));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(relayed.expect("proxy stalled") == expected);
}

#[test]
fn proxy_drains_output_after_server_closes_stdin() {
    let script = "exec 0<&-; echo ready; sleep 0.3; for i in 1 2 3 4 5; do echo $i; done";
    let mut child = cli()
        .args(["proxy", "--", "sh", "-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut relayed = String::new();
    output.read_line(&mut relayed).unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"{}\n{}\n").unwrap();
    output.read_to_string(&mut relayed).unwrap();
    assert_eq!(relayed, "ready\n1\n2\n3\n4\n5\n");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let report = String::from_utf8(out.stderr).unwrap();
    assert_eq!(report.matches("MCP090").count(), 1, "{report}");
}

#[cfg(target_os = "linux")]
#[test]
fn report_write_failure_exits_with_status_2() {
    let full = || {
        fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap()
    };
    let status = cli()
        .args(["check-schema", "Cargo.lock"])
        .stdout(full())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(2));
    let status = cli()
        .args(["proxy", "--", "true"])
        .stdin(Stdio::null())
        .stderr(full())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(2));
}
