# Contributing

Thanks for helping. For anything larger than a bug fix, open an issue first so
the approach can be agreed before you spend time on it.

## Set up

Install Rust 1.88+, `ffmpeg` and `yt-dlp` (see the [README](README.md)), then:

```bash
cargo run -p oxitune-app
```

## Before a pull request

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Tests that need the network are marked `#[ignore]`; run them with
`cargo test --workspace -- --ignored` when you touch `crates/ytmusic`.

## Conventions

- `unsafe` code is forbidden across the workspace.
- Logic that can live without UI or I/O belongs in `crates/core`, with tests.
- UI text is written in both English and Vietnamese through `tr(lang, en, vi)`.
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/).
- Do not commit cookies, tokens or other personal data in code, tests or logs.
