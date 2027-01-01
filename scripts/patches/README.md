# Vendored crate patches

Aurora builds against patched copies of a few crates. The pristine source is
the crates.io release; Aurora's changes live here as one `git format-patch`
series per crate, in `<crate>-<version>/`. The layout follows
[kitesurf](https://github.com/cloudflare/kitesurf/tree/main/scripts/patches).

`scripts/vendor_patches.py apply` (or `make vendor`) downloads each release,
checks its sha256 against the crates.io index, commits it to a git repository
in `target/vendor-patched/<crate>-<version>/` and tags it `vendor-base`, then
applies the series with `git am`. `[patch.crates-io]` in `Cargo.toml` points
at those trees. A tree whose series is unchanged is left alone, so running
`apply` before every build is cheap.

| Series | Patches | Why |
|---|---|---|
| `blitz-dom-0.3.0-beta.7` | 36 | Late stylesheet loads for removed nodes; message receiver survives a caught handler panic; two blank lines in `events/driver.rs` carried over from the fork; text and comment nodes read as an empty layout instead of panicking; elements first styled when a `display: none` ancestor is shown get their layout children constructed; image requests carry the image `Accept` value, so Aurora can tell them from fonts; shadow DOM (0007-0014): shadow root nodes, the flat tree, slots, and styles per shadow tree; animations (0015-0017): events of animations and transitions for the embedder to dispatch; the layout of placeholders; out-of-flow boxes painted in the stacking context they belong to; transforms that follow a box's size; animations that end when an ancestor is hidden; stylesheets that script makes (0023-0027); what an ancestor cuts off isn't hit; doctype and fragment nodes; `:defined`; templates are the parents of their contents; what a control shows is in a shadow tree that script doesn't see; passwords are shown as bullets; a fragment becomes a shadow root, and all children are taken out at once; nodes that are gone when a change ends, and no second panic after one |
| `blitz-paint-0.3.0-beta.7` | 9 | `<body>`'s overflow propagates to the viewport (CSS Overflow 3 §3.3); shadow root nodes have no box; inline elements paint `background-image` and `background-clip: text`; placeholders; a selection that light text can be read on; nodes that paint boxes contained further out aren't culled; which axes a node clips is asked of blitz-dom; doctypes and fragments paint nothing |
| `stylo-0.25.0` | 2 | An unstyled element is not `display: none` (stylo#387); Servo mode implements the Media Queries 4/5 features it lacked (`display-mode`, `color-gamut`, `dynamic-range`, `forced-colors`, `scripting`, ...) |
| `stylo_atoms-0.25.0` | 1 | Atoms for those media feature names |
| `fontique-0.14.0` | 1 | Fallback answers for untracked script/locale pairs (Latin with any `lang`) are cached instead of re-asking fontconfig under a global lock on every text run |

Each patch's commit message says why it exists, how it is tested, and when to
drop it. `scripts/vendor_patches.py status` lists the series and the newest
release of each crate.

## Changing a patch

```bash
scripts/vendor_patches.py apply
# edit target/vendor-patched/blitz-dom-0.3.0-beta.7/src/...
cargo build
git -C target/vendor-patched/blitz-dom-0.3.0-beta.7 commit -a
scripts/vendor_patches.py regen blitz-dom
git diff -- scripts/patches/
```

Each commit after `vendor-base` becomes one numbered patch, so keep them
atomic; `git rebase -i vendor-base` in the tree to amend, split, squash or
reorder. `regen` refuses to run with uncommitted changes, and it rebuilds a
scratch tree from the new series and compares it with the working tree before
replacing the series, so a series that does not reproduce the tree is never
written.

`apply` refuses to rebuild a tree that has uncommitted changes or commits not
yet written to the series, since rebuilding would discard them; `--force`
overrides. `cargo clean` deletes the trees; run `apply` again afterwards.

## Moving a crate to a new release

1. `git mv scripts/patches/<crate>-<old> scripts/patches/<crate>-<new>` and
   update the path in `[patch.crates-io]` and the version in `Cargo.toml`.
2. `scripts/vendor_patches.py apply <crate>`. If a patch no longer applies,
   resolve it in the tree (`git am --continue`, or `git am --skip` for a patch
   upstream made redundant).
3. `scripts/vendor_patches.py regen <crate>`.
4. Update the table above, and run the library tests and `make yt-scorecard`.
