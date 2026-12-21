# ExoLlmAI

A local, single-user AI gateway with a native desktop app and CLI. ExoLlmAI
bundles an OpenAI-compatible server, provider routing, key management, model
catalog, and an embedded dashboard so coding agents and tools can point at one
local endpoint.

Maintained by [Exocore Organization](https://github.com/Exocore-Organization).
Open source under the [MIT License](./LICENSE).

## Features

- OpenAI-compatible API (`/v1/models`, `/v1/chat/completions`, `/v1/embeddings`)
- Anthropic and Ollama-compatible endpoints
- Provider registry with key management, health checks, and rate limits
- Smart routing across providers with fallback and cooldown handling
- Native GTK/WebKit desktop app with system tray and embedded dashboard
- Single binary CLI (`exollmai`) for setup, diagnostics, and serving
- Local-only by default: binds to `127.0.0.1`, stores data under `~/exocore/exollmai`

## Languages

Most used: **Rust 99.63%** · Dockerfile 0.27% · Shell 0.10%

## Quick Start (Linux)

Download the latest release from the
[Releases](https://github.com/Exocore-Organization/ExoLlmAI/releases) page.

### Debian / Ubuntu package

```bash
# Verify the download first
sha256sum -c SHA256SUMS --ignore-missing
# or check just this file
sha256sum -c exollmai_0.1.0_amd64.deb.sha256

sudo apt install ./exollmai_0.1.0_amd64.deb
exollmai serve
```

### Portable tarball

```bash
sha256sum -c exollmai-0.1.0-x86_64-unknown-linux-gnu.tar.gz.sha256
tar -xzf exollmai-0.1.0-x86_64-unknown-linux-gnu.tar.gz
cd exollmai-0.1.0-x86_64-unknown-linux-gnu
./install.sh
exollmai desktop
```

## Build from Source

Requires Rust (edition 2024) and on Linux the WebKitGTK/GTK3 development
packages.

```bash
cargo build --release -p exollmapi-cli
./target/release/exollmai --help
```

Run tests:

```bash
cargo test --workspace
```

## Usage

See [docs/how-to-use.md](./docs/how-to-use.md) for configuration, CLI
commands, provider keys, and coding-agent setup.

## Ownership & Credits

ExoLlmAI is built and maintained by the Exocore Organization team:
[github.com/Exocore-Organization](https://github.com/Exocore-Organization).

## License

MIT © Exocore Organization. See [LICENSE](./LICENSE).
