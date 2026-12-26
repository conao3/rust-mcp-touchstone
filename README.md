# mcp-touchstone

Check an MCP implementation from the command line, inspect a live stdio session,
or test tool definitions before sending them to a model. Touchstone speaks
JSON-RPC 2.0 and checks MCP revisions 2024-11-05, 2025-03-26 and 2025-06-18.

Install from the repository with `cargo install --locked --path .`.

## Check a server

```sh
mcp-touchstone check-server -- node server.js --stdio
mcp-touchstone check-server --url http://127.0.0.1:8080/mcp --format json
mcp-touchstone check-server -- sh tests/server.sh good
```

The probe offers 2025-06-18, accepts a supported revision, sends
`notifications/initialized` and follows the advertised tools, resources and
prompts lists. It checks each page of tools. Repeated cursors and lists that
exceed 100 pages are errors.

The probe sends an empty parameter object to the first available method among
`tools/call`, `resources/read` and `prompts/get`, expecting `-32602`. If the
server advertises `resources.subscribe`, the probe subscribes to the first
listed resource and unsubscribes from it. Use a test environment for active
probes.

The probe executes a tool only when `--call` names it. Repeat the option to call
several tools.

```sh
mcp-touchstone check-server --call 'lookup={"isbn":"123"}' -- node server.js
```

With 2025-06-18, results must carry `structuredContent` that matches the listed
`outputSchema`, unless `isError` is true. The probe advertises `elicitation` and
declines each request. Use `--without-elicitation` to verify that the server
respects a client without the capability.

Stdio uses one UTF-8 JSON message per line and closes stdin to signal shutdown.
Streamable HTTP accepts JSON and SSE responses to POST, forwards the negotiated
version and session ID, and requests session termination with DELETE. Allow
up to ten seconds per response.

After the lists, the HTTP probe sends pings with invalid headers:

| Request | Expected status | Otherwise |
| --- | --- | --- |
| Missing session ID | 400 | Warning |
| Unknown session ID | 404 | Warning |
| Terminated session ID | 404 | Error |
| Unsupported `MCP-Protocol-Version` (2025-06-18) | 400 | Error |
| Foreign `Origin` | Any 4xx | Error on loopback, warning elsewhere |

Session requests apply when the server issues an ID, and the terminated ID when
DELETE succeeds.

## Check a client

```sh
mcp-touchstone check-client -- sh tests/client.sh good
mcp-touchstone check-client -- python3 client_test_driver.py
```

Run a client driver that writes MCP messages to stdout, reads replies from
stdin and sends logs to stderr. The driver should initialize, send
`notifications/initialized`, ignore an unknown notification, list tools and
follow the returned cursor. Call `fail` and `rpc_error` with no arguments.
Verify the first result has `isError: true` and the second response contains
JSON-RPC error `-32602`. Exit successfully after both checks. Touchstone checks
the exchange and exit status. The driver checks its own internal error handling.

A driver that negotiates 2025-06-18 and advertises `elicitation` receives one
`elicitation/create` request after `notifications/initialized`. Answer with
`accept` and a string `name`, `decline` or `cancel`.

## Audit a live session

Configure the host to launch the proxy with the server command after `--`.

```sh
mcp-touchstone proxy --report audit.sarif --format sarif -- node server.js
```

The proxy forwards each line unchanged, including malformed input. It checks
both directions for handshake order, ID reuse, unmatched responses, capability
mismatches, malformed tool results, structured content that does not match its
output schema, elicitation forms and answers, resource updates without a
subscription, cancellation and progress token misuse.
The summary goes to stderr unless `--report` selects a file. Stdout carries
only server traffic.

## Check tool portability

```sh
cat > tool.json <<'JSON'
{
  "name": "lookup",
  "description": "Find a book by ISBN",
  "inputSchema": {
    "type": "object",
    "properties": {"isbn": {"type": "string"}},
    "required": ["isbn"],
    "additionalProperties": false
  }
}
JSON
mcp-touchstone check-schema tool.json --providers openai,anthropic
mcp-touchstone check-schema tool.json --format sarif > tools.sarif
```

Supply an input schema, a tool, an array of tools, a tools list or a JSON-RPC
tools list response. A tool's `outputSchema` must be valid JSON Schema with type
`object`. All providers are enabled by default. Schema checks run
locally. Use local JSON Pointer references for recursive definitions.

| Provider | Checks |
| --- | --- |
| OpenAI strict | Closed objects, required properties and unsupported keywords |
| Anthropic | Object schemas, tool name characters and length, missing descriptions |
| Gemini | Recursive references, extra properties, const and anyOf siblings |

## Reports and CI

Use `--format text`, `--format json` or `--format sarif` (SARIF 2.1.0).
JSON includes error and warning counts, a `checked` array of evaluated rule IDs
and a diagnostics array with stable rule IDs, severity, path and message. Exit status 0 permits warnings, 1
indicates errors, and 2 indicates a usage or report I/O failure.

## Scoreboard

Combine JSON reports into `scoreboard-DATE.md` and `scoreboard-DATE.html`.

```sh
mcp-touchstone check-server --format json -- node server.js > node.json
mcp-touchstone check-server --format json -- python3 server.py > python.json
mcp-touchstone scoreboard --date 2026-12-26 --output public node.json python.json
```

Each report is a column named after its file and each rule is a row. Cells show
`PASS`, `WARN`, `FAIL` or `N/A` for a rule the run did not evaluate. Columns are
sorted by name, so the same date and reports always produce identical files.
Exit status 2 indicates an invalid report, a duplicate name or an I/O failure.

## Development

Run `make check` for formatting, Clippy and offline tests. The HTTP fixture
uses a loopback socket. The stdio fixtures use a POSIX shell.

## License

Apache-2.0
