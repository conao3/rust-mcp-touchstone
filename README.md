<p align="center"><img src="docs/assets/banner.png" alt="mcp-touchstone: Strict MCP conformance verifier, checking stdio proxy, and cross-LLM tool JSON Schema validator" width="880"></p>
<p align="center"><strong>Strict MCP conformance verifier, checking stdio proxy, and cross-LLM tool JSON Schema validator</strong></p>
<p align="center"><a href="https://github.com/conao3/rust-mcp-touchstone/actions/workflows/ci.yml"><img src="https://github.com/conao3/rust-mcp-touchstone/actions/workflows/ci.yml/badge.svg?branch=master" alt="CI"></a> <a href="LICENSE"><img src="https://img.shields.io/github/license/conao3/rust-mcp-touchstone" alt="License: Apache-2.0"></a> <a href="https://github.com/conao3/rust-mcp-touchstone/stargazers"><img src="https://img.shields.io/github/stars/conao3/rust-mcp-touchstone?style=flat" alt="GitHub stars"></a></p>
<p align="center"><a href="#quick-start">Quick start</a> | <a href="#commands">Commands</a> | <a href="#capabilities">Capabilities</a> | <a href="#license">License</a></p>
<h1>mcp-touchstone</h1>

Model Context Protocol (MCP) servers and clients frequently drift across protocol revisions, violate JSON-RPC 2.0 framing, or publish tool JSON Schemas rejected by downstream LLM providers. `mcp-touchstone` verifies MCP servers and clients strictly across revisions `2024-11-05`, `2025-03-26`, and `2025-06-18`. It also provides a checking stdio proxy for live sessions and a standalone validator for tool JSON Schemas.

## Quick start

`mcp-touchstone` is installed from source or via its Nix flake (`packages.default` and `apps.default`).

### Install with Cargo

```bash
git clone https://github.com/conao3/rust-mcp-touchstone
cd rust-mcp-touchstone
cargo install --locked --path .
```

### Run with Nix

```bash
nix run github:conao3/rust-mcp-touchstone -- --help
```

## Commands

### Verify an MCP server

```bash
mcp-touchstone check-server \
  --call search='{"query":"rust"}' \
  -- ./my-mcp-server
```

Pass `--url <URL>` to verify an HTTP endpoint, or `--without-elicitation` when testing servers without elicitation support.

### Verify an MCP client

```bash
mcp-touchstone check-client -- ./my-mcp-client
```

### Wrap a server with the checking stdio proxy

```bash
mcp-touchstone proxy --report report.json -- ./my-mcp-server
```

### Validate tool schemas and build scoreboards

```bash
mcp-touchstone check-schema ./schemas/tools.json
mcp-touchstone scoreboard --dir ./reports
```

| Subcommand | Signature | Purpose |
| --- | --- | --- |
| `check-server` | `check-server [--url <URL>] [--call NAME[=JSON]] [--without-elicitation] -- <cmd...>` | Runs conformance checks against an MCP server over stdio or HTTP. |
| `check-client` | `check-client -- <cmd...>` | Verifies an MCP client implementation against the protocol spec. |
| `proxy` | `proxy [--report <file>] -- <cmd...>` | Inspects live JSON-RPC 2.0 traffic over stdio and records violations. |
| `check-schema` | `check-schema <path>` | Validates tool JSON Schemas for cross-LLM provider compatibility. |
| `scoreboard` | `scoreboard --dir <dir>` | Aggregates saved conformance reports from a directory. |

## Capabilities

- Speaks JSON-RPC 2.0 across MCP protocol revisions `2024-11-05`, `2025-03-26`, and `2025-06-18`.
- Exercises live tool invocations during server checks via repeatable `--call NAME[=JSON]` flags.
- Catches protocol framing errors and capability mismatches inline through the checking stdio proxy.
- Flags tool JSON Schema constructs that fail across major LLM tool-calling validators.
- Produces directory-level conformance scoreboards for CI tracking across multiple servers.

## License

Licensed under the Apache License 2.0. See [LICENSE](LICENSE) for full terms.
