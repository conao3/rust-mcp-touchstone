<p align="center"><img src="docs/assets/banner.png" alt="mcp-touchstone: Strict MCP conformance verifier, checking stdio proxy, and cross-LLM tool JSON Schema validator" width="880"></p>
<p align="center"><strong>Strict MCP conformance verifier, checking stdio proxy, and cross-LLM tool JSON Schema validator</strong></p>
<p align="center"><a href="https://github.com/conao3/rust-mcp-touchstone/actions/workflows/ci.yml"><img src="https://github.com/conao3/rust-mcp-touchstone/actions/workflows/ci.yml/badge.svg?branch=master" alt="CI"></a> <a href="LICENSE"><img src="https://img.shields.io/github/license/conao3/rust-mcp-touchstone" alt="License: Apache-2.0"></a> <a href="https://github.com/conao3/rust-mcp-touchstone/stargazers"><img src="https://img.shields.io/github/stars/conao3/rust-mcp-touchstone?style=flat" alt="GitHub stars"></a></p>
<p align="center"><a href="#quick-start">Quick start</a> | <a href="#before-and-after">Before and after</a> | <a href="#commands">Commands</a> | <a href="#what-it-checks">What it checks</a> | <a href="#name">Name</a> | <a href="#license">License</a></p>
<h1>mcp-touchstone</h1>

Model Context Protocol (MCP) servers and clients drift across protocol revisions, break JSON-RPC 2.0 lifecycle and capability rules, and publish `tools/list` JSON Schemas that pass one host while failing OpenAI Strict Mode, Anthropic Claude, or Google Gemini validators. `mcp-touchstone` runs strict conformance checks against MCP servers and clients over stdio or Streamable HTTP, wraps live stdio sessions in a checking proxy, and validates cross-LLM tool JSON Schema portability.

## Quick start

Probe an MCP server in one command with Nix:

```bash
nix run github:conao3/rust-mcp-touchstone -- check-server -- ./my-mcp-server
```

Or install from Git with Cargo:

```bash
cargo install --git https://github.com/conao3/rust-mcp-touchstone --locked
```

From a local checkout, run `cargo install --path . --locked`.

## Before and after

**Before:** Testing an MCP server only against one forgiving agent host leaves pre-init requests, undeclared capabilities, shutdown hangs, and provider-incompatible `inputSchema` keywords undetected until another client or LLM provider rejects the tool list.

**After:** Run `check-server` and `check-schema` in CI to catch protocol and schema violations with stable rule IDs:

```bash
mcp-touchstone check-server --call 'lookup={"isbn":"123"}' -- ./my-mcp-server
```

```text
error MCP012 Client[2] request before notifications/initialized
error MCP020 Client[4] resources capability not advertised or wrong request direction
error MCP034 Server[6] structuredContent: "title" is a required property
3 errors, 0 warnings
```

Check a tool definition file across OpenAI, Anthropic, and Gemini rules offline:

```bash
mcp-touchstone check-schema tool.json --providers openai,anthropic,gemini
```

```text
warning MCP121 $ Anthropic: describe when to use this tool
error MCP110 $.inputSchema OpenAI strict: set additionalProperties to false
error MCP111 $.inputSchema OpenAI strict: add limit to required
error MCP132 $.inputSchema.properties.mode Gemini: replace const with a single-value enum
3 errors, 1 warnings
```

## Commands

Global options apply to verification subcommands: `--format text|json|sarif` (default `text`; SARIF 2.1.0) and `--providers openai,anthropic,gemini` (comma-separated; all 3 enabled by default). Exit status is `0` when 0 errors occur (warnings allowed), `1` on errors, and `2` on usage, invalid input, or I/O failures.

| Command | Signature | Purpose |
| --- | --- | --- |
| `check-server` | `check-server [--url <URL>] [--call NAME[=JSON]] [--without-elicitation] [-- <cmd...>]` | Probes an MCP server over stdio or Streamable HTTP. |
| `check-client` | `check-client -- <cmd...>` | Drives a client over stdio to verify handshake, pagination, tool error handling, and elicitation. |
| `proxy` | `proxy [--report <FILE>] -- <cmd...>` | Forwards stdio JSON-RPC frames unchanged and reports bidirectional violations (stderr by default). |
| `check-schema` | `check-schema <PATH>` | Validates a tool, tool array, `tools/list` result, or raw `inputSchema` / `outputSchema`. |
| `scoreboard` | `scoreboard --date <YYYY-MM-DD> [--output <DIR>] <REPORTS...>` | Combines JSON reports into `scoreboard-DATE.md` and `scoreboard-DATE.html` (default `--output .`). |

### Common invocations

```bash
# Probe a Streamable HTTP server and emit JSON
mcp-touchstone check-server --url http://127.0.0.1:8080/mcp --format json

# Audit a live stdio session and write SARIF 2.1.0
mcp-touchstone proxy --report audit.sarif --format sarif -- node server.js

# Combine JSON reports into a dated Markdown and HTML scoreboard
mcp-touchstone scoreboard --date 2026-12-26 --output public node.json python.json
```

## What it checks

`mcp-touchstone` evaluates 49 rules (`MCP001` through `MCP133`) across MCP revisions `2024-11-05`, `2025-03-26`, and `2025-06-18`.

### Protocol lifecycle, framing, and transport

- **JSON-RPC 2.0 and handshake (`MCP001`-`MCP012`)**: validates `jsonrpc: "2.0"` envelopes, unique directional request IDs, matched responses, valid error codes, and `initialize` version and fields; rejects requests before `notifications/initialized`.
- **Capabilities, lists, and tools (`MCP020`-`MCP036`)**: verifies advertised capabilities and `listChanged` flags, pagination cursors (rejects repeated cursors and lists over 100 pages), `-32602` on invalid params, tool result `content` blocks, and `2025-06-18` `outputSchema` / `structuredContent` matching.
- **Progress, cancellation, elicitation, and subscriptions (`MCP040`-`MCP072`)**: checks active progress tokens and strictly increasing progress values, valid cancellation targets, `2025-06-18` flat primitive `elicitation/create` forms and responses, and `resources/subscribe` / `notifications/resources/updated` scoping.
- **Streamable HTTP and shutdown (`MCP080`-`MCP090`)**: tests missing session IDs (`400`), unknown or terminated session IDs (`404`), unsupported `MCP-Protocol-Version` headers (`400`), foreign `Origin` rejection (`4xx`), and clean stdio EOF shutdown.

### Client verification (`check-client`)

Spawns a client driver over stdio and checks `initialize`, `notifications/initialized`, ignoring an unknown notification, following a paginated `tools/list` cursor, distinguishing tool `isError: true` (`fail`) from JSON-RPC `-32602` (`rpc_error`), and handling `elicitation/create` when `2025-06-18` and `elicitation` are negotiated (`MCP050`, `MCP061`).

### Cross-LLM JSON Schema rules (`MCP100`-`MCP133`)

| Target | Rules | Checks |
| --- | --- | --- |
| Core schema | `MCP100`-`MCP103` | Object root type, valid JSON Schema dialect, reference depth limit (128), resolvable local `#` JSON Pointer `$ref`. |
| OpenAI strict | `MCP110`-`MCP112` | `additionalProperties: false` on objects, every property listed in `required`, no unsupported keywords (`oneOf`, `allOf`, `patternProperties`, `not`, `if`/`then`/`else`, `dependentRequired`, `dependentSchemas`, `unevaluatedProperties`), no root-level `anyOf`. |
| Anthropic | `MCP120`-`MCP121` | Tool names match `^[a-zA-Z0-9_-]{1,128}$`; warns on missing or empty descriptions. |
| Google Gemini | `MCP130`-`MCP133` | Rejects recursive `$ref`, `const`, and sibling constraints next to `anyOf`; warns on `additionalProperties`. |

## Name

`mcp-touchstone` combines `mcp` (Model Context Protocol) and `touchstone`, the assaying stone used to test the purity of precious metals. It shares its design philosophy with [lsp-touchstone](https://github.com/conao3/rust-lsp-touchstone).

`mcp-touchstone` is an independent project and is unaffiliated with Anthropic, OpenAI, Google, or the Model Context Protocol maintainers.

## License

Licensed under the Apache License 2.0. See [LICENSE](LICENSE) for full terms.
