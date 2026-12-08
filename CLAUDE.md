# Hermes Client — project rules

Minecraft launcher written in Rust + GPUI with a per-instance sandbox. Specs live in `docs/` (read the document for your crate before coding). UI prototype: `HermesClient.pen` / `design/screens/*.png`.

## Language

- **Everything in the repository is in English**: identifiers, file names, comments, doc comments, READMEs, docs, test names, commit messages, error `Display` strings and log messages.
- **The UI is localized** in English (`en-US`, default and fallback) and Portuguese (`pt-BR`), using Project Fluent.
  - Domain crates never build user-facing text. They return typed errors/enums; when the user needs an explanation, implement `hermes_core::Localize` and return a `hermes_core::Message` (Fluent id + args).
  - Each crate ships its strings in `crates/<crate>/locales/en-US/<crate>.ftl` and `crates/<crate>/locales/pt-BR/<crate>.ftl`. Ids are kebab-case and prefixed with the crate area (`auth-`, `java-`, `instance-`...). Both locales must define the same ids.
  - Numbers, dates and durations are formatted per locale (`10,532 h` vs `10.532 h`).

## Workspace

- Crates live in `crates/`. Dependency boundaries: `docs/01-architecture.md` §2.2–2.3. In particular:
  - only `hermes-app` depends on `gpui`/`gpui-component`;
  - `hermes-core` has no I/O and no tokio;
  - `hermes-sandbox` does not depend on `hermes-net`.
- Types that cross crate boundaries live in `hermes-core`. Do not duplicate them; if something is missing, add it there in a backwards-compatible way.
- Shared dependency versions: `[workspace.dependencies]` in the root `Cargo.toml` (use `dep.workspace = true`). New dependencies go in the crate's own `Cargo.toml`.

## Commands

- The local toolchain has no `rustdoc`: run tests with `cargo test -p <crate> --lib --tests`.
- To build in parallel without fighting over the build lock, use a dedicated target dir: `$env:CARGO_TARGET_DIR="target-<crate>"`.
- `cargo clippy -p <crate> --all-targets -- -D warnings` must pass.
- Code is formatted with `cargo fmt --all` (`rustfmt.toml`); CI fails on unformatted code (`just check` runs the same checks).

## License

- The project is licensed under the **Apache License 2.0** (`LICENSE`, `NOTICE`). The "Hermes Client" name and logo are not licensed (Apache-2.0 §6).
- Source files do not need license headers; `NOTICE` covers the project.
- Dependencies must use permissive, compatible licenses: MIT, Apache-2.0, BSD-2/3, ISC, Zlib, Unicode, MPL-2.0 (allow-list in `deny.toml`). **Forbidden**: GPL/LGPL/AGPL.
- **Never copy code from Prism Launcher/MultiMC (GPL-3.0)** or other GPL launchers. Use only the public format/API specifications documented in `docs/` and write our own implementation.

## Conventions

- Edition 2024. `thiserror` in libraries, `anyhow` only in `hermes-app`.
- No `unwrap()`/`expect()` in production code except for documented invariants.
- Secrets always use `hermes_core::SecretString`; never log them.
- All external input (zip files, API JSON, images, game files) is untrusted: validate sizes, paths (zip-slip) and hashes.
- Tests never depend on the internet: use local fixtures or a fake server.
