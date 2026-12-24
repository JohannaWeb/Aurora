# Contributing to Aurora

Aurora is an experimental browser engine written in Rust. It is early-stage, opinionated, and moving fast. Contributions are welcome if you understand what you are getting into.

---

## What kind of project is this

Aurora is not a hobbyist project and not trying to become a general-purpose browser. It is a serious attempt to build a sovereign, GPU-accelerated browser engine from the ground up in Rust, aligned with the Bastion stack. The long-term differentiator is capability-gated identity and decentralized protocol support — not just another Chromium wrapper.

That means some decisions that look like shortcuts are intentional. Some Web APIs will remain partial forever if full compliance is not load-bearing for the goal.

Read the [README](README.md), especially *Known Limits* and *Roadmap*, before pitching large features. [SECURITY.md](SECURITY.md) describes the security model.

---

## Ways to contribute

- **Bug reports** — open an issue using the bug report template
- **Roadmap work** — pick something from the README's roadmap or the table below
- **Web Platform Tests** — make a failing test pass and record it with `make wpt-update`
- **Test coverage** — new unit tests and snapshot additions are always useful
- **Documentation fixes** — if something in the docs is wrong or misleading, fix it

If you want to work on something significant, open an issue first so the work is not duplicated.

---

## Setting up the environment

### Option 1 — GitHub Codespaces

The repo ships a devcontainer. Click **Code → Codespaces → New codespace** on GitHub. The system packages are installed and the vendored crates are patched automatically.

### Option 2 — Local Linux

You need [rustup](https://rustup.rs), which installs the nightly pinned in `rust-toolchain.toml`, and the system packages listed under [Requirements](README.md#requirements) in the README.

### macOS / Windows

Not tested. The libraries Aurora uses support both, so reports and fixes are welcome.

---

## Building and running

```bash
# Patch the vendored crates: once, and after scripts/patches/ changes
scripts/vendor_patches.py apply

# Build
cargo build

# Run with the default demo fixture
cargo run -- --fixture demo

# Fetch a live page (debug builds are slow on real sites)
cargo run --release -- https://example.com/

# Debug flags
cargo run -- --fixture google-homepage --debug-dom --debug-style --debug-layout
```

The windowed renderer requires a display. In headless CI or Codespaces without X forwarding, use screenshot mode instead:

```bash
make screenshot FIXTURE=demo
```

---

## Testing

```bash
# Library tests; run them on one thread
cargo test --lib -- --test-threads=1

# What CI also checks
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
make check-line-cap

# Visual regression tests (compares against stored snapshots)
make check-snapshots

# Regenerate snapshots after an intentional visual change
make update-snapshots

# Web Platform Tests, compared with tests/wpt/expectations/
make wpt-fetch
make wpt WPT_PATHS="dom/nodes"
```

These must pass before any PR is merged. Visual regression failures need to be explained in the PR description.

---

## Code conventions

### File size cap

**Tracked text files must not exceed 400 physical lines** (including tests and JavaScript, excluding `Cargo.lock`). This is enforced locally and in CI via:

```bash
make check-line-cap
```

The cap is deliberate — it keeps modules focused. If a file is growing beyond 400 lines, split it into a module directory with logical sub-files, following the pattern used throughout `src/`.

### One purpose per PR

**A pull request does one thing.** Aim for about 400 changed lines, not counting generated files or lock files, and split larger work into stacked PRs.

### Web APIs are Rust

New Web APIs are native Rust, not JavaScript. Don't add to `src/js_polyfills`; moving something out of it is always welcome. Members that fit are declared in [`idl/`](idl/README.md), which generates their bindings and type conversions.

An API describes what Aurora can really do. Don't claim a feature, plugin or permission it doesn't have to satisfy a site.

### Comments

Do not explain *what* the code does — well-named identifiers already do that. Only add a comment when the *why* is non-obvious: a spec constraint, a workaround for a known upstream bug, or a subtle invariant. No multi-line comment blocks.

### Error handling

Do not add fallbacks or error handling for scenarios that cannot happen. Trust internal guarantees. Validate only at system boundaries (user input, network responses, external APIs).

### No speculative features

Do not add abstractions, generics, or configuration for hypothetical future requirements. Implement exactly what the task needs.

---

## Where help is most useful

| Area | Where | Example open tasks |
|---|---|---|
| Polyfills to Rust | `src/js_polyfills` | `Event`, `Response`, `XMLHttpRequest`, `Blob`, `FormData`, `AbortController`, streams |
| Forms | `src/js_v8/collections` | `form.elements`, `select.options`, `table.rows` |
| Object shapes | `src/js_v8` | `getBoundingClientRect()`, `createRange()`, `dataset` and `element.style` return plain objects |
| Iframes | `src/js_v8/runtime/frames.rs` | Painting frame content, cross-origin documents, `postMessage` from sandboxed frames |
| Web security | `src/fetch` | CSP for pages, `SameSite` cookies, `Referrer-Policy` |
| Media | `src/media` | Dropped frames in long playback, text tracks, `progress` events |

If you want to pick up a task, comment on the relevant issue or open a new one so work is not duplicated.

---

## Submitting a pull request

1. Fork the repo, create a branch from `main`.
2. Keep the PR to one purpose, and stack smaller PRs if needed.
3. Make sure the checks under [Testing](#testing) pass.
4. Fill in the PR template, including the test plan.
5. Link to the issue the PR closes, if there is one.

First-time contributors: a small PR fixing a bug or adding a test is a good starting point.

---

## License

By contributing you agree your contribution is licensed under the [Mozilla Public License 2.0](LICENSE) that covers this project.
