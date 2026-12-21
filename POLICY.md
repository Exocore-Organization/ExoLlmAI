# Security Policy

## Supported Versions

| Version | Supported          |
| ------- | ------------------ |
| 0.1.x   | :white_check_mark: |

## Reporting a Vulnerability

Please do **not** open a public issue for security vulnerabilities.

- Report privately via GitHub Security Advisories on
  [Exocore Organization](https://github.com/Exocore-Organization) or email
  <exocoreai@gmail.com>.
- Include the affected version, a description of the issue, and steps to
  reproduce when possible.
- You can expect an acknowledgement within 72 hours. We aim to ship a fix and
  publish an advisory for confirmed issues.

## Scope

ExoLlmAI is a **local**, single-user AI gateway. It binds to `127.0.0.1` by
default and is not intended to be exposed directly to the public internet.
Reports about the Rust core, server, CLI, desktop app, and release packaging
are all in scope.

## Supply Chain

Release artifacts (`.deb`, `.tar.gz`) are built from this repository and are
published together with a `SHA256SUMS` file. Always verify checksums before
installing:

```bash
sha256sum -c SHA256SUMS
```

## License

See [LICENSE](./LICENSE). ExoLlmAI is open source under the MIT License.
