## Summary

<!-- What does this PR do? One or two sentences. -->

## Related issue

<!-- Which issue or roadmap item does this close or advance, if any? -->

## Changes

<!-- Bullet list of what changed and why. Focus on the why — the diff shows the what. -->

## Test plan

- [ ] `cargo test --lib -- --test-threads=1` passes
- [ ] `cargo fmt --all -- --check` and `cargo clippy --all-targets -- -D warnings` are clean
- [ ] `make check-line-cap` is clean (no tracked text file over 400 lines)
- [ ] Visual regression snapshots updated if rendering changed (`make update-snapshots`)
- [ ] Manually tested with `cargo run -- <url or --fixture>` if behaviour changed

## Screenshots / output

<!-- If this affects rendering, paste a before/after screenshot or debug dump. -->

## Breaking changes

<!-- Does this change any public API, serialization format, or flag behaviour? If yes, describe the impact. -->
