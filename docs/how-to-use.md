# How to use ExoLlmAI

ExoLlmAI is a local AI gateway. It runs a server on your machine, exposes an
OpenAI-compatible API, and ships a native desktop app plus a CLI (`exollmai`).

## 1. Install

### Debian / Ubuntu (`.deb`)

```bash
sha256sum -c SHA256SUMS
sudo apt install ./exollmai_0.1.0_amd64.deb
```

This installs `/usr/bin/exollmai`, the desktop entry, and the app icon.

### Portable tarball

```bash
sha256sum -c SHA256SUMS
tar -xzf exollmai-0.1.0-x86_64-unknown-linux-gnu.tar.gz
cd exollmai-0.1.0-x86_64-unknown-linux-gnu
./install.sh          # installs to ~/.local/bin and adds a desktop entry
```

## 2. Run it

```bash
exollmai            # opens the native desktop app (default)
exollmai desktop    # same, explicit
exollmai web        # starts the server and opens the dashboard in a browser
exollmai serve      # starts the API server only
```

By default the server listens on `127.0.0.1:20087`.

```bash
exollmai serve --host 127.0.0.1 --port 20087
```

Closing the desktop window keeps the gateway running in the system tray. Use
**Quit** in the tray to stop it.

## 3. First-run setup

1. Open the dashboard at <http://127.0.0.1:20087/>.
2. Create the local account (email + password, 8+ characters).
3. Go to **Keys** and add at least one provider key.
4. Copy the **unified API key** from the dashboard or the tray panel — this is
   what your tools authenticate with.

Data lives in `~/exocore/exollmai/` (SQLite database + encryption key).

## 4. Connect a tool

Point any OpenAI-compatible client at:

| Setting   | Value                          |
| --------- | ------------------------------ |
| Base URL  | `http://127.0.0.1:20087/v1`    |
| API key   | your unified API key           |

Claude Code and Codex CLI can also be configured from the **Agents** page in
the dashboard. Anthropic clients use `http://127.0.0.1:20087` directly; Ollama
clients use `http://127.0.0.1:20087`.

## 5. CLI reference

```bash
exollmai --help
exollmai keys    --help
exollmai models  --help
exollmai doctor  --help
```

| Command              | Purpose                                   |
| -------------------- | ----------------------------------------- |
| `exollmai desktop`   | Native desktop app + tray                 |
| `exollmai web`       | Server + browser dashboard                |
| `exollmai serve`     | API server only (`--host`, `--port`)      |
| `exollmai keys`      | List / add / remove / test API keys       |
| `exollmai models`    | List / show / search / refresh models     |
| `exollmai doctor`    | Health checks and diagnostics             |
| `exollmai setup`     | Setup wizard and default config           |
| `exollmai detect`    | Auto-detect providers and models          |
| `exollmai generate`  | Generate schema, types, completions       |

Global flags: `--config <path>`, `--log-level <level>`, `--json`.

## 6. Configuration

Configuration is loaded from, in order:

1. Built-in defaults (`core/default.toml`)
2. `EXOLLMAPI_CONFIG` or `~/.config/exollmapi/config.toml` (if present)
3. `EXOLLMAPI__*` environment variables (`__` separates sections)

Example `~/.config/exollmapi/config.toml`:

```toml
[server]
host = "127.0.0.1"
port = 20087

[features]
search = true
analytics = true
```

The API-key encryption key can be set with `EXOLLMAPI_ENCRYPTION_KEY`.

## 7. API quick check

```bash
curl http://127.0.0.1:20087/livez
curl http://127.0.0.1:20087/v1/models \
  -H "Authorization: Bearer <your-unified-key>"
```

## 8. Updating

Install the new `.deb` over the old one, or re-run `install.sh` from a newer
tarball. Your data in `~/exocore/exollmai/` is preserved.

## 9. Uninstall

```bash
sudo apt remove exollmai          # .deb install
rm -rf ~/exocore/exollmai         # remove local data (optional)
```

For the tarball install, delete `~/.local/bin/exollmai` and the desktop entry
under `~/.local/share/applications/`.
